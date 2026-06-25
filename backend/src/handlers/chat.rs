use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tracing::info;
use crate::db::AppState;
use crate::models::{ChatRequest, ChatResponse, Conversation};
use crate::error::AppResult;
use sqlx::Row;

#[derive(Serialize)]
struct InsightResult {
    tool: String,
    result: String,
}

pub async fn handle_chat(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<ChatRequest>,
) -> AppResult<Json<ChatResponse>> {
    info!(
        "POST / message_len={} conversation_id={:?} model={:?}",
        payload.message.len(),
        payload.conversation_id,
        payload.model_id
    );

    let (conversation_id, model_id) = if let Some(id) = payload.conversation_id {
        let row = sqlx::query!(
            "SELECT id, application_id, title, content, model_id FROM conversations WHERE id = ?",
            id
        )
        .fetch_one(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        let conv = Conversation {
            id: row.id.clone().unwrap_or_default(),
            application_id: row.application_id,
            title: row.title,
            content: row.content,
            model_id: row.model_id.clone().unwrap_or_default(),
        };
        (conv.id, conv.model_id)
    } else {
        let cid = uuid::Uuid::new_v4().to_string();
        let mid = payload
            .model_id
            .clone()
            .ok_or_else(|| crate::error::AppError::ValidationError("model_id is required when creating a new conversation".to_string()))?;

        sqlx::query!(
            "INSERT INTO conversations (id, title, content, model_id, base_url) VALUES (?, ?, ?, ?, ?)",
            cid,
            "New Chat",
            payload.message,
            mid,
            state.api_url.as_str()
        )
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        (cid, mid)
    };

    let reply = crate::llm::call_llm(&state.client, state.provider_type, &state.api_key, &state.api_url, &model_id, &payload.message).await?;

    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content) VALUES (?, ?, ?, ?)",
        uuid::Uuid::new_v4().to_string(),
        conversation_id,
        "user",
        payload.message
    )
    .execute(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    info!("POST / reply_len={} conversation_id={}", reply.len(), conversation_id);
    Ok(Json(ChatResponse {
        reply,
        conversation_id,
        model_id,
    }))
}
