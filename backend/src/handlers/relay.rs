//! Per-unit run relay (plan 0099 inc 1, O2 transport): the run is driven by a
//! spawned task that persists each D8 atomicity unit and relays its node(s) to
//! the response body AS THEY LAND, instead of one atomic write at run end.
//!
//! Transport: the response is an NDJSON stream (`application/x-ndjson`). Each
//! line is one of:
//! - `{"type":"message","message":{ApiConversationMessage}}` — the FULL
//!   persisted row of a run node (the GET /conversations/:id load shape, plan
//!   0099 inc 4 O7-enrich), relayed in order as the run progresses;
//! - a mid-run failure line `{"type":"error","error":"<raw detail>"}` (the HTTP
//!   status is already 200 by the time streaming starts — pre-stream
//!   validation errors keep their HTTP status codes and never enter the stream);
//! - the FINAL line: the full, byte-equivalent `ChatResponse`/`BranchResponse`
//!   JSON, verbatim, with NO `type` field. That absence of `type` is the
//!   consumer's completion marker (D2: the completion moment stays a
//!   recognizable event that closes the run).
//!
//! Disconnect semantics: the spawned run task owns the `mpsc` sender; the
//! response body owns the receiver (via [`relay_stream`]). When the client
//! drops the connection, Axum drops the body → the receiver is dropped → the
//! task's next [`RunRelay::send`] reports [`RelayResult::Disconnected`] and the
//! run halts at the next unit boundary. Every unit already committed survives in
//! the DB (per-unit persistence is what makes the spawned task safe: the state
//! is in the DB, not the task).

use crate::models::ApiConversationMessage;
use axum::body::Bytes;
use axum::response::IntoResponse;
use futures_util::stream::Stream;
use serde_json::json;
use tokio::sync::mpsc;

/// The outcome of delivering one relay line to the response stream.
pub enum RelayResult {
    /// The line was written into the channel (the client was still connected).
    Delivered,
    /// The client disconnected (the receiver was dropped) — the run task stops
    /// at this unit boundary.
    Disconnected,
}

/// One end of the run relay: the spawned run task holds this and calls [`send`]
/// after committing each unit.
#[derive(Clone)]
pub struct RunRelay {
    tx: mpsc::UnboundedSender<String>,
}

impl RunRelay {
    /// Create the relay pair: `(relay, receiver)`. The receiver feeds
    /// [`relay_stream`].
    pub fn new() -> (Self, mpsc::UnboundedReceiver<String>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Self { tx }, rx)
    }

    /// Deliver one serialized NDJSON line. Returns [`RelayResult`] so the run
    /// task can stop quietly on a client disconnect (not as an error).
    ///
    /// A serialization failure of our own well-formed relay types would be an
    /// internal bug; it is logged loudly (never obfuscated) and treated as a
    /// disconnect so the run stops rather than panicking mid-stream.
    pub fn send(&self, value: serde_json::Value) -> RelayResult {
        let Ok(line) = serde_json::to_string(&value) else {
            tracing::error!("relay: failed to serialize line: {value}");
            return RelayResult::Disconnected;
        };
        match self.tx.send(line) {
            Ok(()) => RelayResult::Delivered,
            Err(_) => RelayResult::Disconnected,
        }
    }

    /// Relay a just-persisted run node (the `{"type":"message",...}` line) —
    /// the FULL persisted row (the load shape, plan 0099 inc 4 O7-enrich).
    pub fn send_message(&self, node: &ApiConversationMessage) -> RelayResult {
        self.send(json!({ "type": "message", "message": node }))
    }

    /// Relay the FINAL completion line — the full response JSON verbatim (no
    /// `type` field). This is the run's completion moment (D2).
    pub fn send_final(&self, value: serde_json::Value) -> RelayResult {
        self.send(value)
    }

    /// Relay a mid-run failure line carrying the raw error detail.
    pub fn send_error(&self, detail: String) -> RelayResult {
        self.send(json!({ "type": "error", "error": detail }))
    }

    /// True once the client has disconnected (the receiver was dropped).
    pub fn is_disconnected(&self) -> bool {
        self.tx.is_closed()
    }
}

/// Adapt the relay receiver into the response body stream: each received line
/// is emitted as a `\n`-terminated chunk (NDJSON framing). The stream ends when
/// the run task finishes (the sender is dropped).
pub fn relay_stream(rx: mpsc::UnboundedReceiver<String>) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send {
    futures_util::stream::unfold(Some(rx), move |maybe_rx| async move {
        let mut rx = maybe_rx?;
        rx.recv().await.map(move |line| (Ok::<_, std::io::Error>(Bytes::from(format!("{line}\n"))), Some(rx)))
    })
}

/// Build the streaming response body for a run: status 200,
/// `content-type: application/x-ndjson`, body = the relay stream.
pub fn streaming_response(rx: mpsc::UnboundedReceiver<String>) -> axum::response::Response {
    let body = axum::body::Body::from_stream(relay_stream(rx));
    (axum::http::StatusCode::OK, [(axum::http::header::CONTENT_TYPE, "application/x-ndjson")], body).into_response()
}
