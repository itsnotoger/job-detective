use axum::{extract::State, Json};
use crate::db::{call_anthropic, AppState};
use crate::models::*;
use uuid::Uuid;
use chrono::NaiveDateTime;
use sqlx::Row;

#[derive(serde::Deserialize)]
pub struct ChatRequest {
    pub conversation_id: Option<String>,
    pub message: String,
    pub model_id: Option<String>,
    pub base_url: Option<String>,
}

#[derive(serde::Serialize)]
pub struct ChatResponse {
    pub reply: String,
    pub conversation_id: String,
}

pub async fn handle_chat(
    State(state): State<std::sync::Arc<AppState>>,
    Json(payload): Json<ChatRequest>,
) -> Json<ChatResponse> {
    let (conversation_id, model_id, base_url) = if let Some(id) = payload.conversation_id {
        let row = sqlx::query("SELECT id, application_id, title, content, model_id, base_url FROM conversations WHERE id = ?")
            .bind(id)
            .fetch_one(&state.db)
            .await
            .expect("Failed to fetch conversation");

        let conv = Conversation {
            id: row.get(0),
            application_id: row.get(1),
            title: row.get(2),
            content: row.get(3),
            model_id: row.get(4),
            base_url: row.get(5),
        };
        (conv.id, conv.model_id, conv.base_url)
    } else {
        let cid = Uuid::new_v4().to_string();
        let mid = payload.model_id.clone().unwrap_or_else(|| state.default_model.clone());
        let bul = payload.base_url.clone().unwrap_or_else(|| state.default_base_url.clone());

        sqlx::query("INSERT INTO conversations (id, title, content, model_id, base_url) VALUES (?, ?, ?, ?, ?)")
            .bind(&cid)
            .bind("New Chat")
            .bind(&payload.message)
            .bind(&mid)
            .bind(&bul)
            .execute(&state.db)
            .await
            .expect("Failed to save conversation");

        (cid, mid, bul)
    };

    sqlx::query("INSERT INTO conversation_messages (id, conversation_id, role, content) VALUES (?, ?, ?, ?)")
        .bind(Uuid::new_v4().to_string())
        .bind(&conversation_id)
        .bind("user")
        .bind(&payload.message)
        .execute(&state.db)
        .await
        .expect("Failed to save user message");

    let reply = call_anthropic(&state.client, &state.api_key, &base_url, &model_id, &payload.message).await;

    sqlx::query("INSERT INTO conversation_messages (id, conversation_id, role, content) VALUES (?, ?, ?, ?)")
        .bind(Uuid::new_v4().to_string())
        .bind(&conversation_id)
        .bind("assistant")
        .bind(&reply)
        .execute(&state.db)
        .await
        .expect("Failed to save assistant message");

    Json(ChatResponse {
        reply,
        conversation_id,
    })
}
