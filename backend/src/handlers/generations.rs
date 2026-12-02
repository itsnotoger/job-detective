use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::generation::attach_response;
use axum::extract::{Path, State};
use axum::response::Response;
use axum::Json;
use serde_json::{json, Value};
use std::sync::Arc;

pub async fn list_generations(State(state): State<Arc<AppState>>) -> Json<Value> {
    let items: Vec<Value> = state
        .generations
        .list()
        .into_iter()
        .map(|(conversation_id, seq, anchor_node)| {
            json!({ "conversation_id": conversation_id, "seq": seq, "anchor_node": anchor_node })
        })
        .collect();
    Json(json!({ "generations": items }))
}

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
