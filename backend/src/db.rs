use sqlx::sqlite::SqlitePool;
use sqlx::Row;
use sqlx::Column;
use serde_json::Value;
use std::sync::Arc;
use tokio::sync::OnceCell;
use crate::error::{AppError, AppResult};
use axum::extract::State;
use axum::Json;

/// Supported LLM provider types.
/// Each variant dictates auth headers, API paths, and model query logic.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ProviderType {
    AnthropicCompatible,
    OpenAiCompatible,
    Mock,
}

impl ProviderType {
    /// Parse from a string value (e.g. from `.env`).
    pub fn from_str(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "anthropic" | "anthropic_compatible" => Self::AnthropicCompatible,
            "openai" | "openai_compatible" => Self::OpenAiCompatible,
            "mock" => Self::Mock,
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
            Self::Mock => Vec::new(), // no auth headers for mock
        }
    }

    /// The chat/inference endpoint path appended to `base_url`.
    /// Leading slash is optional — `Url::join()` handles both.
    pub fn chat_path(&self) -> &str {
        match self {
            Self::AnthropicCompatible => "v1/messages",
            Self::OpenAiCompatible => "v1/chat/completions",
            Self::Mock => "v1/chat/completions", // never actually called for Mock
        }
    }

    /// The models enumeration endpoint path appended to `base_url`.
    /// Leading slash is optional — `Url::join()` handles both.
    pub fn models_path(&self) -> &str {
        match self {
            Self::AnthropicCompatible => "v1/models",
            Self::OpenAiCompatible => "v1/models",
            Self::Mock => "v1/models", // never actually called for Mock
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
    let provider = match state.provider_type {
        ProviderType::AnthropicCompatible => "anthropic_compatible",
        ProviderType::OpenAiCompatible => "openai_compatible",
        ProviderType::Mock => "mock",
    };
    Json(serde_json::json!({ "status": "ok", "provider": provider }))
}

/// Load user background content from the database.
pub async fn load_user_background(state: &Arc<AppState>) -> String {
    match sqlx::query!("SELECT content FROM user_background WHERE id = 1")
        .fetch_optional(&state.db)
        .await
    {
        Ok(Some(r)) => {
            let c = r.content;
            if c.is_empty() { String::new() } else { c }
        }
        _ => String::new(),
    }
}

/// Convert a sqlx::Row to a serde_json::Value (column name -> typed value).
pub fn row_to_json_value(row: &sqlx::sqlite::SqliteRow) -> Option<serde_json::Value> {
    let mut map = serde_json::Map::new();
    for i in 0..row.len() {
        let name = row.column(i).name();
        // Try i32, then String, then f64, then null.
        let value = row.try_get::<i32, _>(i).ok().map(|v| serde_json::json!(v))
            .or_else(|| row.try_get::<String, _>(i).ok().map(|v| serde_json::json!(v)))
            .or_else(|| row.try_get::<f64, _>(i).ok().map(|v| serde_json::json!(v)))
            .unwrap_or(serde_json::Value::Null);
        map.insert(name.to_string(), value);
    }
    Some(serde_json::Value::Object(map))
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


