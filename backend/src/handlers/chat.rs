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
        "POST / message_len={} conversation_id={:?} model={:?} base_url={:?}",
        payload.message.len(),
        payload.conversation_id,
        payload.model_id,
        payload.base_url
    );

    let (conversation_id, model_id, base_url) = if let Some(id) = payload.conversation_id {
        let row = sqlx::query!(
            "SELECT id, application_id, title, content, model_id, base_url FROM conversations WHERE id = ?",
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
            base_url: row.base_url.clone().unwrap_or_default(),
        };
        (conv.id, conv.model_id, conv.base_url)
    } else {
        let cid = uuid::Uuid::new_v4().to_string();
        let mid = payload
            .model_id
            .clone()
            .ok_or_else(|| crate::error::AppError::ValidationError("model_id is required when creating a new conversation".to_string()))?;
        let bul = payload.base_url.clone().unwrap_or_else(|| state.api_url.clone());

        sqlx::query!(
            "INSERT INTO conversations (id, title, content, model_id, base_url) VALUES (?, ?, ?, ?, ?)",
            cid,
            "New Chat",
            payload.message,
            mid,
            bul
        )
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        (cid, mid, bul)
    };

    let reply = crate::llm::call_llm(&state.client, state.provider_type, &state.api_key, &base_url, &model_id, &payload.message).await;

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
    }))
}
