use sqlx::sqlite::SqlitePool;
use sqlx::Row;
use sqlx::Column;
use serde_json::Value;
use reqwest::Client;
use std::sync::Arc;
use axum::extract::State;
use axum::Json;
use tokio::sync::OnceCell;
use crate::error::{AppError, AppResult};

/// Supported LLM provider types.
/// Each variant dictates auth headers, API paths, and model query logic.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ProviderType {
    AnthropicCompatible,
    OpenAiCompatible,
}

impl ProviderType {
    /// Parse from a string value (e.g. from `.env`).
    pub fn from_str(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "anthropic" | "anthropic_compatible" => Self::AnthropicCompatible,
            "openai" | "openai_compatible" => Self::OpenAiCompatible,
            _ => Self::OpenAiCompatible, // default to OpenAI-compatible (local providers)
        }
    }

    /// The auth header name and value for this provider.
    /// Returns (header_name, header_value) pairs.
    pub fn auth_headers(&self, api_key: &str) -> Vec<(String, String)> {
        match self {
            Self::AnthropicCompatible => {
                vec![
                    ("x-api-key".to_string(), api_key.to_string()),
                    ("anthropic-version".to_string(), "2024-10-22".to_string()),
                ]
            }
            Self::OpenAiCompatible => {
                vec![(
                    "Authorization".to_string(),
                    format!("Bearer {}", api_key),
                )]
            }
        }
    }

    /// The chat/inference endpoint path appended to `base_url`.
    /// Leading slash is optional — `Url::join()` handles both.
    pub fn chat_path(&self) -> &str {
        match self {
            Self::AnthropicCompatible => "v1/messages",
            Self::OpenAiCompatible => "v1/chat/completions",
        }
    }

    /// The models enumeration endpoint path appended to `base_url`.
    /// Leading slash is optional — `Url::join()` handles both.
    pub fn models_path(&self) -> &str {
        match self {
            Self::AnthropicCompatible => "v1/models",
            Self::OpenAiCompatible => "v1/models",
        }
    }
}

pub struct AppState {
    pub db: SqlitePool,
    pub api_key: String,
    pub api_url: String,
    pub provider_type: ProviderType,
    pub client: reqwest::Client,
    /// System prompt loaded from system-prompt.txt at startup.
    pub system_prompt: String,
    /// Raw provider models response, captured once per server run for debugging.
    pub models_dump: OnceCell<serde_json::Value>,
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

    if !query_upper.starts_with("SELECT") {
        return Err(AppError::ValidationError("Only SELECT statements are allowed for safety.".to_string()));
    }

    let forbidden_keywords = ["DROP", "DELETE", "UPDATE", "TRUNCATE", "ALTER", "GRANT", "INSERT", "REPLACE", "WITH"];
    for keyword in forbidden_keywords {
        if query_upper.contains(keyword) {
            return Err(AppError::ValidationError(format!("The command '{}' is not allowed for safety.", keyword)));
        }
    }

    if query_upper.contains("--") || query_upper.contains("/*") {
        return Err(AppError::ValidationError("Comments are not allowed in queries for safety.".to_string()));
    }

    let allowed_tables = ["APPLICATIONS", "CONVERSATIONS", "CONVERSATION_MESSAGES"];
    let has_allowed_table = allowed_tables.iter().any(|table| {
        query_upper.contains(table) && (query_upper.contains("FROM") || query_upper.contains("JOIN"))
    });

    if !has_allowed_table {
        return Err(AppError::ValidationError("Query must target the 'applications', 'conversations', or 'conversation_messages' tables.".to_string()));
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
                    Err(_) => match row.try_get::<bool, _>(name) {
                        Ok(v) => serde_json::json!(v),
                        Err(_) => match row.try_get::<chrono::NaiveDateTime, _>(name) {
                            Ok(v) => serde_json::json!(v.format("%Y-%m-%dT%H:%M:%S").to_string()),
                            Err(_) => serde_json::Value::Null,
                        },
                    },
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
