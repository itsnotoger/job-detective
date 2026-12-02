//! In-flight generation lifecycle: stop + reconnect.
//!
//! A generation owns a `CancellationToken` (polled at unit boundaries,
//! `select`ed around the LLM call) and a broadcast relay to attached stream
//! clients. Stop is gap-free: commits are post-unit, so an aborted round
//! commits nothing and the run ends at its current leaf (a resumable state).
//! Attach is gap-free: the client's sync watermark is read before its
//! snapshot, so any line missed from the replay ring is an already-committed
//! unit a fresh re-sync picks up, signalled by a `lagged` line — the client
//! re-syncs and continues on the SAME receiver (no re-attach). Status lines
//! are seq'd and replayable but never terminal; `started` is emitted once
//! the LLM dispatch for that round has been in flight for at least
//! `PROMPT_START_HINT_MS` (see `llm::call_llm`). Per-line wire format:
//! `frontend/types/generations.d.ts`.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::response::IntoResponse;
use futures_util::{Stream, StreamExt};
use serde_json::{json, Value};
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;
use tokio_util::sync::CancellationToken;

use crate::models::ApiConversationMessage;

const RING_CAPACITY: usize = 256;

struct ReplayRing {
    lines: VecDeque<String>,
    trimmed: u64,
}

impl ReplayRing {
    fn new(capacity: usize) -> Self {
        Self { lines: VecDeque::with_capacity(capacity), trimmed: 0 }
    }

    fn push(&mut self, capacity: usize, line: String) {
        self.lines.push_back(line);
        if self.lines.len() > capacity {
            self.lines.pop_front();
            self.trimmed += 1;
        }
    }
}

pub struct Generation {
    token: CancellationToken,
    tx: broadcast::Sender<String>,
    next_seq: AtomicU64,
    ring: Mutex<ReplayRing>,
    capacity: usize,
}

impl Generation {
    pub fn new() -> (Arc<Self>, broadcast::Receiver<String>) {
        Self::with_capacity(RING_CAPACITY)
    }

    pub fn with_capacity(capacity: usize) -> (Arc<Self>, broadcast::Receiver<String>) {
        let (tx, rx) = broadcast::channel(capacity);
        (
            Arc::new(Self {
                token: CancellationToken::new(),
                tx,
                next_seq: AtomicU64::new(0),
                ring: Mutex::new(ReplayRing::new(capacity)),
                capacity,
            }),
            rx,
        )
    }

    pub fn cancel(&self) {
        self.token.cancel();
    }

    pub fn publish(&self, mut line: Value) -> u64 {
        let seq = self.next_seq.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(obj) = line.as_object_mut() {
            obj.insert("seq".to_string(), json!(seq));
        }
        let stamped = line.to_string();
        self.ring.lock().unwrap().push(self.capacity, stamped.clone());
        let _ = self.tx.send(stamped);
        seq
    }

    pub fn watermark(&self) -> u64 {
        self.next_seq.load(Ordering::SeqCst)
    }

    pub fn attach(&self) -> impl Stream<Item = Result<Bytes, std::convert::Infallible>> + Send {
        let rx = self.tx.subscribe();
        let (mut replay, trimmed) = {
            let ring = self.ring.lock().unwrap();
            (ring.lines.iter().map(|l| Bytes::from(format!("{l}\n"))).collect::<Vec<_>>(), ring.trimmed)
        };
        if trimmed > 0 {
            replay.insert(0, Bytes::from(format!("{}\n", json!({ "type": "lagged", "missed": trimmed }))));
        }
        futures_util::stream::iter(replay.into_iter().map(Ok::<_, std::convert::Infallible>)).chain(receiver_stream(rx))
    }

    pub fn token(&self) -> &CancellationToken {
        &self.token
    }
}

#[derive(Clone)]
pub struct GenRelay {
    gen: Arc<Generation>,
    provisional_node: Arc<Mutex<Option<ApiConversationMessage>>>,
    conversation_id: String,
}

impl GenRelay {
    pub fn new(gen: Arc<Generation>, conversation_id: String) -> Self {
        Self { gen, provisional_node: Arc::new(Mutex::new(None)), conversation_id }
    }

    pub fn with_provisional_node(gen: Arc<Generation>, conversation_id: String, node: ApiConversationMessage) -> Self {
        Self { gen, provisional_node: Arc::new(Mutex::new(Some(node))), conversation_id }
    }

    pub fn send_message(&self, node: &ApiConversationMessage) {
        let message = match serde_json::to_value(node) {
            Ok(value) => value,
            Err(e) => {
                tracing::error!("gen relay: failed to serialize the relayed row: {e}");
                self.send_error(format!("failed to serialize the relayed row: {e}"));
                return;
            }
        };
        self.gen.publish(json!({ "type": "message", "message": message }));
    }

    pub fn send_final(&self, value: Value) {
        self.gen.publish(value);
    }

    pub fn send_error(&self, detail: String) {
        self.gen.publish(json!({ "type": "error", "error": detail, "conversation_id": self.conversation_id }));
    }

    pub fn send_stopped(&self) {
        self.gen.publish(json!({ "type": "stopped" }));
    }

    pub fn send_started(&self) {
        let mut line = json!({ "type": "status", "stage": "started" });
        if let Some(node) = self.provisional_node.lock().unwrap().take() {
            match serde_json::to_value(&node) {
                Ok(value) => line["node"] = value,
                Err(e) => {
                    tracing::error!("gen relay: failed to serialize the provisional node for the status line: {e}");
                }
            }
        }
        self.gen.publish(line);
    }

    pub fn is_stopped(&self) -> bool {
        self.gen.token().is_cancelled()
    }

    pub fn token(&self) -> &CancellationToken {
        self.gen.token()
    }
}

pub struct GenerationRegistry {
    inner: Mutex<HashMap<String, (Arc<Generation>, String)>>,
}

impl GenerationRegistry {
    pub fn new() -> Self {
        Self { inner: Mutex::new(HashMap::new()) }
    }

    /// Register a generation for `conversation_id`, keyed by the ANCHOR NODE
    /// id the in-progress generation is tied to: the send's anchor U (chat),
    /// the branch's provisional node, or the continue's run head (form_a) /
    /// leaf U (form_b). The anchor rides the `GET /generations` poll
    /// (anchor_node) so the frontend ellipsis gate can re-derive the
    /// indicator from reload-surviving data by pure node identity (not shape).
    pub fn insert(
        &self,
        conversation_id: &str,
        anchor_node: &str,
    ) -> Result<(Arc<Generation>, broadcast::Receiver<String>), String> {
        let mut inner = self.inner.lock().unwrap();
        if inner.contains_key(conversation_id) {
            return Err(format!("conversation {conversation_id}: a generation is already active"));
        }
        let (gen, rx) = Generation::new();
        inner.insert(conversation_id.to_string(), (gen.clone(), anchor_node.to_string()));
        Ok((gen, rx))
    }

    pub fn get(&self, conversation_id: &str) -> Option<Arc<Generation>> {
        self.inner.lock().unwrap().get(conversation_id).map(|(g, _)| g.clone())
    }

    pub fn remove(&self, conversation_id: &str) {
        self.inner.lock().unwrap().remove(conversation_id);
    }

    pub fn list(&self) -> Vec<(String, u64, String)> {
        let inner = self.inner.lock().unwrap();
        let mut entries: Vec<(String, u64, String)> =
            inner.iter().map(|(id, (g, anchor))| (id.clone(), g.watermark(), anchor.clone())).collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        entries
    }
}

pub struct GenerationGuard {
    registry: Arc<GenerationRegistry>,
    conversation_id: String,
    db: Option<sqlx::sqlite::SqlitePool>,
    provisional_node_id: Option<String>,
}

impl GenerationGuard {
    pub fn new(registry: Arc<GenerationRegistry>, conversation_id: String) -> Self {
        Self { registry, conversation_id, db: None, provisional_node_id: None }
    }

    pub fn with_provisional_node(
        registry: Arc<GenerationRegistry>,
        conversation_id: String,
        db: sqlx::sqlite::SqlitePool,
        provisional_node_id: String,
    ) -> Self {
        Self { registry, conversation_id, db: Some(db), provisional_node_id: Some(provisional_node_id) }
    }
}

impl Drop for GenerationGuard {
    fn drop(&mut self) {
        self.registry.remove(&self.conversation_id);
        let Some(db) = self.db.clone() else {
            return;
        };
        let Some(node_id) = self.provisional_node_id.clone() else {
            return;
        };
        let conversation_id = self.conversation_id.clone();
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn(async move {
                    if let Err(e) =
                        crate::handlers::provisional::rollback_provisional_node(&db, &conversation_id, &node_id).await
                    {
                        tracing::error!(
                            "provisional rollback failed for node {node_id} (conversation {conversation_id}): {e}"
                        );
                    }
                });
            }
            Err(e) => tracing::error!(
                "provisional rollback: no runtime handle for node {node_id} (conversation {conversation_id}): {e} — the startup sweep is the backstop"
            ),
        }
    }
}

pub fn receiver_stream(
    rx: broadcast::Receiver<String>,
) -> impl Stream<Item = Result<Bytes, std::convert::Infallible>> + Send {
    futures_util::stream::unfold(rx, |rx| async move {
        let mut rx = rx;
        match rx.recv().await {
            Ok(line) => Some((Ok(Bytes::from(format!("{line}\n"))), rx)),
            Err(RecvError::Lagged(n)) => {
                let line = json!({ "type": "lagged", "missed": n }).to_string();
                Some((Ok(Bytes::from(format!("{line}\n"))), rx))
            }
            Err(RecvError::Closed) => None,
        }
    })
}

pub fn streaming_response(rx: broadcast::Receiver<String>) -> axum::response::Response {
    let body = axum::body::Body::from_stream(receiver_stream(rx));
    (axum::http::StatusCode::OK, [(axum::http::header::CONTENT_TYPE, "application/x-ndjson")], body).into_response()
}

pub fn attach_response(gen: &Arc<Generation>) -> axum::response::Response {
    let body = axum::body::Body::from_stream(gen.attach());
    (axum::http::StatusCode::OK, [(axum::http::header::CONTENT_TYPE, "application/x-ndjson")], body).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;

    fn line(n: u64) -> Value {
        json!({ "type": "message", "message": { "id": format!("m{n}") } })
    }

    fn parse_line(bytes: Bytes) -> Value {
        serde_json::from_str(std::str::from_utf8(&bytes).expect("a relay line is valid UTF-8"))
            .expect("a relay line is valid JSON")
    }

    #[tokio::test]
    async fn publish_assigns_monotonic_seq_and_watermark() {
        let (gen, _rx) = Generation::new();
        assert_eq!(gen.watermark(), 0, "no publishes yet → watermark 0");
        assert_eq!(gen.publish(line(1)), 1);
        assert_eq!(gen.publish(line(2)), 2);
        assert_eq!(gen.publish(line(3)), 3);
        assert_eq!(gen.watermark(), 3, "the watermark is the last assigned seq");
    }

    #[tokio::test]
    async fn first_receiver_sees_all_lines_seq_stamped() {
        let (gen, rx) = Generation::new();
        let mut rx = rx;
        gen.publish(line(1));
        gen.publish(json!({ "type": "stopped" }));
        let l1: Value = serde_json::from_str(&rx.recv().await.expect("first line arrives")).unwrap();
        let l2: Value = serde_json::from_str(&rx.recv().await.expect("second line arrives")).unwrap();
        assert_eq!(l1["seq"], 1, "line 1 is stamped seq 1");
        assert_eq!(l2["seq"], 2, "line 2 is stamped seq 2");
        assert_eq!(l2["type"], "stopped");
    }

    #[tokio::test]
    async fn attach_stream_replays_ring_then_goes_live() {
        let (gen, first) = Generation::new();
        let mut first = first;
        gen.publish(line(1));
        let mut attached = Box::pin(gen.attach());
        gen.publish(line(2));
        let l1: Value = parse_line(attached.next().await.expect("replayed line 1").expect("no stream error"));
        let l2: Value = parse_line(attached.next().await.expect("live line 2").expect("no stream error"));
        assert_eq!(l1["seq"], 1, "the attach replays the ring from its start");
        assert_eq!(l2["seq"], 2, "then it goes live");
        let f1: Value = serde_json::from_str(&first.recv().await.expect("first receiver gets line 1")).unwrap();
        let f2: Value = serde_json::from_str(&first.recv().await.expect("first receiver gets line 2")).unwrap();
        assert_eq!((f1["seq"].as_u64(), f2["seq"].as_u64()), (Some(1), Some(2)));
        drop(gen);
        assert!(attached.next().await.is_none(), "the attach stream ends with the generation");
    }

    #[tokio::test]
    async fn attach_after_ring_trim_leads_with_lagged() {
        let (gen, _first) = Generation::with_capacity(2);
        gen.publish(line(1));
        gen.publish(line(2));
        gen.publish(line(3));
        let mut attached = Box::pin(gen.attach());
        let lagged: Value = parse_line(attached.next().await.expect("lagged line").expect("no stream error"));
        assert_eq!(lagged["type"], "lagged");
        assert_eq!(lagged["missed"], 1, "the trimmed count is the upper bound of what is missing");
        let l2: Value = parse_line(attached.next().await.expect("replayed line 2").expect("no stream error"));
        let l3: Value = parse_line(attached.next().await.expect("replayed line 3").expect("no stream error"));
        assert_eq!(
            (l2["seq"].as_u64(), l3["seq"].as_u64()),
            (Some(2), Some(3)),
            "the ring replay follows the lagged line"
        );
        drop(gen);
        assert!(attached.next().await.is_none(), "the attach stream ends with the generation");
    }

    #[tokio::test]
    async fn ring_overflow_reports_lagged_and_keeps_the_receiver() {
        let (gen, rx) = Generation::with_capacity(1);
        gen.publish(line(1));
        gen.publish(line(2));
        let mut stream = Box::pin(receiver_stream(rx));
        let lagged: Value = parse_line(stream.next().await.expect("lagged line").expect("no stream error"));
        assert_eq!(lagged["type"], "lagged");
        assert_eq!(lagged["missed"], 1, "the missed count names how many lines were dropped");
        let next: Value = parse_line(stream.next().await.expect("line 2").expect("no stream error"));
        assert_eq!(next["seq"], 2, "the receiver is still usable after the lag");
        drop(gen);
        assert!(stream.next().await.is_none(), "the stream ends when the last Sender drops");
    }

    #[tokio::test]
    async fn stream_ends_when_all_senders_dropped() {
        let (gen, rx) = Generation::new();
        let mut rx = rx;
        gen.publish(json!({ "type": "stopped" }));
        drop(gen);
        let l: Value = serde_json::from_str(&rx.recv().await.expect("drains the ring")).unwrap();
        assert_eq!(l["type"], "stopped");
        assert!(matches!(rx.recv().await, Err(RecvError::Closed)), "the channel is closed after the last Sender drops");
    }

    #[tokio::test]
    async fn send_error_line_carries_conversation_id() {
        let (gen, mut rx) = Generation::new();
        let relay = GenRelay::new(gen, "conv-x".to_string());
        relay.send_error("provider exploded".to_string());
        let line: Value = serde_json::from_str(&rx.recv().await.expect("the error line arrives")).unwrap();
        assert_eq!(line["type"], "error");
        assert_eq!(line["error"], "provider exploded");
        assert_eq!(
            line["conversation_id"], "conv-x",
            "the in-stream error line must carry the conversation id (the client keys its U11 record off it)"
        );
    }

    #[test]
    fn registry_round_trip() {
        let reg = GenerationRegistry::new();
        let (gen, _rx) = reg.insert("conv-a", "node-a").expect("the first insert succeeds");
        gen.publish(line(1));
        assert!(reg.get("conv-a").is_some(), "the entry is registered");
        assert_eq!(
            reg.list(),
            vec![("conv-a".to_string(), 1, "node-a".to_string())],
            "the list carries (conversation_id, watermark, anchor_node) - the anchor round-trips"
        );
        reg.remove("conv-a");
        assert!(reg.get("conv-a").is_none(), "remove drops the entry");
        assert!(reg.list().is_empty());
    }

    #[test]
    fn second_insert_for_the_same_conversation_conflicts() {
        let reg = GenerationRegistry::new();
        let (gen_a, _rx_a) = reg.insert("conv-a", "node-a").expect("the first insert succeeds");
        let err = match reg.insert("conv-a", "node-b") {
            Ok(_) => panic!("a second generation for the same conversation is rejected"),
            Err(err) => err,
        };
        assert!(err.contains("already active"), "the conflict names the state: {err}");
        assert!(reg.get("conv-a").is_some(), "the first generation survives the rejected insert");
        assert_eq!(
            reg.get("conv-a").unwrap().watermark(),
            gen_a.watermark(),
            "the surviving generation is the first one"
        );
        // The rejected insert's anchor (node-b) must NOT leak into the entry.
        assert_eq!(
            reg.list(),
            vec![("conv-a".to_string(), 0, "node-a".to_string())],
            "the surviving entry keeps the FIRST insert's anchor"
        );
    }

    #[test]
    fn guard_drop_removes_the_entry() {
        let reg = Arc::new(GenerationRegistry::new());
        reg.insert("conv-a", "node-a").expect("the insert succeeds");
        let guard = GenerationGuard::new(reg.clone(), "conv-a".to_string());
        assert!(reg.get("conv-a").is_some());
        drop(guard);
        assert!(reg.get("conv-a").is_none(), "the guard's drop removes the entry unconditionally");
    }

    #[test]
    fn guard_drop_is_per_conversation() {
        let reg = Arc::new(GenerationRegistry::new());
        reg.insert("conv-a", "node-a").expect("insert a");
        reg.insert("conv-b", "node-b").expect("insert b");
        let guard = GenerationGuard::new(reg.clone(), "conv-a".to_string());
        drop(guard);
        assert!(reg.get("conv-a").is_none());
        assert!(reg.get("conv-b").is_some(), "guard removal is per-conversation");
    }
}
