//! POST / — The primary tree↔path sync point.
//!
//! This file handles the conversion between the frontend's displayed_path
//! (linear view) and the database's navigation state (branch_viewed_child_variant).
//!
//! Conversion directions:
//! - Path → Tree: handle_chat uses parent_id (from request or tree walk) as parent_message_id
//!   (line 141-148), then inserts new messages with tree fields.
//! - Tree → Path: fetch_history walks message IDs from a path array (path-to-tree lookup) to
//!   build message history for the LLM.
//!
//! Navigation state: branch_viewed_child_variant on conversation_messages is
//! the DENSE map — every node with ≥1 child → the viewed child's variant
//! (including =1 entries). The request carries the COMPLETE pre-op map and
//! the response returns the COMPLETE post-op map (key set = nodes with
//! children, post-op). The backend never derives a value: the shared
//! validator (`crate::handlers::bvcv`) rejects an incomplete or inconsistent
//! payload instead of defaulting.
//!
//! Tree walk (find_current_leaf): starts at root, follows branch_viewed_child_variant
//! at each branching point to find the current leaf message.

use axum::{extract::State, Json};
use std::collections::HashMap;
use std::sync::Arc;
use tracing::{debug, warn};
use crate::db::AppState;
use crate::error::AppResult;
use crate::llm::{build_messages, call_llm};
use crate::handlers::bvcv::{validate_dense_bvcv, PathCheck};
use crate::models::{ChatRequest, ChatResponse, Conversation};
use crate::tree;

/// Fetch message history for a conversation, following the given path.
/// Each ID in `path` is resolved to its (role, content) pair.
pub(crate) async fn fetch_history(
    state: &Arc<AppState>,
    path: &[String],
) -> Result<Vec<(String, String)>, crate::error::AppError> {
    if path.is_empty() {
        return Ok(Vec::new());
    }

    // Walk the path to get messages in order.
    let mut history = Vec::new();
    for msg_id in path {
        let row = sqlx::query!(
            "SELECT role, content FROM conversation_messages WHERE id = ?",
            msg_id
        )
        .fetch_one(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        history.push((row.role, row.content));
    }

    Ok(history)
}


// build_messages is now in llm.rs — imported via crate::llm::build_messages

/// Check if a message has any children. Returns true if it IS a leaf.
async fn is_leaf(state: &AppState, message_id: &str) -> Result<bool, crate::error::AppError> {
    let count: i64 = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM conversation_messages WHERE parent_message_id = ?",
        message_id
    )
    .fetch_one(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;
    Ok(count == 0)
}

pub async fn handle_chat(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<ChatRequest>,
) -> AppResult<Json<ChatResponse>> {
    debug!(
        "POST / message_len={} conversation_id={:?} model={:?}",
        payload.message.len(),
        payload.conversation_id,
        payload.model_id
    );

    // Divergence E: the creation path's `INSERT INTO conversations` is
    // deferred into the write transaction (after the LLM call) — the LLM
    // needs no conversation row (the creation path has no history to load),
    // so an LLM failure or a mid-write failure leaves zero rows instead of
    // orphaning a "New Chat" row.
    let (conversation_id, model_id, new_conv_app_id) = if let Some(id) = payload.conversation_id {
        let row = sqlx::query!(
            "SELECT id, application_id, title, model_id FROM conversations WHERE id = ?",
            id
        )
        .fetch_one(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        let conv = Conversation {
            id: row.id,
            application_id: row.application_id,
            title: row.title,
            model_id: row.model_id,
        };
        let model_id = crate::db::get_conversation_model_id(&state.db, &conv.id).await?;
        (conv.id, model_id, None)
    } else {
        let cid = uuid::Uuid::new_v4().to_string();
        let mid = payload
            .model_id
            .clone()
            .ok_or_else(|| crate::error::AppError::ValidationError("model_id is required when creating a new conversation".to_string()))?;

        let app_id = payload.application_id;
        (cid, mid, Some(app_id))
    };

    // Determine the parent for the new user message and reconstruct the path
    // from the tree (walking up from parent_id to root).
    let parent_id = if let Some(ref pid) = payload.parent_id {
        Some(pid.clone())
    } else {
        // No explicit parent_id — find current leaf by walking tree from root.
        // .ok() is intentional: an empty conversation (no root message) or a
        // corrupted tree (orphaned messages) should not abort the chat — the
        // user message is created at the root level as a best-effort fallback.
        // The error is logged so tree corruption is still observable.
        match tree::find_current_leaf(&state.db, &conversation_id).await {
            Ok(leaf) => Some(leaf),
            Err(e) => {
                warn!("failed to find current leaf for conversation {conversation_id}: {e}");
                None
            }
        }
    };


    // Validate that parent is a leaf node before any DB writes.
    if let Some(ref pid) = parent_id {
        if !is_leaf(&state, pid).await? {
            return Err(crate::error::AppError::ValidationError(
                format!("parent_id {} is not a leaf node", pid),
            ));
        }
    }

    // Validate the dense bvcv payload against the conversation's current
    // tree. The shared validator runs all four checks (unknown keys, missing
    // keys, child exists, path consistency up-walk target → root) before any
    // INSERT — a miss is a 400, never a default. With `PathCheck::None`
    // (root/creation case) it runs checks 1-3 only — there is no target to
    // walk from.
    validate_dense_bvcv(
        &state,
        &conversation_id,
        &payload.branch_viewed_child_variant,
        match &parent_id {
            Some(p) => PathCheck::TargetViewed(p),
            None => PathCheck::None,
        },
    )
    .await?;

    // Fetch history using the tree-derived path up to parent_id.
    // Walk UP from parent_id to root to get the path (avoids relying on
    // potentially stale bvcv in the DB).
    let path = if let Some(ref pid) = parent_id {
        let mut rev_path = vec![pid.clone()];
        let mut current_id = pid.clone();
        let mut visited = std::collections::HashSet::new();
        loop {
            if !visited.insert(current_id.clone()) {
                return Err(crate::error::AppError::InternalError(
                    anyhow::anyhow!("Cycle detected while building history path"),
                ));
            }
            let parent_opt = sqlx::query_scalar!(
                "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
                current_id
            )
            .fetch_optional(&state.db)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;

            match parent_opt {
                Some(Some(ppid)) => {
                    rev_path.push(ppid.clone());
                    current_id = ppid;
                }
                _ => break, // Reached root
            }
        }
        rev_path.into_iter().rev().collect()
    } else {
        Vec::new()
    };
    let history = fetch_history(&state, &path).await?;
    let messages = build_messages(&state, &history, Some(&payload.message)).await;

    // Call the LLM with the full conversation context.
    let reply = call_llm(
        &state.client,
        state.provider_type,
        &state.api_key,
        &state.api_url,
        &model_id,
        &messages,
    )
    .await?;

    // Transaction: [creation path: conversations INSERT (divergence E)] +
    // user INSERT + assistant INSERT + bvcv persist loop. A mid-sequence
    // failure rolls back via `Transaction: Drop` (no explicit rollback).
    let mut tx = state.db.begin().await?;

    if let Some(app_id) = new_conv_app_id {
        sqlx::query!(
            "INSERT INTO conversations (id, title, model_id, base_url, application_id) VALUES (?, ?, ?, ?, ?)",
            conversation_id,
            "New Chat",
            model_id,
            state.api_url.as_str(),
            app_id.as_ref().map(|s| s.as_str()),
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    // Chat always creates the first child (variant 1) under the parent.
    // The variant for the new user message is always 1.
    let user_variant: i64 = 1;

    // Store the user message in the DB.
    let user_msg_id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content, parent_message_id, variant) VALUES (?, ?, ?, ?, ?, ?)",
        user_msg_id,
        conversation_id,
        "user",
        payload.message,
        parent_id.clone(),
        user_variant,
    )
    .execute(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // Store the assistant reply in the DB.
    let assistant_msg_id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content, parent_message_id, variant) VALUES (?, ?, ?, ?, ?, ?)",
        assistant_msg_id,
        conversation_id,
        "assistant",
        reply.clone(),
        user_msg_id.clone(),
        1,
    )
    .execute(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    debug!("POST / reply_len={} conversation_id={}", reply.len(), conversation_id);

    // Build the COMPLETE post-op dense bvcv map in memory — this is the
    // response map: the payload plus the new entries. The target is a leaf
    // (checked above), so the new user message is its only child (variant 1),
    // and the new user's only child is the new assistant (variant 1).
    let mut branch_viewed_child_variant: HashMap<String, i64> =
        payload.branch_viewed_child_variant.clone();
    if let Some(ref pid) = parent_id {
        branch_viewed_child_variant.insert(pid.clone(), 1);
        branch_viewed_child_variant.insert(user_msg_id.clone(), 1);
    } else {
        // Root/creation case: the new root user's only child is the new
        // assistant (variant 1).
        branch_viewed_child_variant.insert(user_msg_id.clone(), 1);
    }

    // Persist the complete post-op map (== the response map), scoped to the
    // conversation.
    for (id, variant) in &branch_viewed_child_variant {
        sqlx::query!(
            "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ? AND conversation_id = ?",
            *variant, id, &conversation_id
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
    let selected_path_variants = tree::walk_selected_path(&state.db, &conversation_id).await?;

    Ok(Json(ChatResponse {
        reply,
        conversation_id,
        model_id,
        user_message_id: user_msg_id,
        assistant_message_id: assistant_msg_id,
        variant: 1,
        selected_path_variants,
        branch_viewed_child_variant,
    }))
}
