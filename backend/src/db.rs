use sqlx::sqlite::SqlitePool;
use crate::error::AppError;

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
