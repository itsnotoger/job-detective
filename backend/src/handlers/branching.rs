use axum::{Json, extract::{Path, State}};
use std::collections::HashMap;
use std::sync::Arc;
use tracing::debug;
use uuid::Uuid;
use crate::db::AppState;
use crate::error::AppResult;
use crate::handlers::bvcv::{validate_dense_bvcv, PathCheck};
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

    let target_id = target.id;
    let target_conv_id = target.conversation_id;

    // Guard: a branch target must be an assistant message. User messages (and
    // any other role) cannot be branched — reject before any LLM call or write.
    if target.role != "assistant" {
        return Err(crate::error::AppError::ValidationError(format!(
            "cannot branch {}: branch target must be an assistant message (role: {})",
            target_id, target.role
        )));
    }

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

    // Validate the dense bvcv payload against the conversation's current
    // tree. The shared validator runs all four checks (unknown keys, missing
    // keys, child exists, path consistency up-walk target → root) before the
    // sibling INSERT — a miss is a 400, never a default. The max_variant
    // SELECT below still sees the current (pre-INSERT) state.
    validate_dense_bvcv(
        &state,
        &target_conv_id,
        &payload.branch_viewed_child_variant,
        PathCheck::TargetViewed(&payload.message_id),
    )
    .await?;

    // Transaction: max_variant SELECT (inside the tx — it must see
    // uncommitted state for max+1 consistency; the UNIQUE
    // (parent_message_id, variant) constraint is the concurrency backstop),
    // the sibling INSERT, and the bvcv persist loop. A mid-sequence failure
    // rolls back via `Transaction: Drop` (no explicit rollback).
    let mut tx = state.db.begin().await?;

    // Find the max variant among existing siblings (children of target's parent), then use max + 1.
    let max_variant = sqlx::query_scalar!(
        "SELECT COALESCE(MAX(variant), 0) FROM conversation_messages WHERE parent_message_id = ?",
        sibling_parent.as_deref()
    )
    .fetch_one(&mut *tx)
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
    .execute(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    debug!(
        "branch_message conversation_id={} target={} new_variant={} reply_len={}",
        &target_conv_id, payload.message_id, new_variant, reply.len()
    );

    // Build the COMPLETE post-op dense bvcv map in memory — this is the
    // response map: the payload with parent(target) repointed to the new
    // sibling (max+1) — the view now follows the new branch. The new sibling
    // is a leaf, so it carries no entry. parent(target) already has a payload
    // entry (it has children — the target plus the new sibling); direct index.
    let mut branch_viewed_child_variant: HashMap<String, i64> =
        payload.branch_viewed_child_variant.clone();
    if let Some(ref parent_id) = sibling_parent {
        branch_viewed_child_variant.insert(parent_id.clone(), new_variant);
    }

    // Persist the complete post-op map (== the response map), scoped to the
    // conversation.
    for (id, variant) in &branch_viewed_child_variant {
        sqlx::query!(
            "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ? AND conversation_id = ?",
            *variant, id, &target_conv_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    tx.commit()
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    // Build selected_path_variants by walking the tree from root using the
    // freshly persisted bvcv (on the pool, after commit).
    let selected_path_variants = tree::walk_selected_path(&state.db, &target_conv_id).await?;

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
            return Ok(row.id);
        }

        match row.parent_message_id {
            Some(parent_id) => current_id = parent_id,
            None => {
                // Reached root without finding a user message; return root itself.
                let id = row.id;
                return Ok(id);
            }
        }
    }
}

/// Walk from root to target message, collecting `(role, content)` pairs.
///
/// Finds root by walking up the `parent_message_id` chain, then walks down from
/// root to the target following the **viewed** child
/// (`branch_viewed_child_variant`) at each level — the same path the frontend is
/// currently displaying. A branch's LLM history must match the conversation the
/// user is actually looking at, so a non-default viewed child is followed.
/// A viewed variant with no matching child is an invariant violation (loud
/// `InternalError`, no silent first-child fallback). Reaching a leaf before the
/// target stops the walk and returns the history collected so far.
async fn walk_path_to_target(
    state: &Arc<AppState>,
    target_id: &str,
) -> AppResult<Vec<(String, String)>> {
    // Find root: walk parent chain until parent_message_id IS NULL.
    let root_id = find_root(&state.db, target_id).await?;

    // Walk from root to target, following the viewed child at each level.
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

        // First child of the current node (variant 1). A real DB error surfaces;
        // only a genuine "no children" result ends the walk.
        let first_child = sqlx::query!(
            "SELECT id FROM conversation_messages WHERE parent_message_id = ? ORDER BY variant ASC LIMIT 1",
            current_id
        )
        .fetch_optional(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        let Some(first_child) = first_child else {
            break; // Leaf reached before the target.
        };
        let first_child_id = first_child.id;

        // Viewed child variant of the current node. Variant 1 is the first child;
        // any other viewed variant must exist (a missing one is an invariant
        // violation, not something to silently absorb).
        let current_viewed: i64 = sqlx::query_scalar!(
            "SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?",
            current_id
        )
        .fetch_one(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        if current_viewed > 1 {
            let viewed = sqlx::query_scalar!(
                "SELECT id FROM conversation_messages WHERE parent_message_id = ? AND variant = ?",
                current_id.clone(),
                current_viewed
            )
            .fetch_optional(&state.db)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;

            // A non-default viewed variant must exist on the path to the target.
            current_id = viewed.ok_or_else(|| {
                crate::error::AppError::InternalError(
                    anyhow::anyhow!(
                        "walk_path_to_target: no child with variant {} under parent {} on path to target {}",
                        current_viewed, current_id, target_id
                    ),
                )
            })?;
        } else {
            current_id = first_child_id;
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
