use axum::{Json, extract::{Path, State}};
use std::collections::HashMap;
use std::sync::Arc;
use tracing::warn;
use uuid::Uuid;
use crate::db::AppState;
use crate::error::AppResult;
use crate::llm::{build_messages, call_llm};
use crate::models::{BranchRequest, BranchResponse};

/// Count siblings of a parent message (children whose parent_message_id = parent_id).
async fn count_siblings(state: &Arc<AppState>, parent_id: &str) -> Result<i64, crate::error::AppError> {
    let count: i64 = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM conversation_messages WHERE parent_message_id = ?",
        parent_id
    )
    .fetch_one(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;
    Ok(count)
}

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

    // Validate branch_viewed_child_variant for the sibling_parent if present in the request.
    if let Some(&viewed_variant) = payload.branch_viewed_child_variant.get(&sibling_parent) {
        let sibling_count = count_siblings(&state, &sibling_parent).await?;
        if viewed_variant < 1 || viewed_variant > sibling_count {
            return Err(crate::error::AppError::ValidationError(
                format!(
                    "branch_viewed_child_variant[{}] = {} is out of range [1, {}]",
                    &sibling_parent, viewed_variant, sibling_count
                ),
            ));
        }
    }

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

    // Update the sibling_parent's branch_viewed_child_variant to point to the new sibling.
    sqlx::query!(
        "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ?",
        new_variant,
        &sibling_parent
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

    // Build selected_path_variants: walk up from new_msg_id to root, look up each variant.
    let new_path = {
        let mut path = Vec::new();
        let mut current = Some(new_msg_id.clone());
        let mut visited = std::collections::HashSet::new();
        while let Some(id) = current {
            path.push(id.clone());
            if !visited.insert(id.clone()) { break; }
            let row = sqlx::query!(
                "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
                id
            )
            .fetch_one(&state.db)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;
            current = row.parent_message_id;
        }
        path.reverse();
        path
    };

    let messages_by_id: HashMap<String, i64> = sqlx::query_as!(
        crate::models::ConversationMessage,
        "SELECT id, conversation_id, role, content, created_at, parent_message_id, variant, branch_viewed_child_variant FROM conversation_messages WHERE conversation_id = ? ORDER BY created_at ASC",
        &target_conv_id
    )
    .fetch_all(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?
    .into_iter()
    .filter_map(|m| m.id.as_deref().map(|id| (id.to_string(), m.variant)))
    .collect();
    let selected_path_variants: Vec<(String, i64)> = new_path
        .iter()
        .filter_map(|id| messages_by_id.get(id).map(|v| (id.to_string(), *v)))
        .collect();

    // Build sparse branch_viewed_child_variant map (only non-default values).
    let branch_viewed_child_variant: HashMap<String, i64> = sqlx::query_as!(
        crate::models::ConversationMessage,
        "SELECT id, conversation_id, role, content, created_at, parent_message_id, variant, branch_viewed_child_variant FROM conversation_messages WHERE conversation_id = ? ORDER BY created_at ASC",
        &target_conv_id
    )
    .fetch_all(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?
    .into_iter()
    .filter_map(|m| {
        m.id.as_ref().filter(|_| m.branch_viewed_child_variant != 1).map(|id| {
            (id.to_string(), m.branch_viewed_child_variant)
        })
    })
    .collect();

    Ok(Json(BranchResponse {
        conversation_id: target_conv_id,
        assistant_message_id: new_msg_id,
        parent_message_id: sibling_parent,
        variant: new_variant,
        reply,
        selected_path_variants,
        branch_viewed_child_variant,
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

/// Update selected_path: walk up from target to root, replace leaf with new_message_id.
async fn update_selected_path_for_branch(
    state: &Arc<AppState>,
    conversation_id: &str,
    target_id: &str,
    new_message_id: &str,
) -> AppResult<()> {
    // Walk up from target to root.
    let mut path = Vec::new();
    let mut current = Some(target_id.to_string());
    let mut visited = std::collections::HashSet::new();
    while let Some(id) = current {
        path.push(id.clone());
        if !visited.insert(id.clone()) { break; } // cycle guard
        let row = sqlx::query!(
            "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
            id
        )
        .fetch_one(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        current = row.parent_message_id;
    }
    path.reverse();

    // Replace leaf position with new sibling.
    let leaf_idx = path.len() - 1;
    path[leaf_idx] = new_message_id.to_string();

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
