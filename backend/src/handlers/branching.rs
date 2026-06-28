use axum::{Json, extract::{Path, State}};
use serde::Deserialize;
use std::sync::Arc;
use crate::db::AppState;
use crate::models::{Conversation, ConversationMessage, BranchRequest};
use uuid::Uuid;
use crate::error::AppResult;
use sqlx::Row;

#[derive(Deserialize)]
pub struct BranchParams {
    pub parent_id: String,
}

pub async fn branch_conversation(
    State(state): State<Arc<AppState>>,
    Path(params): Path<BranchParams>,
    Json(payload): Json<BranchRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let parent_id_str = params.parent_id;

    let mut tx = state.db.begin().await.map_err(crate::error::AppError::DatabaseError)?;

    let branching_point_row = sqlx::query!(
        "SELECT id, conversation_id, role, content, created_at FROM conversation_messages WHERE id = ?",
        payload.branching_point_id
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| match e {
        sqlx::Error::RowNotFound => crate::error::AppError::ValidationError(
            format!("Branching point message '{}' not found", payload.branching_point_id),
        ),
        other => crate::error::AppError::DatabaseError(other),
    })?;

    let branching_point = ConversationMessage {
        id: branching_point_row.id,
        conversation_id: branching_point_row.conversation_id,
        role: branching_point_row.role,
        content: branching_point_row.content,
        created_at: branching_point_row.created_at,
    };

    let parent_conv_row = sqlx::query!(
        "SELECT id, application_id, title, model_id FROM conversations WHERE id = ?",
        parent_id_str
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let parent_conv = Conversation {
        id: parent_conv_row.id.clone().unwrap_or_default(),
        application_id: parent_conv_row.application_id.clone(),
        title: parent_conv_row.title,
        model_id: parent_conv_row.model_id,
    };

    let new_cid = Uuid::new_v4().to_string();
    let new_title = format!("Branch of {}", parent_conv.title);

    sqlx::query!(
        "INSERT INTO conversations (id, application_id, title, model_id, base_url, parent_id) VALUES (?, ?, ?, ?, ?, ?)",
        new_cid,
        parent_conv.application_id,
        new_title,
        parent_conv.model_id,
        state.api_url.as_str(),
        parent_id_str
    )
    .execute(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let all_messages = sqlx::query!(
        "SELECT id, conversation_id, role, content, created_at FROM conversation_messages WHERE conversation_id = ? ORDER BY created_at ASC",
        parent_conv.id
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // Find the branching point's position in the ordered message list.
    // This avoids the timestamp granularity pitfall: when multiple messages
    // share the same created_at (SQLite's CURRENT_TIMESTAMP has second-level
    // precision), a `<=` query would include messages created after the
    // branching point within that same second.
    let branch_idx = all_messages.iter().position(|m| m.id.as_deref() == branching_point.id.as_deref());
    let end_idx = match branch_idx {
        Some(idx) => idx,
        None => {
            return Err(crate::error::AppError::ValidationError(
                format!("Branching point message '{}' not found in conversation", payload.branching_point_id),
            ));
        }
    };

    // Copy messages up to and including the branching point.
    for msg_row in &all_messages[..=end_idx] {
        sqlx::query!(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, created_at) VALUES (?, ?, ?, ?, ?)",
            Uuid::new_v4().to_string(),
            new_cid.clone(),
            msg_row.role.clone(),
            msg_row.content.clone(),
            msg_row.created_at.clone().unwrap_or_default(),
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    tx.commit().await.map_err(crate::error::AppError::DatabaseError)?;

    Ok(Json(serde_json::json!({ "id": new_cid, "title": new_title })))
}
