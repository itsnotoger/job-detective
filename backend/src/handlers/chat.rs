use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use sqlx::sqlite::SqlitePool;
use reqwest::Client;
use crate::db::AppState;
use crate::models::{ChatRequest, ChatResponse, Conversation};
use crate::error::AppResult;
use sqlx::Row;

pub async fn handle_chat(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<ChatRequest>,
) -> AppResult<Json<ChatResponse>> {
    let (conversation_id, model_id, base_url) = if let Some(id) = payload.conversation_id {
        let row = sqlx::query("SELECT id, application_id, title, content, model_id, base_url FROM conversations WHERE id = ?")
            .bind(id)
            .fetch_one(&state.db)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;

        let conv = Conversation {
            id: row.try_get("id").map_err(crate::error::AppError::DatabaseError)?,
            application_id: row.try_get("application_id").map_err(crate::error::AppError::DatabaseError)?,
            title: row.try_get("title").map_err(crate::error::AppError::DatabaseError)?,
            content: row.try_get("content").map_err(crate::error::AppError::DatabaseError)?,
            model_id: row.try_get("model_id").map_err(crate::error::AppError::DatabaseError)?,
            base_url: row.try_get("base_url").map_err(crate::error::AppError::DatabaseError)?,
        };
        (conv.id, conv.model_id, conv.base_url)
    } else {
        let cid = uuid::Uuid::new_v4().to_string();
        let mid = payload.model_id.clone().unwrap_or_else(|| state.default_model.clone());
        let bul = payload.base_url.clone().unwrap_or_else(|| state.default_base_url.clone());

        sqlx::query(
            "INSERT INTO conversations (id, title, content, model_id, base_url) VALUES (?, ?, ?, ?, ?)"
        )
        .bind(&cid)
        .bind("New Chat")
        .bind(&payload.message)
        .bind(&mid)
        .bind(&bul)
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        (cid, mid, bul)
    };

    sqlx::query(
        "INSERT INTO conversation_messages (id, conversation_id, role, content) VALUES (?, ?, ?, ?)"
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(&conversation_id)
    .bind("user")
    .bind(&payload.message)
    .execute(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let reply = call_anthropic(&state.client, &state.api_key, &base_url, &model_id, &payload.message).await;

    sqlx::query(
        "INSERT INTO conversation_messages (id, conversation_id, role, content) VALUES (?, ?, ?, ?)"
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(&conversation_id)
    .bind("assistant")
    .bind(&reply)
    .execute(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    Ok(Json(ChatResponse {
        reply,
        conversation_id,
    }))
}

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
