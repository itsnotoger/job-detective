use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;
use sqlx::sqlite::SqlitePool;
use crate::models::{AppState, Conversation, ConversationMessage};

pub async fn branch_conversation(
    State(state): State<Arc<AppState>>,
    parent_id: axum::extract::Path<String>,
    Json(payload): Json<crate::models::BranchRequest>,
) -> Json<serde_json::Value> {
    let parent_id = parent_id.into_inner();
    let branching_point: ConversationMessage = sqlx::query_as!(
        "SELECT id, conversation_id, role, content, created_at FROM conversation_messages WHERE id = ?",
        payload.branching_point_id
    )
    .fetch_one(&state.db)
    .expect("Failed to fetch branching point message");

    let parent_conv: Conversation = sqlx::query_as!(
        "SELECT id, application_id, title, content, model_id, base_url FROM conversations WHERE id = ?",
        parent_id
    )
    .fetch_one(&state.db)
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
    .execute(&state.db)
    .await
    .expect("Failed to insert new branch conversation");

    let messages_to_copy = sqlx::query!(
        "SELECT id, conversation_id, role, content, created_at FROM conversation_messages
         WHERE conversation_id = ? AND created_at <= ?
         ORDER BY created_at ASC",
        parent_conv.id,
        branching_point.created_at
    )
    .fetch_all(&state.db)
    .expect("Failed to fetch messages to copy");

    for msg in messages_to_copy {
        sqlx::query!(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, created_at) VALUES (?, ?, ?, ?, ?)",
            Uuid::new_v4().to_string(),
            new_cid,
            msg.role,
            msg.content,
            msg.created_at
        )
        .execute(&state.db)
        .await
        .expect("Failed to copy message");
    }

    Json(serde_json::json!({ "id": new_cid }))
}
