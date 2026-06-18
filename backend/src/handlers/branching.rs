<<<<<<< HEAD
use axum::{extract::State, Path, Json};
use crate::db::{SharedState};
use crate::models::*;
use uuid::Uuid;
use chrono::NaiveDateTime;

#[derive(serde::Deserialize)]
pub struct BranchRequest {
    pub branching_point_id: String,
}

pub async fn branch_conversation(
    State(state): State<SharedState>,
    Path(parent_id): Path<String>,
    Json(payload): Json<BranchRequest>,
) -> Json<serde_json::Value> {
=======
use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;
use sqlx::sqlite::SqlitePool;
use crate::models::{AppState, Conversation, ConversationMessage, BranchRequest};

pub async fn branch_conversation(
    State(state): State<Arc<AppState>>,
    parent_id: axum::extract::Path<String>,
    Json(payload): Json<BranchRequest>,
) -> Json<serde_json::Value> {
    let parent_id = parent_id.into_inner();
>>>>>>> temp-cleanup-merge
    let mut tx = state.db.begin().await.expect("Failed to start transaction");

    let branching_point: ConversationMessage = sqlx::query_as!(
        "SELECT id, conversation_id, role, content, created_at FROM conversation_messages WHERE id = ?",
        payload.branching_point_id
    )
    .fetch_one(&mut *tx)
    .await
    .expect("Failed to fetch branching point message");

    let parent_conv: Conversation = sqlx::query_as!(
        "SELECT id, application_id, title, content, model_id, base_url FROM conversations WHERE id = ?",
        parent_id
    )
    .fetch_one(&mut *tx)
    .await
    .expect("Failed to fetch parent conversation");

    let new_cid = Uuid::new_v4().to_string();
    let new_title = format!("Branch of {}", parent_conv.title);

    sqlx::query!(
        "INSERT INTO conversations (id, application_id, title, content, model_id, base_url, parent_id) VALUES (?, ?, ?, ?, ?, ?, ?)",
        new_cid,
        parent_conv.application_id,
        new_title,
        branching_point.content,
        parent_conv.model_id,
        parent_conv.base_url,
        parent_id
    )
    .execute(&mut *tx)
    .await
    .expect("Failed to insert new branch conversation");

    let messages_to_copy = sqlx::query!(
        "SELECT id, conversation_id, role, content, created_at FROM conversation_messages
         WHERE conversation_id = ? AND created_at <= ?
         ORDER BY created_at ASC",
        parent_conv.id,
        branching_point.created_at
    )
    .fetch_all(&mut *tx)
    .await
    .expect("Failed to fetch messages to copy");

    if !messages_to_copy.is_empty() {
        let mut values = Vec::new();
        for msg in messages_to_copy {
            values.push((
                Uuid::new_v4().to_string(),
                new_cid.clone(),
                msg.role,
                msg.content,
                msg.created_at,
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
