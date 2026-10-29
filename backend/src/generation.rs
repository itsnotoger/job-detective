//! Plan 0111 Inc 4 — generation lifecycle: stop + reconnect (D5 / D6 / D7).
//!
//! A **generation** is the in-flight generating process behind one chat /
//! continue / branch request (the tool loop). While in flight it is
//! registered in the [`GenerationRegistry`] under its conversation id — at
//! most one active generation per conversation (a second spawn for the same
//! conversation is a 409 Conflict) — and owns:
//!
//! - a [`CancellationToken`] the run task polls at every unit boundary and
//!   `select`s against around the LLM call, so a stop (D5) aborts the
//!   in-flight call mid-unit (the partial response is discarded; commits are
//!   post-unit, so nothing of the aborted round is committed) and ends the
//!   run at its current leaf (a resumable state);
//! - a `broadcast` channel carrying every relay line to every attached
//!   stream client (D6: the old per-request mpsc is retired — a client
//!   disconnect no longer halts the generation; no-receiver sends are
//!   absorbed);
//! - a **replay ring** (the last `RING_CAPACITY` published lines): tokio's
//!   broadcast gives a NEW receiver only live messages (`subscribe` starts
//!   at the tail — no ring replay), so an attach (D7) is served from an
//!   explicit replay of the ring, then the live broadcast. The attach
//!   protocol stays gap-free: the client's sync watermark is read BEFORE
//!   its snapshot, so every line the attach misses from the replay (trimmed
//!   overflow) is an already-committed unit a fresh re-sync picks up —
//!   signalled by a leading `lagged` line.
//!
//! `seq` (D7 watermark): monotonic per generation, starting at 1, assigned
//! at publish time and stamped into the line. The sync (view-GET) reads the
//! watermark BEFORE its DB query, so every unit with `seq <= watermark` is
//! in the snapshot; the client attaches and applies only `seq > watermark`
//! lines (id-dedup makes any overlap harmless). Ring capacity is a perf
//! knob, not correctness: an overflow surfaces as a `lagged` line.
//!
//! Stream lines (NDJSON, `application/x-ndjson`):
//! - `{"type":"message","message":{ApiConversationMessage},"seq":N}` — a
//!   run node just persisted (the full row, the load shape);
//! - `{"type":"error","error":"<raw detail>","seq":N}` — a mid-run failure;
//! - `{"type":"stopped","seq":N}` — the generation was stopped (D5): the
//!   terminal line of a stopped stream;
//! - `{"type":"status","stage":"<stage>","seq":N}` — a mid-run progress
//!   signal (plan 0114): seq'd and replayable like a message line, but NEVER
//!   terminal — the stream still ends with a completion/error/stopped line
//!   after it. `stage` is the discriminator; currently only `"started"` is
//!   emitted, per round, once the LLM dispatch for that round has been in
//!   flight for at least `PROMPT_START_HINT_MS` (see `llm::call_llm`).
//! - the FINAL line (completion): the full response JSON verbatim +
//!   `"seq":N`, with NO `type` field (absence = completion marker, plan
//!   0099 D2);
//! - `{"type":"lagged","missed":N}` — a per-receiver control line (NOT
//!   broadcast, NO seq): a live receiver that overflowed the broadcast ring
//!   (`missed` = the exact count it skipped), or an attach whose replay ring
//!   was trimmed before it attached (`missed` = the trimmed count, an upper
//!   bound on what it may have missed). Either way the client re-syncs
//!   (view-GET watermark) and continues on the SAME receiver.
//!
//! Every stream ends with a terminal line (completion, error, or stopped);
//! the channel close (the last Sender dropped on task exit) is the backstop.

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

/// The broadcast ring capacity (D7: a perf knob, not a correctness knob — a
/// client that overflows gets a `lagged` line and re-syncs on the watermark).
const RING_CAPACITY: usize = 256;

/// The attach replay ring (D7): the last `capacity` published lines, kept so
/// a reconnecting client can be handed the lines published between its sync
/// (the watermark read) and its attach. Tokio's broadcast cannot serve this
/// (a new receiver starts at the tail — no ring replay), so the replay is
/// explicit. `trimmed` counts the lines pushed off the front so far: an
/// attach that finds `trimmed > 0` leads with a `lagged` line (`missed` =
/// `trimmed`, an upper bound on what the client may have missed) so it
/// re-syncs — the trimmed lines are already-committed units a fresh
/// snapshot picks up.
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

/// One in-flight generation.
pub struct Generation {
    token: CancellationToken,
    tx: broadcast::Sender<String>,
    next_seq: AtomicU64,
    ring: Mutex<ReplayRing>,
    capacity: usize,
}

impl Generation {
    /// Create a generation: a fresh token, a broadcast channel and a replay
    /// ring with the default capacity. Returns the generation and the FIRST
    /// (pre-spawn) receiver — the original request's body is served from it
    /// (a `channel()` receiver starts at position 0, so it sees every line
    /// live; no replay needed).
    pub fn new() -> (Arc<Self>, broadcast::Receiver<String>) {
        Self::with_capacity(RING_CAPACITY)
    }

    /// A generation with a custom ring capacity (the test seam for the
    /// `lagged` path).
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

    /// Cancel the generation (the stop endpoint, D5). The run task observes
    /// the cancellation at the next unit boundary, or immediately when an
    /// LLM call is in flight (`select`ed against the token).
    pub fn cancel(&self) {
        self.token.cancel();
    }

    /// Publish one relay line: assign the next `seq`, stamp it into the line
    /// object, push it onto the replay ring, and fan it out to every
    /// attached live client. No-receiver sends are absorbed (D6: a client
    /// disconnect no longer halts the generation). Returns the assigned
    /// `seq`.
    pub fn publish(&self, mut line: Value) -> u64 {
        let seq = self.next_seq.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(obj) = line.as_object_mut() {
            obj.insert("seq".to_string(), json!(seq));
        }
        let stamped = line.to_string();
        self.ring.lock().unwrap().push(self.capacity, stamped.clone());
        // A send with no receivers is an absorbed no-op (D6).
        let _ = self.tx.send(stamped);
        seq
    }

    /// The watermark: the `seq` of the last published line (0 when none).
    pub fn watermark(&self) -> u64 {
        self.next_seq.load(Ordering::SeqCst)
    }

    /// An attach stream for a reconnect (D7): the replay ring first (every
    /// buffered line, `\n`-terminated — the client filters on its watermark
    /// and id-dedups the overlap), then the live broadcast. If the ring was
    /// trimmed before this attach, the stream LEADS with a `lagged` line so
    /// the client re-syncs (the trimmed lines are committed units a fresh
    /// snapshot picks up). The stream ends with the generation (the last
    /// Sender dropped → the live receiver sees Closed).
    ///
    /// The receiver is subscribed BEFORE the ring snapshot: a line published
    /// in that window lands in BOTH the replay and the live stream (a
    /// duplicate the client's id-dedup absorbs). The reverse order would
    /// LOSE such a line (in neither the snapshot nor the live receiver) —
    /// the overlap window is the safe one (gap-freedom, D7).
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

    /// The cancellation token (the LLM call is `select`ed against it; the
    /// unit boundaries poll it).
    pub fn token(&self) -> &CancellationToken {
        &self.token
    }
}

/// The relay the run task publishes through (retires plan 0099's mpsc
/// `RunRelay`): the same method surface, but every send is a seq-stamped
/// broadcast fan-out.
#[derive(Clone)]
pub struct GenRelay {
    gen: Arc<Generation>,
    /// The provisional node (plan 0123 Inc 4, Option B) carried for the
    /// `status` line: a branch run's run-start placeholder, whose full row
    /// (id, provisional flag, variant, …) the status line hands to the
    /// frontend (which adopts it by id — the client-side mint is retired).
    /// Taken on the FIRST `send_started` (a run emits at most one status line
    /// that carries it); `None` for runs without a provisional node (chat,
    /// continue) or once consumed.
    provisional_node: Arc<Mutex<Option<ApiConversationMessage>>>,
}

impl GenRelay {
    pub fn new(gen: Arc<Generation>) -> Self {
        Self { gen, provisional_node: Arc::new(Mutex::new(None)) }
    }

    /// A relay that carries the run's provisional node for the status line
    /// (branch runs, plan 0123 Inc 4, Option B).
    pub fn with_provisional_node(gen: Arc<Generation>, node: ApiConversationMessage) -> Self {
        Self { gen, provisional_node: Arc::new(Mutex::new(Some(node))) }
    }

    /// Relay a just-persisted run node (`{"type":"message",...}`) — the FULL
    /// persisted row (the load shape, plan 0099 inc 4 O7-enrich).
    pub fn send_message(&self, node: &ApiConversationMessage) {
        let message = match serde_json::to_value(node) {
            Ok(value) => value,
            Err(e) => {
                // A serialization failure of our own persisted row is an
                // internal bug: surface it as an error line (loud, never
                // obfuscated), never drop the unit silently.
                tracing::error!("gen relay: failed to serialize the relayed row: {e}");
                self.send_error(format!("failed to serialize the relayed row: {e}"));
                return;
            }
        };
        self.gen.publish(json!({ "type": "message", "message": message }));
    }

    /// Relay the FINAL completion line — the full response JSON verbatim (no
    /// `type` field: the completion marker, plan 0099 D2).
    pub fn send_final(&self, value: Value) {
        self.gen.publish(value);
    }

    /// Relay a mid-run failure line carrying the raw error detail.
    pub fn send_error(&self, detail: String) {
        self.gen.publish(json!({ "type": "error", "error": detail }));
    }

    /// Relay the terminal stopped line (D5): the run was stopped mid-flight;
    /// the aborted round committed nothing and the run ends at its current
    /// leaf (a resumable state).
    pub fn send_stopped(&self) {
        self.gen.publish(json!({ "type": "stopped" }));
    }

    /// Relay the mid-run `status` line (plan 0114): the LLM dispatch for the
    /// current round has been in flight for at least `PROMPT_START_HINT_MS`
    /// (see `llm::call_llm` for the emission contract — never emitted once
    /// the response has resolved, and never terminal). Carries the run's
    /// provisional node (plan 0123 Inc 4, Option B) on the first emission —
    /// the frontend adopts the node by id from this line when it arrives.
    pub fn send_started(&self) {
        let mut line = json!({ "type": "status", "stage": "started" });
        if let Some(node) = self.provisional_node.lock().unwrap().take() {
            match serde_json::to_value(&node) {
                Ok(value) => line["node"] = value,
                Err(e) => {
                    // A serialization failure of our own persisted row is an
                    // internal bug: surface it loud, never obfuscated — the
                    // status line goes out without the node (the frontend
                    // adopts on the first relayed row instead).
                    tracing::error!("gen relay: failed to serialize the provisional node for the status line: {e}");
                }
            }
        }
        self.gen.publish(line);
    }

    /// True once the generation has been stopped (replaces the old
    /// `is_disconnected` unit-boundary check).
    pub fn is_stopped(&self) -> bool {
        self.gen.token().is_cancelled()
    }

    /// The cancellation token (the in-flight LLM call is `select`ed against
    /// it).
    pub fn token(&self) -> &CancellationToken {
        self.gen.token()
    }
}

/// The process-wide registry of in-flight generations, keyed by conversation
/// id (D6: at most one generation per conversation).
pub struct GenerationRegistry {
    inner: Mutex<HashMap<String, Arc<Generation>>>,
}

impl GenerationRegistry {
    pub fn new() -> Self {
        Self { inner: Mutex::new(HashMap::new()) }
    }

    /// Register a new generation for `conversation_id`. Fails if the
    /// conversation already has an active generation (the spawn site maps
    /// the failure to a 409 Conflict). Returns the generation and the FIRST
    /// (pre-spawn) receiver.
    pub fn insert(&self, conversation_id: &str) -> Result<(Arc<Generation>, broadcast::Receiver<String>), String> {
        let mut inner = self.inner.lock().unwrap();
        if inner.contains_key(conversation_id) {
            return Err(format!("conversation {conversation_id}: a generation is already active"));
        }
        let (gen, rx) = Generation::new();
        inner.insert(conversation_id.to_string(), gen.clone());
        Ok((gen, rx))
    }

    /// Look up the in-flight generation for a conversation (`None` when
    /// idle).
    pub fn get(&self, conversation_id: &str) -> Option<Arc<Generation>> {
        self.inner.lock().unwrap().get(conversation_id).cloned()
    }

    /// Remove a generation (the drop guard — unconditional on every task
    /// exit path).
    pub fn remove(&self, conversation_id: &str) {
        self.inner.lock().unwrap().remove(conversation_id);
    }

    /// The active generations as `(conversation_id, watermark)` pairs,
    /// sorted by conversation id (the `GET /generations` listing).
    pub fn list(&self) -> Vec<(String, u64)> {
        let inner = self.inner.lock().unwrap();
        let mut entries: Vec<(String, u64)> = inner.iter().map(|(id, g)| (id.clone(), g.watermark())).collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        entries
    }
}

/// Drop guard: unconditionally removes the conversation's generation from
/// the registry when the spawned task exits (every exit path — completed,
/// paused, stopped, error — goes through the guard's drop). Dropping the
/// removed `Arc`'s last reference drops the broadcast Sender, so attached
/// receivers drain their rings and see the channel close (the backstop
/// behind the explicit terminal line).
pub struct GenerationGuard {
    registry: Arc<GenerationRegistry>,
    conversation_id: String,
    /// Plan 0123 Inc 4 (Option B): the run's provisional node (branch runs
    /// only). On drop, if the node is still provisional — the run never
    /// promoted it (an error or stop before the head's first round landed) —
    /// roll it back: delete the row and re-pack the branch point's bvcv (one
    /// transaction). A promoted node (every normal exit) is a no-op. The
    /// rollback runs as a spawned task (drop is synchronous); a spawn or
    /// rollback failure is error-logged, never swallowed — the startup sweep
    /// (main.rs) is the backstop.
    db: Option<sqlx::sqlite::SqlitePool>,
    provisional_node_id: Option<String>,
}

impl GenerationGuard {
    pub fn new(registry: Arc<GenerationRegistry>, conversation_id: String) -> Self {
        Self { registry, conversation_id, db: None, provisional_node_id: None }
    }

    /// A guard that rolls back its run's provisional node on drop (branch
    /// runs, plan 0123 Inc 4, Option B).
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
        // The guard is dropped inside the run's spawned task (a tokio worker
        // thread), so a runtime handle is available there. Without one (e.g. a
        // synchronous test drop) the rollback cannot run — log it; the startup
        // sweep is the backstop.
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                // `Handle::spawn` returns the `JoinHandle` directly (no `Err`
                // arm); dropping the handle detaches the task, which runs the
                // rollback to completion in the background. A rollback failure
                // is error-logged inside the task (never swallowed).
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

/// Adapt a broadcast receiver into the response body stream (D6/D7): each
/// published line becomes a `\n`-terminated chunk (NDJSON framing); a ring
/// overflow emits a `{"type":"lagged","missed":n}` control line (the client
/// re-syncs on the sync watermark and continues on the SAME receiver — no
/// re-attach); the channel close (the last Sender dropped, i.e. the
/// generation's task exited) ends the stream.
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

/// Build the streaming response body for the ORIGINAL request (D6): status
/// 200, `content-type: application/x-ndjson`, body = the receiver stream.
/// The body is the FIRST, pre-spawn receiver, which sees every published line
/// from seq 1 (no replay needed — `channel()` starts the first receiver at
/// position 0). A stream attach is served by [`attach_response`]: replay ring,
/// then live.
pub fn streaming_response(rx: broadcast::Receiver<String>) -> axum::response::Response {
    let body = axum::body::Body::from_stream(receiver_stream(rx));
    (axum::http::StatusCode::OK, [(axum::http::header::CONTENT_TYPE, "application/x-ndjson")], body).into_response()
}

/// Build the attach response for a reconnect (D7,
/// `GET /conversations/:id/stream`): status 200,
/// `content-type: application/x-ndjson`, body = the attach stream (replay
/// ring, then the live broadcast).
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

    /// Parse a stream chunk (a `\n`-terminated NDJSON line) into a Value.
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
        // A later attach (reconnect) replays the ring, then goes live.
        // The attach stream is not Unpin (it owns a broadcast receiver), so
        // pin it to poll it with `StreamExt::next`.
        let mut attached = Box::pin(gen.attach());
        gen.publish(line(2));
        let l1: Value = parse_line(attached.next().await.expect("replayed line 1").expect("no stream error"));
        let l2: Value = parse_line(attached.next().await.expect("live line 2").expect("no stream error"));
        assert_eq!(l1["seq"], 1, "the attach replays the ring from its start");
        assert_eq!(l2["seq"], 2, "then it goes live");
        // The first receiver is unaffected (fan-out to every client).
        let f1: Value = serde_json::from_str(&first.recv().await.expect("first receiver gets line 1")).unwrap();
        let f2: Value = serde_json::from_str(&first.recv().await.expect("first receiver gets line 2")).unwrap();
        assert_eq!((f1["seq"].as_u64(), f2["seq"].as_u64()), (Some(1), Some(2)));
        drop(gen);
        assert!(attached.next().await.is_none(), "the attach stream ends with the generation");
    }

    #[tokio::test]
    async fn attach_after_ring_trim_leads_with_lagged() {
        let (gen, _first) = Generation::with_capacity(2);
        gen.publish(line(1)); // ring: [1]
        gen.publish(line(2)); // ring: [1, 2]
        gen.publish(line(3)); // ring: [2, 3] — line 1 is trimmed
        let mut attached = Box::pin(gen.attach());
        // A trimmed ring leads with a `lagged` line (the attach's only signal
        // that lines are missing before the replay starts).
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
        gen.publish(line(1)); // ring: [1]
        gen.publish(line(2)); // ring: [2] — line 1 is dropped for `rx` (unread)
                              // The adapter surfaces the overflow as a `lagged` control line, then
                              // keeps delivering on the SAME receiver (no re-attach).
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

    #[test]
    fn registry_round_trip() {
        let reg = GenerationRegistry::new();
        let (gen, _rx) = reg.insert("conv-a").expect("the first insert succeeds");
        gen.publish(line(1));
        assert!(reg.get("conv-a").is_some(), "the entry is registered");
        assert_eq!(reg.list(), vec![("conv-a".to_string(), 1)], "the list carries (conversation_id, watermark)");
        reg.remove("conv-a");
        assert!(reg.get("conv-a").is_none(), "remove drops the entry");
        assert!(reg.list().is_empty());
    }

    #[test]
    fn second_insert_for_the_same_conversation_conflicts() {
        let reg = GenerationRegistry::new();
        let (gen_a, _rx_a) = reg.insert("conv-a").expect("the first insert succeeds");
        let err = match reg.insert("conv-a") {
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
    }

    #[test]
    fn guard_drop_removes_the_entry() {
        let reg = Arc::new(GenerationRegistry::new());
        reg.insert("conv-a").expect("the insert succeeds");
        let guard = GenerationGuard::new(reg.clone(), "conv-a".to_string());
        assert!(reg.get("conv-a").is_some());
        drop(guard);
        assert!(reg.get("conv-a").is_none(), "the guard's drop removes the entry unconditionally");
    }

    #[test]
    fn guard_drop_is_per_conversation() {
        let reg = Arc::new(GenerationRegistry::new());
        reg.insert("conv-a").expect("insert a");
        reg.insert("conv-b").expect("insert b");
        let guard = GenerationGuard::new(reg.clone(), "conv-a".to_string());
        drop(guard);
        assert!(reg.get("conv-a").is_none());
        assert!(reg.get("conv-b").is_some(), "guard removal is per-conversation");
    }
}
