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
    .map_err(crate::error::AppError::DatabaseError)?;

    let branching_point = ConversationMessage {
        id: branching_point_row.id.expect("branching_point_id must not be null"),
        conversation_id: branching_point_row.conversation_id.expect("branching_point_conversation_id must not be null"),
        role: branching_point_row.role,
        content: branching_point_row.content,
        created_at: branching_point_row.created_at.expect("branching_point_created_at must not be null"),
    };

    let parent_conv_row = sqlx::query!(
        "SELECT id, application_id, title, content, model_id, base_url FROM conversations WHERE id = ?",
        parent_id_str
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let parent_conv = Conversation {
        id: parent_conv_row.id.clone().unwrap_or_default(),
        application_id: parent_conv_row.application_id.clone(),
        title: parent_conv_row.title,
        content: parent_conv_row.content,
        model_id: parent_conv_row.model_id.clone().unwrap_or_default(),
        base_url: parent_conv_row.base_url.clone().unwrap_or_default(),
    };

    let new_cid = Uuid::new_v4().to_string();
    let new_title = format!("Branch of {}", parent_conv.title);

    sqlx::query!(
        "INSERT INTO conversations (id, application_id, title, content, model_id, base_url, parent_id) VALUES (?, ?, ?, ?, ?, ?, ?)",
        new_cid,
        parent_conv.application_id,
        new_title,
        parent_conv.content,
        parent_conv.model_id,
        parent_conv.base_url,
        parent_id_str
    )
    .execute(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let messages_to_copy = sqlx::query!(
        "SELECT id, conversation_id, role, content, created_at FROM conversation_messages WHERE conversation_id = ? AND created_at <= ? ORDER BY created_at ASC",
        parent_conv.id,
        branching_point.created_at
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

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

        let mut query_builder = sqlx::QueryBuilder::new("INSERT INTO conversation_messages (id, conversation_id, role, content, created_at) VALUES ");

        for (id, cid, role, content, created_at) in values {
            query_builder.push("((");
            query_builder.push_bind(id);
            query_builder.push(", ");
            query_builder.push_bind(cid);
            query_builder.push(", ");
            query_builder.push_bind(role);
            query_builder.push(", ");
            query_builder.push_bind(content);
            query_builder.push(", ");
            query_builder.push_bind(created_at);
            query_builder.push("))");
        }

        let query = query_builder.build();
        query.execute(&mut *tx)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;
    }

    tx.commit().await.map_err(crate::error::AppError::DatabaseError)?;

    Ok(Json(serde_json::json!({ "id": new_cid })))
}
