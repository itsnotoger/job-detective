<<<<<<< HEAD
use axum::{extract::State, Json};
use crate::db::{call_anthropic, SharedState};
use crate::models::*;
use uuid::Uuid;
use chrono::NaiveDateTime;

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
    State(state): State<SharedState>,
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
=======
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
>>>>>>> temp-cleanup-merge
        (conv.id, conv.model_id, conv.base_url)
    } else {
        let cid = Uuid::new_v4().to_string();
        let mid = payload.model_id.clone().unwrap_or_else(|| state.default_model.clone());
        let bul = payload.base_url.clone().unwrap_or_else(|| state.default_base_url.clone());

<<<<<<< HEAD
        sqlx::query("INSERT INTO conversations (id, title, content, model_id, base_url) VALUES (?, ?, ?, ?, ?)")
            .bind(cid)
            .bind("New Chat")
            .bind(&payload.message)
            .bind(&mid)
            .bind(&bul)
            .execute(&state.db)
            .await
            .expect("Failed to save conversation");
=======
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
>>>>>>> temp-cleanup-merge

        (cid, mid, bul)
    };

<<<<<<< HEAD
    sqlx::query("INSERT INTO conversation_messages (id, conversation_id, role, content) VALUES (?, ?, ?, ?)")
        .bind(Uuid::new_v4().to_string())
        .bind(conversation_id)
        .bind("user")
        .bind(&payload.message)
        .execute(&state.db)
        .await
        .expect("Failed to save user message");

    let reply = call_anthropic(&state.client, &state.api_key, &base_url, &model_id, &payload.message).await;

    sqlx::query("INSERT INTO conversation_messages (id, conversation_id, role, content) VALUES (?, ?, ?, ?)")
        .bind(Uuid::new_v4().to_string())
        .bind(conversation_id)
        .bind("assistant")
        .bind(&reply)
        .execute(&state.db)
        .await
        .expect("Failed to save assistant message");
=======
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
>>>>>>> temp-cleanup-merge

    Json(ChatResponse {
        reply,
        conversation_id,
    })
}
<<<<<<< HEAD
=======

async fn call_anthropic(client: &Client, api_key: &str, base_url: &str, model_id: &str, message: &str) -> String {
    let url = format!("{}/v1/messages", base_url.trim_end_matches('/'));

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
>>>>>>> temp-cleanup-merge
