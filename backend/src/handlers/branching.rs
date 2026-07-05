use axum::{Json, extract::{Path, State}};
use std::sync::Arc;
use tracing::warn;
use uuid::Uuid;
use crate::db::AppState;
use crate::error::AppResult;
use crate::llm::{build_messages, call_llm};
use crate::models::{BranchRequest, BranchResponse};

/// Branch a specific assistant message: create a sibling variant with a new response.
///
/// Conversion boundary: this function receives a message ID (tree model) and must
/// translate it to a path position to update selected_path. The target may or may not
/// be on the active path, so three cases are handled:
///
/// 1. Target on path: replace its position with the new sibling ID.
/// 2. Target off-path but parent on path: clip the path at the parent position,
///    then extend with the new sibling (tree→path conversion at branch boundary).
/// 3. Parent also off-path: append to end (edge case for deeply nested off-path siblings).
///
/// The `variant` field is tree-only (no representation in selected_path).
/// The frontend tracks variants via displayedVariant (message-ID-keyed map).
pub async fn branch_message(
    State(state): State<Arc<AppState>>,
    Path(_conversation_id): Path<String>,
    Json(payload): Json<BranchRequest>,
) -> AppResult<Json<BranchResponse>> {
    // 1. Fetch target message.
    let target = sqlx::query!(
        "SELECT id, conversation_id, role, content, parent_message_id, variant
         FROM conversation_messages WHERE id = ?",

        payload.message_id
    )
    .fetch_one(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let target_id = target.id.ok_or_else(|| {
        crate::error::AppError::InternalError(anyhow::anyhow!("Target message has no id"))
    })?;
    let target_conv_id = target.conversation_id.ok_or_else(|| {
        crate::error::AppError::InternalError(anyhow::anyhow!("Target message has no conversation_id"))
    })?;
    let target_variant = target.variant;

    // 2. Walk up parent chain from target to find the user message (the edited one).
    let user_message_id = find_user_message_at_branch(&state, &target_id).await?;

    // 3. Walk from root to target, collecting messages in order.
    let history = walk_path_to_target(&state, &target_id).await?;

    // 4. Fetch the actual content of the trailing user message.
    let user_content = sqlx::query_scalar!(
        "SELECT content FROM conversation_messages WHERE id = ?",
        &user_message_id
    )
    .fetch_one(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // 5. Build messages array with system prompt + user background + history.
    let messages = build_messages(&state, &history, Some(&user_content)).await;

    // 6. Call LLM (returns mock response when JD_TEST_MODE=1).
    let model_id = get_model_id(&state, &target_conv_id).await?;
    let reply = call_llm(
        &state.client,
        state.provider_type,
        &state.api_key,
        &state.api_url,
        &model_id,
        &messages,
    )
    .await?;

    // 7. Insert new assistant message as sibling of target (same parent, next variant).
    let sibling_parent = target.parent_message_id.clone().ok_or_else(|| {
        crate::error::AppError::InternalError(anyhow::anyhow!("Target message has no parent_message_id"))
    })?;
    // Find the max variant among existing siblings, then use max + 1.
    let max_variant = sqlx::query_scalar!(
        "SELECT COALESCE(MAX(variant), 0) FROM conversation_messages WHERE parent_message_id = ?",
        &sibling_parent
    )
    .fetch_one(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;
    let new_variant = max_variant + 1;
    let new_msg_id = Uuid::new_v4().to_string();
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content, parent_message_id, variant)
         VALUES (?, ?, ?, ?, ?, ?)",
        new_msg_id,
        &target_conv_id,
        "assistant",
        &reply,
        &sibling_parent,
        new_variant,
    )
    .execute(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // 8. Update selected_path: replace target's position with new message ID.
    update_selected_path_for_branch(&state, &target_conv_id, &target_id, &new_msg_id).await?;

    warn!(
        "branch_message conversation_id={} target={} new_variant={} reply_len={}",
        &target_conv_id, payload.message_id, new_variant, reply.len()
    );

    Ok(Json(BranchResponse {
        conversation_id: target_conv_id,
        assistant_message_id: new_msg_id,
        parent_message_id: sibling_parent,
        variant: new_variant,
        reply,
    }))
}

/// Walk up the parent chain from `msg_id` to find the user message at this branch point.
async fn find_user_message_at_branch(
    state: &Arc<AppState>,
    msg_id: &str,
) -> AppResult<String> {
    let mut current_id = msg_id.to_string();
    let mut visited = std::collections::HashSet::new();

    loop {
        if !visited.insert(current_id.clone()) {
            return Err(crate::error::AppError::InternalError(
                anyhow::anyhow!("Cycle detected while walking parent chain"),
            ));
        }

        let row = sqlx::query!(
            "SELECT id, role, parent_message_id FROM conversation_messages WHERE id = ?",
            current_id
        )
        .fetch_one(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        if row.role == "user" {
            return Ok(row.id.ok_or_else(|| {
                crate::error::AppError::InternalError(anyhow::anyhow!("Message has no id"))
            })?);
        }

        match row.parent_message_id {
            Some(parent_id) => current_id = parent_id,
            None => {
                // Reached root without finding a user message; return root itself.
                let id = row.id.ok_or_else(|| {
                    crate::error::AppError::InternalError(anyhow::anyhow!("Message has no id"))
                })?;
                return Ok(id);
            }
        }
    }
}

/// Walk from root to target message, collecting (role, content) pairs.
async fn walk_path_to_target(
    state: &Arc<AppState>,
    target_id: &str,
) -> AppResult<Vec<(String, String)>> {
    // Find root: walk parent chain until parent_message_id IS NULL.
    let root_id = find_root(&state.db, target_id).await?;

    // Walk from root to target, always following the first child.
    let mut current_id = root_id;
    let mut history = Vec::new();

    loop {
        let row = sqlx::query!(
            "SELECT role, content FROM conversation_messages WHERE id = ?",
            current_id
        )
        .fetch_one(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        history.push((row.role, row.content));

        if current_id == target_id {
            break;
        }

        // Find the first child of current node.
        let child = sqlx::query!(
            "SELECT id FROM conversation_messages WHERE parent_message_id = ? ORDER BY created_at ASC LIMIT 1",
            current_id
        )
        .fetch_one(&state.db)
        .await
        .ok();

        match child {
            Some(c) => current_id = c.id.ok_or_else(|| {
                crate::error::AppError::InternalError(anyhow::anyhow!("Child message has no id"))
            })?,
            None => break, // No more children.
        }
    }

    Ok(history)
}

/// Find the root message by walking up the parent chain.
async fn find_root(pool: &sqlx::SqlitePool, msg_id: &str) -> AppResult<String> {
    let mut current_id = msg_id.to_string();
    let mut visited = std::collections::HashSet::new();

    while let Some(row) = sqlx::query!(
        "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
        current_id
    )
    .fetch_optional(pool)
    .await
    .map_err(crate::error::AppError::DatabaseError)?
    {
        if !visited.insert(current_id.clone()) {
            return Err(crate::error::AppError::InternalError(
                anyhow::anyhow!("Cycle detected while finding root"),
            ));
        }

        match row.parent_message_id {
            Some(parent_id) => current_id = parent_id,
            None => return Ok(current_id),
        }
    }

    Ok(current_id)
}

/// Update selected_path: replace target's position with new_message_id.
async fn update_selected_path_for_branch(
    state: &Arc<AppState>,
    conversation_id: &str,
    target_id: &str,
    new_message_id: &str,
) -> AppResult<()> {
    let path_row = sqlx::query!(
        "SELECT selected_path FROM conversations WHERE id = ?",
        conversation_id
    )
    .fetch_one(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let mut path: Vec<String> = serde_json::from_str(&path_row.selected_path)
        .unwrap_or_default();

    match path.iter().position(|id| id == target_id) {
        Some(idx) => {
            // Target is on the active path: replace its position.
            path[idx] = new_message_id.to_string();
        }
        None => {
            // Target is off-path but parent is on path: clip at parent, extend with new sibling.
            // Find the parent (last element of path that is an ancestor of target).
            let parent_id = find_parent_on_path(&state.db, &path, target_id).await?;
            if let Some(parent_pos) = path.iter().position(|id| id == &parent_id) {
                // Clip at parent position + 1.
                path.truncate(parent_pos + 1);
                path.push(new_message_id.to_string());
            } else {
                // Parent also off-path: append to end.
                path.push(new_message_id.to_string());
            }
        }
    }

    let path_json = serde_json::to_string(&path).unwrap_or_default();
    sqlx::query!(
        "UPDATE conversations SET selected_path = ? WHERE id = ?",
        path_json,
        conversation_id
    )
    .execute(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    Ok(())
}

/// Find the parent of `target_id` that lies on `path`, if any.
async fn find_parent_on_path(
    pool: &sqlx::SqlitePool,
    path: &[String],
    target_id: &str,
) -> AppResult<String> {
    // Walk target's parent chain; return the first one found in path.
    let mut current_id = target_id.to_string();
    let mut visited = std::collections::HashSet::new();

    loop {
        if !visited.insert(current_id.clone()) {
            break;
        }

        let row = sqlx::query!(
            "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
            current_id
        )
        .fetch_one(pool)
        .await
        .ok();

        match row.and_then(|r| r.parent_message_id) {
            Some(parent_id) => {
                if path.contains(&parent_id) {
                    return Ok(parent_id);
                }
                current_id = parent_id;
            }
            None => break,
        }
    }

    // Fallback: return the last element of path.
    Ok(path.last().cloned().unwrap_or_default())
}

/// Get the model_id for a conversation.
async fn get_model_id(state: &Arc<AppState>, conversation_id: &str) -> AppResult<String> {
    let row = sqlx::query!(
        "SELECT model_id FROM conversations WHERE id = ?",
        conversation_id
    )
    .fetch_one(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    Ok(row.model_id.unwrap_or_else(|| "default".to_string()))
}
