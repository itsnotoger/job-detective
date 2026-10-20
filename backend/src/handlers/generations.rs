//! Generation lifecycle endpoints (plan 0111 Inc 4, D5/D6/D7): the sidebar's
//! status poll (`GET /generations`), the explicit stop
//! (`POST /conversations/:id/stop`), and the attach/reconnect
//! (`GET /conversations/:id/stream`). The per-generation state (token,
//! broadcast, seq) lives in the in-memory registry (D6) — no DB involvement.

use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::generation::attach_response;
use axum::extract::{Path, State};
use axum::response::Response;
use axum::Json;
use serde_json::{json, Value};
use std::sync::Arc;

/// `GET /generations` (D6/D7): the active conversation ids with their current
/// seq (the registry watermark — the last seq published), empty list when
/// idle. This is the sidebar's coarse, latency-tolerant status poll (the
/// server-driven spinners); CONTENT never flows over it.
pub async fn list_generations(State(state): State<Arc<AppState>>) -> Json<Value> {
    let items: Vec<Value> = state
        .generations
        .list()
        .into_iter()
        .map(|(conversation_id, seq)| json!({ "conversation_id": conversation_id, "seq": seq }))
        .collect();
    Json(json!({ "generations": items }))
}

/// Check the conversation exists in the DB (404 for unknown — D5), mirroring
/// the other conversation-scoped endpoints.
async fn ensure_conversation_exists(state: &Arc<AppState>, conversation_id: &str) -> AppResult<()> {
    let row = sqlx::query_scalar!("SELECT 1 FROM conversations WHERE id = ?", conversation_id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::DatabaseError)?;
    if row.is_none() {
        return Err(AppError::NotFound(format!("Conversation not found: {}", conversation_id)));
    }
    Ok(())
}

/// `POST /conversations/:id/stop` (D5): cancel the active generation's token.
/// The in-flight LLM round is aborted mid-unit (the `select` at the call
/// site), nothing of it is committed (commits are post-unit), and the
/// generation ends at its current leaf (a resumable state — Continue resumes
/// it). The stopped generation emits a terminal `stopped` line on every
/// attached stream before its task exits (no silent endings).
///
/// 404 for an unknown conversation; 409 "no active generation" when the
/// conversation is known but idle (a client-side race surfaced, not swallowed).
pub async fn stop_generation(
    State(state): State<Arc<AppState>>,
    Path(conversation_id): Path<String>,
) -> AppResult<Json<Value>> {
    ensure_conversation_exists(&state, &conversation_id).await?;
    let gen = state
        .generations
        .get(&conversation_id)
        .ok_or_else(|| AppError::Conflict(format!("no active generation for conversation {}", conversation_id)))?;
    gen.cancel();
    Ok(Json(json!({ "status": "stopped", "conversation_id": conversation_id })))
}

/// `GET /conversations/:id/stream` (D7): attach to the active generation.
/// 409 when the conversation is idle (the client falls back to a plain sync
/// — a state, not a fake; an unknown conversation is idle from the registry's
/// point of view, and the client's fallback sync surfaces that). Otherwise an
/// NDJSON attach stream: the generation's replay ring first (tokio's broadcast
/// gives new subscribers NO ring replay, so the ring is explicit — a leading
/// `lagged` line if the ring trimmed lines), then the live broadcast (a
/// `lagged` control line on live overflow, on the same receiver — no
/// re-attach), ending with the generation's terminal line. The stream ends
/// with the generation: the drop guard removing the registry entry drops the
/// sender, and any remaining receiver gets Closed as the backstop.
pub async fn attach_stream(
    State(state): State<Arc<AppState>>,
    Path(conversation_id): Path<String>,
) -> AppResult<Response> {
    let gen = state
        .generations
        .get(&conversation_id)
        .ok_or_else(|| AppError::Conflict(format!("no active generation for conversation {}", conversation_id)))?;
    Ok(attach_response(&gen))
}
