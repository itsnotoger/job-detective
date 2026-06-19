use sqlx::sqlite::SqlitePool;
use sqlx::Row;
use sqlx::Column;
use serde_json::Value;
use reqwest::Client;
use std::sync::Arc;
use axum::extract::State;
use axum::Json;
use crate::error::{AppError, AppResult};

pub struct AppState {
    pub db: SqlitePool,
    pub client: Client,
    pub api_key: String,
    pub default_model: String,
    pub default_base_url: String,
    pub fallback_models: Vec<String>,
}

pub async fn health_check(
    State(state): State<Arc<AppState>>,
) -> Json<Value> {
    Json(serde_json::json!({ "status": "ok" }))
}

pub fn validate_query(query: &str) -> AppResult<()> {
    let query_upper = query.to_uppercase();

    if query.contains(';') {
        return Err(AppError::ValidationError("Multiple statements are not allowed.".to_string()));
    }

    let forbidden_keywords = ["DROP", "DELETE", "UPDATE", "TRUNCATE", "ALTER", "GRANT", "INSERT", "REPLACE"];
    for keyword in forbidden_keywords {
        if query_upper.contains(keyword) {
            return Err(AppError::ValidationError(format!("The command '{}' is not allowed for safety.", keyword)));
        }
    }

    let allowed_tables = ["APPLICATIONS", "CONVERSATIONS"];
    let has_allowed_table = allowed_tables.iter().any(|table| {
        query_upper.contains(table) && (query_upper.contains("FROM") || query_upper.contains("JOIN"))
    });

    if !has_allowed_table {
        return Err(AppError::ValidationError("Query must target the 'applications' or 'conversations' tables.".to_string()));
    }

    Ok(())
}

pub fn row_to_json_value(row: &sqlx::sqlite::SqliteRow) -> Option<Value> {
    let mut map = serde_json::Map::new();
    for column in row.columns() {
        let name = column.name();
        let value = match row.try_get::<i32, _>(name) {
            Ok(v) => serde_json::json!(v),
            Err(_) => match row.try_get::<String, _>(name) {
                Ok(v) => serde_json::json!(v),
                Err(_) => match row.try_get::<f64, _>(name) {
                    Ok(v) => serde_json::json!(v),
                    Err(_) => serde_json::Value::Null,
                },
            },
        };
        map.insert(name.to_string(), value);
    }
    Some(serde_json::json!({ "data": map }))
}

pub async fn get_pool() -> SqlitePool {
    let database_url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set in .env");
    SqlitePool::connect(&database_url).await.expect("Failed to connect to SQLite database")
}

pub async fn call_anthropic(client: &Client, api_key: &str, base_url: &str, model: &str, prompt: &str) -> String {
    let url = format!("{}/v1/messages", base_url.trim_end_matches('/'));

    let body = serde_json::json!({
        "model": model,
        "max_tokens": 1024,
        "messages": [
            {
                "role": "user",
                "content": prompt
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
