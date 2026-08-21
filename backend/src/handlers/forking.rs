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
use crate::tree;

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

    // 1. Verify the forking point exists and belongs to the parent conversation.
    let forking_msg = sqlx::query!(
        "SELECT id, conversation_id, role, content, parent_message_id, variant
         FROM conversation_messages WHERE id = ?",
        forking_point_id
    )
    .fetch_one(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let forking_conv_id = forking_msg.conversation_id;
    if forking_conv_id != *parent_conv_id {
        return Err(crate::error::AppError::ValidationError(
            format!(
                "forking point {} is not in conversation {}",
                forking_point_id, parent_conv_id
            ),
        ));
    }

    // 2. Validate the navigation path from the forking point to root.
    //
    // Mirror of branch_message: at each ancestor, the frontend's declared
    // branch_viewed_child_variant must match the forking point's actual
    // variant at that level. A mismatch means the forking point is not on the
    // currently-viewed path — reject it. For ancestors not in the request,
    // default to 1 (first child).
    let mut current_id = forking_point_id.clone();
    loop {
        let parent_opt = sqlx::query_scalar!(
            "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
            current_id
        )
        .fetch_optional(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        let parent_id = match parent_opt {
            Some(Some(pid)) => pid,
            _ => break, // Reached root (no parent).
        };

        let actual_variant: i64 = sqlx::query_scalar!(
            "SELECT variant FROM conversation_messages WHERE id = ?",
            current_id
        )
        .fetch_one(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        let viewed = payload
            .branch_viewed_child_variant
            .get(&parent_id)
            .copied()
            .unwrap_or(1);

        if viewed != actual_variant {
            return Err(crate::error::AppError::ValidationError(
                format!(
                    "branch_viewed_child_variant[{}] = {} does not match child's variant {}",
                    parent_id, viewed, actual_variant
                ),
            ));
        }

        current_id = parent_id;
    }

    // Validate that every request bvcv entry refers to an existing child of its
    // declared parent BEFORE persisting. A dangling entry would be written onto
    // the source conversation and later trip the tree walk. Mirrors the
    // chat/branch child-exists validation.
    for (id, variant) in &payload.branch_viewed_child_variant {
        let exists: Option<String> = sqlx::query_scalar!(
            "SELECT id FROM conversation_messages WHERE parent_message_id = ? AND variant = ?",
            id, *variant
        )
        .fetch_optional(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        if exists.is_none() {
            return Err(crate::error::AppError::ValidationError(format!(
                "branch_viewed_child_variant[{}] = {} but no child with that variant exists in conversation {}",
                id, variant, parent_conv_id
            )));
        }
    }

    // 3. Persist the frontend's navigation state to the source conversation.
    // Forking switches the user to the new conversation, but returning to the
    // source must restore the path they were viewing. Persist the request's
    // bvcv onto the source conversation's messages, scoped to that
    // conversation so a key referencing another conversation is a no-op.
    for (id, variant) in &payload.branch_viewed_child_variant {
        sqlx::query!(
            "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ? AND conversation_id = ?",
            *variant, id, parent_conv_id
        )
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    // 4. Walk up from forking_point_id to root, collecting message IDs in order.
    let path_to_root = walk_up_to_root(&state.db, forking_point_id).await?;

    // 5. Fetch all messages along that path (in root-to-forking order).
    let messages = fetch_messages_by_ids(&state.db, &path_to_root).await?;

    if messages.is_empty() {
        return Err(crate::error::AppError::InternalError(
            anyhow::anyhow!("No messages found along the fork path"),
        ));
    }

    // 6. Create a new conversation as a child of the parent.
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

    // 7. Copy messages into the new conversation with new UUIDs. Each copied
    // message's parent is the PREVIOUS COPIED message's new id (None for the
    // root), so the clone is a connected linear chain.
    let mut new_ids: Vec<String> = Vec::with_capacity(messages.len());
    for msg in &messages {
        let new_id = Uuid::new_v4().to_string();
        // Parent = the previous copy's new id; None for the first (root).
        let parent_id_ref: Option<&str> = new_ids.last().map(|s| s.as_str());

        // Each clone is the SOLE child of its new parent (the linear clone
        // chain), so it is always variant 1. The source's variant (sibling
        // position in the original tree) has no meaning in a linear clone and
        // would make the empty response bvcv (default 1) inconsistent, causing
        // the next chat/branch in the forked conversation to 400.
        sqlx::query!(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, parent_message_id, variant)
             VALUES (?, ?, ?, ?, ?, ?)",
            new_id,
            &new_conv_id,
            &msg.role,
            &msg.content,
            parent_id_ref,
            1,
        )
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        new_ids.push(new_id);
    }

    // 8. Build selected_path_variants for the forked conversation by walking
    // the tree. The clone is a single linear path, so this is the cloned chain.
    let selected_path_variants = tree::walk_selected_path(&state.db, &new_conv_id).await?;

    // 9. The fork is a linear clone with no branching, so its bvcv is empty.
    // (A non-empty map would key regenerated UUIDs, but a linear path carries
    // no non-default viewed-child state.)
    let branch_viewed_child_variant: HashMap<String, i64> = HashMap::new();

    Ok(Json(ForkResponse {
        id: new_conv_id,
        selected_path_variants,
        branch_viewed_child_variant,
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

    Ok(row.model_id.ok_or_else(|| {
        crate::error::AppError::InternalError(
            anyhow::anyhow!("conversation {} has no model_id", conv_id),
        )
    })?)
}

#[derive(Deserialize)]
pub struct ForkParams {
    pub parent_id: String,
}
