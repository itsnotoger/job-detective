use sqlx::sqlite::SqlitePool;
use sqlx::Row;
use sqlx::Column;
use crate::error::AppError;
use serde_json::Value;
use reqwest::Client;

pub struct AppState {
    pub db: SqlitePool,
    pub client: Client,
    pub api_key: String,
    pub default_model: String,
    pub default_base_url: String,
    pub fallback_models: Vec<String>,
}

pub fn validate_query(query: &str) -> Result<(), AppError> {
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
        let value: Value = match column.type_info().column_type() {
            sqlx::types::SqlType::Integer => {
                row.try_get::<i32, _>(name).ok().map(|v| serde_json::json!(v)).unwrap_or(Value::Null)
            }
            sqlx::types::SqlType::Text => {
                row.try_get::<String, _>(name).ok().map(|v| serde_json::json!(v)).unwrap_or(Value::Null)
            }
            sqlx::types::SqlType::Float => {
                row.try_get::<f64, _>(name).ok().map(|v| serde_json::json!(v)).unwrap_or(Value::Null)
            }
            _ => Value::Null,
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
    let url = format!("{}/v1/messages", base_url);
    let body = serde_json::json!({
        "model": model,
        "max_tokens": 1024,
        "messages": [
            {
                "role": "user",
                "content": prompt
            }
        ]
    });

    let response = client.post(url)
        .header("Authorization", format!("Bearer {}", api_key))
        .json(&body)
        .send()
        .expect("Failed to call Anthropic API");

    let json: serde_json::Value = response.json().expect("Failed to parse Anthropic response");
    json["content"][0]["text"].as_str().unwrap_or("Error from API").to_string()
}
