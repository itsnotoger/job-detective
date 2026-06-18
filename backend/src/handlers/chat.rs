use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;
use sqlx::sqlite::SqlitePool;
use reqwest::Client;
use std::time::Duration;
use crate::models::{AppState, ChatRequest, ChatResponse, Conversation, ConversationMessage};

pub async fn handle_chat(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<ChatRequest>,
) -> Json<ChatResponse> {
    let (conversation_id, model_id, base_url) = if let Some(id) = payload.conversation_id {
        let conv: Conversation = sqlx::query_as!(
            "SELECT id, application_id, title, content, model_id, base_url FROM conversations WHERE id = ?",
            id
        )
        .fetch_one(&state.db)
        .expect("Failed to fetch conversation");
        (conv.id, conv.model_id, conv.base_url)
    } else {
        let cid = Uuid::new_v4().to_string();
        let mid = payload.model_id.clone().unwrap_or_else(|| state.default_model.clone());
        let bul = payload.base_url.clone().unwrap_or_else(|| state.default_base_url.clone());

        sqlx::query!(
            "INSERT INTO conversations (id, title, content, model_id, base_url) VALUES (?, ?, ?, ?, ?)",
            cid,
            "New Chat",
            &payload.message,
            &mid,
            &bul
        )
        .execute(&state.db)
        .expect("Failed to save conversation");

        (cid, mid, bul)
    };

    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content) VALUES (?, ?, ?, ?)",
        Uuid::new_v4().to_string(),
        conversation_id,
        "user",
        &payload.message
    )
    .execute(&state.db)
    .expect("Failed to save user message");

    let reply = call_anthropic(&state.client, &state.api_key, &base_url, &model_id, &payload.message).await;

    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content) VALUES (?, ?, ?, ?)",
        Uuid::new_v4().to_string(),
        conversation_id,
        "assistant",
        &reply
    )
    .execute(&state.db)
    .expect("Failed to save assistant message");

    Json(ChatResponse {
        reply,
        conversation_id
    })
}

async fn call_anthropic(client: &Client, api_key: &str, base_url: &str, model_id: &str, message: &str) -> String {
    let url = if base_url.contains("anthropic.com") {
        format!("{}/v1/messages", base_url.trim_end_matches('/'))
    } else {
        format!("{}/v1/messages", base_url.trim_end_matches('/'))
    };

    let body = serde_json::json!({
        "model": model_id,
        "max_tokens": 1024,
        "messages": [
            {
                "role": "user",
                "content": message
            }
        ],
        "temperature": 0.7
    });

    let res = client.post(url)
        .header("x-api-key", api_key)
        .header("anthropic-version", "2024-02-01")
        .json(&body)
        .send()
        .await;

    match res {
        Ok(resp) => {
            let json: serde_json::Value = resp.json().await.unwrap_or_default();
            json["content"][0]["text"].as_str().unwrap_or("No response from Claude").to_string()
        }
        Err(e) => e.to_string(),
    }
}
