use axum::{extract::State, Path, Json};
use crate::db::{AppState, validate_query};
use crate::models::*;
use sqlx::Row;
use uuid::Uuid;
use chrono::NaiveDateTime;

#[derive(serde::Deserialize)]
pub struct BranchRequest {
    pub branching_point_id: String,
}

pub async fn branch_conversation(
    State(state): State<std::sync::Arc<AppState>>,
    Path(parent_id): Path<String>,
    Json(payload): Json<BranchRequest>,
) -> Json<serde_json::Value> {
    let mut tx = state.db.begin().await.expect("Failed to start transaction");

    let branching_point_row = sqlx::query("SELECT id, conversation_id, role, content, created_at FROM conversation_messages WHERE id = ?")
        .bind(payload.branching_point_id)
        .fetch_one(&mut *tx)
        .await
        .expect("Failed to fetch branching point message");

    let parent_conv_row = sqlx::query("SELECT id, application_id, title, content, model_id, base_url FROM conversations WHERE id = ?")
        .bind(parent_id)
        .fetch_one(&mut *tx)
        .await
        .expect("Failed to fetch parent conversation");

    let new_cid = Uuid::new_v4().to_string();
    let new_title = format!("Branch of {}", parent_conv_row.get::<String, _>("title"));

    sqlx::query("INSERT INTO conversations (id, application_id, title, content, model_id, base_url, parent_id) VALUES (?, ?, ?, ?, ?, ?, ?)")
        .bind(&new_cid)
        .bind(parent_conv_row.get::<String, _>("application_id"))
        .bind(new_title)
        .bind(branching_point_row.get::<String, _>("content"))
        .bind(parent_conv_row.get::<String, _>("model_id"))
        .bind(parent_conv_row.get::<String, _>("base_url"))
        .bind(parent_id)
        .execute(&mut *tx)
        .await
        .expect("Failed to insert new branch conversation");

    let messages_to_copy = sqlx::query("SELECT id, conversation_id, role, content, created_at FROM conversation_messages WHERE conversation_id = ? AND created_at <= ? ORDER BY created_at ASC")
        .bind(parent_conv_row.get::<String, _>("id"))
        .bind(branching_point_row.get::<NaiveDateTime, _>("created_at"))
        .fetch_all(&mut *tx)
        .await
        .expect("Failed to fetch messages to copy");

    if !messages_to_copy.is_empty() {
        let mut values = Vec::new();
        for msg in messages_to_copy {
            values.push((
                Uuid::new_v4().to_string(),
                new_cid.clone(),
                msg.get::<String, _>("role"),
                msg.get::<String, _>("content"),
                msg.get::<NaiveDateTime, _>("created_at"),
            ));
        }

        let mut query_str = "INSERT INTO conversation_messages (id, conversation_id, role, content, created_at) VALUES ".to_string();
        let placeholders = values.iter().map(|_| "(?, ?, ?, ?, ?)").collect::<Vec<_>>().join(", ");
        query_str.push_str(&placeholders);

        let mut query = sqlx::query(&query_str);
        for (id, cid, role, content, created_at) in values {
            query = query.bind(id).bind(cid).bind(role).bind(content).bind(created_at);
        }

        query.execute(&mut *tx)
            .await
            .expect("Failed to perform bulk insert of messages");
    }

    tx.commit().await.expect("Failed to commit transaction");

    Json(serde_json::json!({ "id": new_cid }))
}
