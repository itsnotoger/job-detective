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
//! Navigation state: branch_viewed_child_variant on conversation_messages
//! maps each branching point → which child variant is currently viewed.
//! Default is 1 (first child). Sparse: only non-default values are stored.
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
use crate::models::{ChatRequest, ChatResponse, Conversation};
use crate::tree;

/// Fetch message history for a conversation, following the given path.
/// Each ID in `path` is resolved to its (role, content) pair.
async fn fetch_history(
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

    let (conversation_id, model_id) = if let Some(id) = payload.conversation_id {
        let row = sqlx::query!(
            "SELECT id, application_id, title, model_id FROM conversations WHERE id = ?",
            id
        )
        .fetch_one(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        let conv = Conversation {
            id: row.id.clone().unwrap_or_default(),
            application_id: row.application_id,
            title: row.title,
            model_id: row.model_id,
        };
        (conv.id, conv.model_id.unwrap_or_default())
    } else {
        let cid = uuid::Uuid::new_v4().to_string();
        let mid = payload
            .model_id
            .clone()
            .ok_or_else(|| crate::error::AppError::ValidationError("model_id is required when creating a new conversation".to_string()))?;

        let app_id = payload.application_id;
        sqlx::query!(
            "INSERT INTO conversations (id, title, model_id, base_url, application_id) VALUES (?, ?, ?, ?, ?)",
            cid,
            "New Chat",
            mid,
            state.api_url.as_str(),
            app_id.as_ref().map(|s| s.as_str()),
        )
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        (cid, mid)
    };

    // Determine the parent for the new user message and reconstruct the path
    // from the tree (walking up from parent_id to root).
    let parent_id = if let Some(ref pid) = payload.parent_id {
        Some(pid.clone())
    } else if conversation_id.is_empty() {
        None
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

    // Validate branch_viewed_child_variant: the user's declared view must match
    // the actual variant of the target among its siblings.
    //
    // The map key is the node whose children are being viewed:
    //   - If the target has a parent, that parent is the branching point.
    //   - If the target has no parent (root-level node), the target itself is the branching point.
    //
    // The value is the variant the user claims to be viewing. If it doesn't match
    // the target's actual variant among its siblings, the user navigated away
    // from what they last declared.
    if let Some(ref target_id) = parent_id {
        // Determine the branching point (the node whose children are being viewed).
        let mut variant_key = target_id.clone();
        if let Some(row) = sqlx::query!(
            "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
            target_id
        )
        .fetch_optional(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?
        {
            if let Some(ref pid) = row.parent_message_id {
                variant_key = pid.clone();
            }
        }

        if let Some(&viewed_variant) = payload.branch_viewed_child_variant.get(&variant_key) {
            // Get the actual variant of the target among its siblings.
            let target_variant = sqlx::query_scalar!(
                "SELECT variant FROM conversation_messages WHERE id = ?",
                target_id
            )
            .fetch_one(&state.db)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;

            if viewed_variant != target_variant {
                return Err(crate::error::AppError::ValidationError(
                    format!(
                        "branch_viewed_child_variant[{}] = {} does not match target's variant {}",
                        variant_key, viewed_variant, target_variant
                    ),
                ));
            }
        }
    }

    // Fetch history using the tree-derived path up to parent_id.
    let path = if let Some(ref pid) = parent_id {
        let tree_path = tree::walk_selected_path(&state.db, &conversation_id).await?;
        // Truncate at parent_id to get the path to the parent.
        let end = tree_path.iter().position(|(id, _)| id == pid).unwrap_or(tree_path.len());
        tree_path[..end].iter().map(|(id, _)| id.clone()).collect()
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

    // Compute the variant for the new user message (max sibling variant + 1).
    let user_variant = if let Some(ref pid) = parent_id {
        let max_v: i64 = sqlx::query_scalar!(
            "SELECT COALESCE(MAX(variant), 0) FROM conversation_messages WHERE parent_message_id = ?",
            pid
        )
        .fetch_one(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        max_v + 1
    } else {
        1
    };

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
    .execute(&state.db)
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
    .execute(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // Update the parent's branch_viewed_child_variant to point to the newly inserted child.
    if let Some(ref pid) = parent_id {
        sqlx::query!(
            "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ?",
            user_variant,
            pid
        )
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    debug!("POST / reply_len={} conversation_id={}", reply.len(), conversation_id);

    // Build selected_path_variants by walking the tree from root.
    let selected_path_variants = tree::walk_selected_path(&state.db, &conversation_id).await?;

    // Build sparse branch_viewed_child_variant map (only non-default values).
    let branch_viewed_child_variant: HashMap<String, i64> = sqlx::query_as!(
        crate::models::ConversationMessage,
        "SELECT id, conversation_id, role, content, created_at, parent_message_id, variant, branch_viewed_child_variant FROM conversation_messages WHERE conversation_id = ? ORDER BY created_at ASC",
        conversation_id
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

    Ok(Json(ChatResponse {
        reply,
        conversation_id,
        model_id,
        user_message_id: user_msg_id,
        assistant_message_id: assistant_msg_id,
        selected_path_variants,
        branch_viewed_child_variant,
    }))
}
