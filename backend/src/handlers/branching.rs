use axum::{Json, extract::{Path, State}};
use std::collections::HashMap;
use std::sync::Arc;
use tracing::debug;
use uuid::Uuid;
use crate::db::AppState;
use crate::error::AppResult;
use crate::llm::{build_messages, call_llm};
use crate::models::{BranchRequest, BranchResponse};
use crate::tree;

/// Branch a specific assistant message: create a sibling variant with a new response.
///
/// The new message is a sibling of the target (same parent_message_id as the target).
/// After insertion, the target's branch_viewed_child_variant is updated to point to
/// the new sibling, so the tree walk follows the new branch.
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

    // 7. Insert new assistant message as sibling of target (new variant under target's parent).
    let sibling_parent = target.parent_message_id.clone();

    // Validate the full navigation path from target → root.
    //
    // Walk up from the target to root in the DB to get each ancestor.
    // At each ancestor, check that the frontend's declared
    // `branch_viewed_child_variant` matches the target's actual variant
    // at that level. A mismatch means the user's navigation state is
    // stale — they last viewed a different sibling but are now
    // branching from another.
    //
    // For ancestors not in the request, default to 1 (first child).
    let mut current_id = target_id.clone();
    loop {
        // Get the parent of current_id.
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

        // Get the variant of current_id among parent's children.
        let actual_variant: i64 = sqlx::query_scalar!(
            "SELECT variant FROM conversation_messages WHERE id = ?",
            current_id
        )
        .fetch_one(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        // Check the frontend's declared navigation state for this parent.
        // Default = 1 (first child) when not present in the request.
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

        // Move up to the parent.
        current_id = parent_id;
    }

    // Find the max variant among existing siblings (children of target's parent), then use max + 1.
    let max_variant = sqlx::query_scalar!(
        "SELECT COALESCE(MAX(variant), 0) FROM conversation_messages WHERE parent_message_id = ?",
        sibling_parent.as_deref()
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
        sibling_parent.as_ref(),
        new_variant,
    )
    .execute(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // Update the sibling parent's branch_viewed_child_variant to point to the new sibling.
    if let Some(ref parent_id) = sibling_parent {
        sqlx::query!(
            "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ?",
            new_variant,
            parent_id
        )
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    // Update the target's branch_viewed_child_variant to point to the new sibling.
    // This ensures the tree walk follows the new branch after the operation.
    // Only user messages have a bvcv column — assistant messages do not.
    let target_role: String = sqlx::query_scalar!(
        "SELECT role FROM conversation_messages WHERE id = ?",
        &target_id
    )
    .fetch_one(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    if target_role == "user" {
        sqlx::query!(
            "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ?",
            new_variant,
            &target_id
        )
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    debug!(
        "branch_message conversation_id={} target={} new_variant={} reply_len={}",
        &target_conv_id, payload.message_id, new_variant, reply.len()
    );

    // Build full branch_viewed_child_variant map (all values, including default=1).
    // Use the frontend's navigation state to determine which path the user is on,
    // then derive bvcv from that path. This ensures bvcv reflects the user's
    // actual navigation even if the DB has stale values.
    let messages: Vec<crate::models::ConversationMessage> = sqlx::query_as!(
        crate::models::ConversationMessage,
        "SELECT id, conversation_id, role, content, created_at, parent_message_id, variant, branch_viewed_child_variant FROM conversation_messages WHERE conversation_id = ? ORDER BY created_at ASC",
        &target_conv_id
    )
    .fetch_all(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // Build parent → children map
    let mut parent_children: HashMap<String, Vec<&crate::models::ConversationMessage>> = HashMap::new();
    for msg in &messages {
        if let Some(ref pid) = msg.parent_message_id {
            parent_children.entry(pid.clone()).or_default().push(msg);
        }
    }

    // Sort children by variant for each parent
    for children in parent_children.values_mut() {
        children.sort_by_key(|m| m.variant);
    }

    // Walk from root to current leaf using frontend's bvcv (with defaults).
    let root_id = tree::find_root(&state.db, &target_conv_id).await?.ok_or_else(|| {
        crate::error::AppError::InternalError(anyhow::anyhow!("No root message found"))
    })?;

    let mut current_id = root_id.clone();
    let mut branch_viewed_child_variant: HashMap<String, i64> = HashMap::new();

    // Use the frontend's bvcv for the walk — it is the ground truth navigation
    // state. The frontend sends its current navigation state with each operation;
    // the backend validates it and returns it in the response. The DB already
    // contains this state (persisted on the previous operation), so DB values
    // should match. Using the frontend's payload directly ensures the backend's
    // walk and response stay consistent with the frontend's ground truth.
    // Reject payload bvcv entries that reference nodes not present in this
    // conversation — silently dropping them would mask a navigation-state bug.
    let existing_ids: std::collections::HashSet<String> = messages
        .iter()
        .filter_map(|m| m.id.as_ref().map(|s| s.to_string()))
        .collect();
    let unknown_keys: Vec<String> = payload
        .branch_viewed_child_variant
        .keys()
        .filter(|id| !existing_ids.contains(id.as_str()))
        .cloned()
        .collect();
    if !unknown_keys.is_empty() {
        return Err(crate::error::AppError::ValidationError(
            format!(
                "branch_viewed_child_variant references unknown node(s) in conversation {}: {}",
                target_conv_id,
                unknown_keys.join(", ")
            ),
        ));
    }
    let effective_bvcv: std::collections::HashMap<String, i64> =
        payload.branch_viewed_child_variant.clone();

    // Only user-role nodes carry a meaningful bvcv; assistant nodes have a
    // single child at variant 1 and keep the column default.
    let user_ids: std::collections::HashSet<String> = messages
        .iter()
        .filter(|m| m.role == "user")
        .filter_map(|m| m.id.as_ref().map(|s| s.to_string()))
        .collect();

    loop {
        let children = parent_children.get(&current_id);
        let Some(first_child) = children.and_then(|c| c.first()) else {
            break; // No children — this is a leaf
        };

        // Get the viewed child variant
        let viewed: i64 = effective_bvcv.get(&current_id).copied().unwrap_or(1);

        // Find the child with the viewed variant
        let target_child = if viewed > 1 {
            children
                .iter()
                .flat_map(|c| c.iter())
                .find(|m| m.variant == viewed)
        } else {
            Some(first_child)
        };

        let Some(target) = target_child else {
            return Err(crate::error::AppError::ValidationError(
                format!(
                    "branch_viewed_child_variant[{}] = {} but no child with that variant exists in conversation {}",
                    current_id, viewed, target_conv_id
                ),
            ));
        };

        let target_id = target.id.as_ref().map(|s| s.to_string());
        let Some(tid) = target_id else { break };

        // Set bvcv for current node on the path — only user nodes have a
        // meaningful bvcv (assistant nodes have a single child at variant 1).
        if user_ids.contains(&current_id) {
            branch_viewed_child_variant.insert(current_id.clone(), target.variant);
        }

        current_id = tid;
    }

    // After the branch, the grandparent's bvcv must point to the new sibling
    // (the active path now includes it). The walk followed the input bvcv
    // to find the active path, but doesn't know about the new sibling.
    if let Some(ref grandparent_id) = sibling_parent {
        branch_viewed_child_variant.insert(grandparent_id.clone(), new_variant);
    }

    // Persist the walk's computed bvcv to the database.
    // The walk followed the frontend's bvcv (ground truth navigation state)
    // to find the active path, then computed the post-edit bvcv by walking
    // the tree. This includes the new sibling in the active path.
    for (id, variant) in &branch_viewed_child_variant {
        sqlx::query!(
            "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ?",
            *variant, id
        )
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    // Build selected_path_variants by walking the tree from root using the
    // walk's computed bvcv.
    let selected_path_variants = tree::walk_selected_path(&state.db, &target_conv_id, None).await?;

    Ok(Json(BranchResponse {
        conversation_id: target_conv_id,
        assistant_message_id: new_msg_id,
        parent_message_id: sibling_parent.clone().unwrap_or_default(),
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
///
/// This is a **parent-chain walk** (not a tree walk): it finds root by walking
/// up the `parent_message_id` chain, then walks down from root to the target
/// following the first child at each level. Unlike `walk_selected_path()`, it
/// does NOT follow `branch_viewed_child_variant` — it always takes the first
/// child path. This is intentional: forking needs the linear ancestor chain
/// (the full history from root to target), not the tree-derived active path.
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

        // Find the first child of current node (to check if children exist).
        let child = sqlx::query!(
            "SELECT id FROM conversation_messages WHERE parent_message_id = ? ORDER BY variant ASC LIMIT 1",
            current_id
        )
        .fetch_one(&state.db)
        .await
        .ok();

        if child.is_none() {
            break; // No more children.
        }

        // Get the viewed child variant of the CURRENT node.
        let current_viewed: i64 = sqlx::query_scalar!(
            "SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?",
            current_id
        )
        .fetch_one(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        let child_id = child.unwrap().id.ok_or_else(|| {
            crate::error::AppError::InternalError(anyhow::anyhow!("Child message has no id"))
        })?;

        if current_viewed > 1 {
            let target = sqlx::query_scalar!(
                "SELECT id FROM conversation_messages WHERE parent_message_id = ? AND variant = ?",
                current_id.clone(),
                current_viewed
            )
            .fetch_optional(&state.db)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;

            if let Some(id) = target {
                current_id = id.ok_or_else(|| {
                    crate::error::AppError::InternalError(
                        anyhow::anyhow!(
                            "child message row (parent = {}, variant = {}) has NULL id",
                            current_id, current_viewed
                        )
                    )
                })?;
            } else {
                current_id = child_id;
            }
        } else {
            current_id = child_id;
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
