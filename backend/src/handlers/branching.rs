use axum::{routing::{get, post, put}, Router, Json, extract::{Path, State}};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use sqlx::sqlite::SqlitePool;
use reqwest::Client;
use crate::db::AppState;
use crate::models::{Conversation, ConversationMessage, BranchRequest};
use uuid::Uuid;
use chrono::NaiveDateTime;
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

    let branching_point_row = sqlx::query("SELECT id, conversation_id, role, content, created_at FROM conversation_messages WHERE id = ?")
        .bind(&payload.branching_point_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    let branching_point = ConversationMessage {
        id: branching_point_row.try_get::<String, _>("id").map_err(crate::error::AppError::DatabaseError)?,
        conversation_id: branching_point_row.try_get::<String, _>("conversation_id").map_err(crate::error::AppError::DatabaseError)?,
        role: branching_point_row.try_get::<String, _>("role").map_err(crate::error::AppError::DatabaseError)?,
        content: branching_point_row.try_get::<String, _>("content").map_err(crate::error::AppError::DatabaseError)?,
        created_at: branching_point_row.try_get::<NaiveDateTime, _>("created_at").map_err(crate::error::AppError::DatabaseError)?,
    };

    let parent_conv_row = sqlx::query("SELECT id, application_id, title, content, model_id, base_url FROM conversations WHERE id = ?")
        .bind(&parent_id_str)
        .fetch_one(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    let parent_conv = Conversation {
        id: parent_conv_row.try_get::<String, _>("id").map_err(crate::error::AppError::DatabaseError)?,
        application_id: Some(parent_conv_row.try_get::<String, _>("application_id")
            .map_err(crate::error::AppError::DatabaseError)?
            .to_string()),
        title: parent_conv_row.try_get::<String, _>("title").map_err(crate::error::AppError::DatabaseError)?,
        content: parent_conv_row.try_get::<String, _>("content").map_err(crate::error::AppError::DatabaseError)?,
        model_id: parent_conv_row.try_get::<String, _>("model_id").map_err(crate::error::AppError::DatabaseError)?,
        base_url: parent_conv_row.try_get::<String, _>("base_url").map_err(crate::error::AppError::DatabaseError)?,
    };

    let new_cid = Uuid::new_v4().to_string();
    let new_title = format!("Branch of {}", parent_conv.title);

    sqlx::query(
        "INSERT INTO conversations (id, application_id, title, content, model_id, base_url, parent_id) VALUES (?, ?, ?, ?, ?, ?, ?)"
    )
    .bind(&new_cid)
    .bind(&parent_conv.application_id)
    .bind(&new_title)
    .bind(&parent_conv.content)
    .bind(&parent_conv.model_id)
    .bind(&parent_conv.base_url)
    .bind(&parent_id_str)
    .execute(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let messages_to_copy = sqlx::query("SELECT id, conversation_id, role, content, created_at FROM conversation_messages WHERE conversation_id = ? AND created_at <= ? ORDER BY created_at ASC")
        .bind(&parent_conv.id)
        .bind(&branching_point.created_at)
        .fetch_all(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    if !messages_to_copy.is_empty() {
        let mut values = Vec::new();
        for msg in messages_to_copy {
            values.push((
                Uuid::new_v4().to_string(),
                new_cid.clone(),
                msg.try_get::<String, _>("role").map_err(crate::error::AppError::DatabaseError)?,
                msg.try_get::<String, _>("content").map_err(crate::error::AppError::DatabaseError)?,
                msg.try_get::<NaiveDateTime, _>("created_at").map_err(crate::error::AppError::DatabaseError)?,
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
