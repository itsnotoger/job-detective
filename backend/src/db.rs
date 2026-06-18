use sqlx::SqlitePool;
use std::sync::Arc;
use reqwest::Client;
use tracing::info;
use uuid::Uuid;
use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};

pub struct AppState {
    pub db: SqlitePool,
    pub client: Client,
    pub api_key: String,
    pub default_model: String,
    pub default_base_url: String,
    pub fallback_models: Vec<String>,
}

pub type SharedState = Arc<AppState>;

pub async fn health_check(State(state): State<SharedState>) -> &'static str {
    let _ = sqlx::query("SELECT 1").execute(&state.db).await;
    "OK"
}

pub async fn call_anthropic(client: &Client, api_key: &str, base_url: &str, model_id: &str, message: &str) -> String {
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
