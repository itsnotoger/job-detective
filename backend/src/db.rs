use sqlx::{Row, SqlitePool};
use serde_json::Value;
use std::convert::From;

pub async fn validate_query(query: &str) -> Result<(), String> {
    let query_upper = query.to_uppercase();

    if query.contains(';') {
        return Err("Multiple statements are not allowed.".to_string());
    }

    let forbidden_keywords = ["DROP", "DELETE", "UPDATE", "TRUNCATE", "ALTER", "GRANT", "INSERT", "REPLACE"];
    for keyword in forbidden_keywords {
        if query_upper.contains(keyword) {
            return Err(format!("The command '{}' is not allowed for safety.", keyword));
        }
    }

    let allowed_tables = ["APPLICATIONS", "CONVERSATIONS"];
    let has_allowed_table = allowed_tables.iter().any(|table| {
        query_upper.contains(table) && (query_upper.contains("FROM") || query_upper.contains("JOIN"))
    });

    if !has_allowed_table {
        return Err("Query must target the 'applications' or 'conversations' tables.".to_string());
    }

    Ok(())
}

pub fn row_to_json_value(row: &sqlx::sqlite::SqliteRow) -> Option<Value> {
    let mut map = serde_json::Map::new();
    for column in row.columns() {
        let name = column.name();
        let value: Value = match column.type_info().column_type() {
            sqlx::types::SqlType::Integer => {
                row.try_get::<i32, _>(name).ok().map(|v| Value::from(v)).unwrap_or(Value::Null)
            }
            sqlx::types::SqlType::Text => {
                row.try_get::<String, _>(name).ok().map(|v| Value::from(v)).unwrap_or(Value::Null)
            }
            sqlx::types::SqlType::Float => {
                row.try_get::<f64, _>(name).ok().map(|v| Value::from(v)).unwrap_or(Value::Null)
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
