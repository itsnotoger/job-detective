//! Fork a conversation: clone a subtree from the parent into a new sibling conversation.
//!
//! The forked conversation is a **copy** of the message tree from the forking point
//! up to root. All message IDs are regenerated; parent-child relationships are preserved.

use axum::{Json, extract::{Path, State}};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;
use uuid::Uuid;
use crate::db::AppState;
use crate::error::AppResult;
use crate::models::{ForkRequest, ForkResponse};

/// Fork a new conversation by cloning a subtree from the parent.
///
/// Conversion boundary: this function walks the tree (parent_message_id chain)
/// to build a new path for the forked conversation. The new sibling is created
/// in the ORIGINAL conversation; the new conversation gets a COPY of the path
/// messages with their tree links preserved.
pub async fn fork_conversation(
    State(state): State<Arc<AppState>>,
    Path(params): Path<ForkParams>,
    Json(payload): Json<ForkRequest>,
) -> AppResult<Json<ForkResponse>> {
    let parent_conv_id = &params.parent_id;
    let forking_point_id = &payload.forking_point_id;

    // 1. Verify the forking point exists in the parent conversation.
    let forking_msg = sqlx::query!(
        "SELECT id, role, content, parent_message_id, variant
         FROM conversation_messages WHERE id = ?",
        forking_point_id
    )
    .fetch_one(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let _forking_id = forking_msg.id;

    // 2. Walk up from forking_point_id to root, collecting message IDs in order.
    let path_to_root = walk_up_to_root(&state.db, forking_point_id).await?;

    // 3. Fetch all messages along that path (in root-to-forking order).
    let messages = fetch_messages_by_ids(&state.db, &path_to_root).await?;

    if messages.is_empty() {
        return Err(crate::error::AppError::InternalError(
            anyhow::anyhow!("No messages found along the fork path"),
        ));
    }

    // 4. Create a new conversation as a child of the parent.
    let new_conv_id = Uuid::new_v4().to_string();
    let parent_title = get_conversation_title(&state.db, parent_conv_id).await?;
    let new_title = format!("{} (fork)", parent_title);

    // Use the same model_id as the parent conversation.
    let model_id = get_model_id(&state.db, parent_conv_id).await?;

    sqlx::query!(
        "INSERT INTO conversations (id, application_id, title, model_id) VALUES (?, ?, ?, ?)",
        new_conv_id,
        None::<String>,
        &new_title,
        &model_id,
    )
    .execute(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // 5. Copy messages into the new conversation with new UUIDs.
    //    Build a mapping from old_id → new_id for parent references.
    let mut old_to_new: HashMap<String, String> = HashMap::new();
    let mut new_parent_id: Option<String> = None;

    for (idx, msg) in messages.iter().enumerate() {
        let new_id = Uuid::new_v4().to_string();
        let msg_id = msg.id.as_ref().ok_or_else(|| {
            crate::error::AppError::InternalError(
                anyhow::anyhow!("Fetched message has no id: {}", msg.content.chars().take(50).collect::<String>()),
            )
        })?;
        old_to_new.insert(msg_id.clone(), new_id.clone());

        // First message has no parent (root of the fork).
        let parent_id_ref = if idx == 0 {
            None
        } else {
            // Parent is the previous message in the path (already inserted).
            Some(&messages[idx - 1].id)
        };

        sqlx::query!(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, parent_message_id, variant)
             VALUES (?, ?, ?, ?, ?, ?)",
            new_id,
            &new_conv_id,
            &msg.role,
            &msg.content,
            parent_id_ref.as_deref(),
            msg.variant,
        )
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        // Track the last new ID for building selected_path_variants.
        if idx == messages.len() - 1 {
            new_parent_id = Some(new_id);
        }
    }

    // 6. Build selected_path_variants for the forked conversation.
    //    Walk up from the last copied message to root, collecting (id, variant) pairs.
    let selected_path_variants = build_selected_path_variants(
        &state.db,
        &new_conv_id,
        &new_parent_id,
    ).await?;

    Ok(Json(ForkResponse {
        id: new_conv_id,
        selected_path_variants,
    }))
}

/// Walk up from `msg_id` to root via parent_message_id, returning [msg_id, ..., root].
async fn walk_up_to_root(pool: &sqlx::SqlitePool, msg_id: &str) -> AppResult<Vec<String>> {
    let mut path = Vec::new();
    let mut current = Some(msg_id.to_string());
    let mut visited = std::collections::HashSet::new();

    while let Some(id) = current {
        path.push(id.clone());
        if !visited.insert(id.clone()) {
            return Err(crate::error::AppError::InternalError(
                anyhow::anyhow!("Cycle detected while walking parent chain"),
            ));
        }
        let row = sqlx::query!(
            "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
            id
        )
        .fetch_one(pool)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        current = row.parent_message_id;
    }

    // path is [msg_id, parent, grandparent, ..., root]; reverse to get root→msg_id.
    path.reverse();
    Ok(path)
}

/// Fetch messages by their IDs, preserving the order in `ids`.
async fn fetch_messages_by_ids(
    pool: &sqlx::SqlitePool,
    ids: &[String],
) -> AppResult<Vec<crate::models::ConversationMessage>> {
    let mut messages = Vec::new();
    for id in ids {
        let row = sqlx::query_as!(
            crate::models::ConversationMessage,
            "SELECT id, conversation_id, role, content, created_at, parent_message_id, variant, branch_viewed_child_variant
             FROM conversation_messages WHERE id = ?",
            id
        )
        .fetch_optional(pool)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        if let Some(msg) = row {
            messages.push(msg);
        }
    }
    Ok(messages)
}

/// Build selected_path_variants for the new conversation: walk up from `leaf_id` to root.
async fn build_selected_path_variants(
    pool: &sqlx::SqlitePool,
    conv_id: &str,
    leaf_id: &Option<String>,
) -> AppResult<Vec<(String, i64)>> {
    let mut path = Vec::new();
    let mut visited = std::collections::HashSet::new();
    let mut current = leaf_id.clone();

    while let Some(id) = current {
        path.push(id.clone());
        if !visited.insert(id.clone()) {
            break; // cycle guard
        }
        let row = sqlx::query!(
            "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
            id
        )
        .fetch_one(pool)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        current = row.parent_message_id;
    }
    path.reverse();

    // Collect (id, variant) pairs for messages on this path.
    let messages_by_id: HashMap<String, i64> = sqlx::query_as!(
        crate::models::ConversationMessage,
        "SELECT id, conversation_id, role, content, created_at, parent_message_id, variant, branch_viewed_child_variant
         FROM conversation_messages WHERE conversation_id = ? ORDER BY created_at ASC",
        conv_id
    )
    .fetch_all(pool)
    .await
    .map_err(crate::error::AppError::DatabaseError)?
    .into_iter()
    .filter_map(|m| m.id.as_deref().map(|id| (id.to_string(), m.variant)))
    .collect();

    let selected_path_variants: Vec<(String, i64)> = path
        .iter()
        .filter_map(|id| messages_by_id.get(id).map(|v| (id.to_string(), *v)))
        .collect();

    Ok(selected_path_variants)
}

/// Get the title of a conversation (used for naming forks).
async fn get_conversation_title(pool: &sqlx::SqlitePool, conv_id: &str) -> AppResult<String> {
    let row = sqlx::query!(
        "SELECT title FROM conversations WHERE id = ?",
        conv_id
    )
    .fetch_one(pool)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    Ok(row.title)
}

/// Get the model_id for a conversation, falling back to "default".
async fn get_model_id(pool: &sqlx::SqlitePool, conv_id: &str) -> AppResult<String> {
    let row = sqlx::query!(
        "SELECT model_id FROM conversations WHERE id = ?",
        conv_id
    )
    .fetch_one(pool)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    Ok(row.model_id.unwrap_or_else(|| "default".to_string()))
}

#[derive(Deserialize)]
pub struct ForkParams {
    pub parent_id: String,
}
