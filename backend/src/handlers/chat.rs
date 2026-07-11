//! POST / — The primary tree↔path sync point.
//!
//! This file handles the conversion between the frontend's displayed_path
//! (linear view) and the database's selected_path (authoritative cursor).
//!
//! Conversion directions:
//! - Path → Tree: handle_chat reads selected_path's last element as parent_message_id
//!   (line 128-145), then inserts new messages with tree fields.
//! - Tree → Path: fetch_history walks selected_path (path-to-tree lookup) to
//!   build message history for the LLM.
//! - Path → Path: handle_chat uses displayed_path directly (line 183-204) when
//!   the frontend provides it, appending new message IDs.
//!
//! Divergence detection: if the last element of displayed_path has children
//! in the tree (child_count > 0), the user navigated away while inactive.
//! This is checked at line 186-198.

use axum::{extract::State, Json};
use std::collections::HashMap;
use std::sync::Arc;
use tracing::warn;
use crate::db::AppState;
use crate::error::AppResult;
use crate::llm::{build_messages, call_llm};
use crate::models::{ChatRequest, ChatResponse, Conversation};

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

/// Walk up from a message ID to root, collecting IDs in root→leaf order.
async fn path_from_message(state: &Arc<AppState>, message_id: &str) -> Vec<String> {
    let mut path = Vec::new();
    let mut current = Some(message_id.to_string());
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
        .ok();
        current = row.and_then(|r| r.parent_message_id);
    }
    path.reverse();
    path
}

/// Check if a message has any children. Returns true if it IS a leaf.
async fn is_leaf(state: &AppState, message_id: &str) -> bool {
    let count: i64 = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM conversation_messages WHERE parent_message_id = ?",
        message_id
    )
    .fetch_one(&state.db)
    .await
    .unwrap_or(0);
    count == 0
}

pub async fn handle_chat(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<ChatRequest>,
) -> AppResult<Json<ChatResponse>> {
    warn!(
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

        // For new conversations, start with an empty selected_path (the path will
        // be built from tree model once messages are inserted).
        let app_id = payload.application_id;
        sqlx::query!(
            "INSERT INTO conversations (id, title, model_id, base_url, parent_id, selected_path, application_id) VALUES (?, ?, ?, ?, ?, ?, ?)",
            cid,
            "New Chat",
            mid,
            state.api_url.as_str(),
            None::<String>,
            "[]",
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
        // No explicit parent_id — fall back to last element of stored selected_path.
        let path_row = sqlx::query!(
            "SELECT selected_path FROM conversations WHERE id = ?",
            conversation_id
        )
        .fetch_one(&state.db)
        .await
        .ok();
        path_row
            .and_then(|r| serde_json::from_str(&r.selected_path).ok())
            .and_then(|p: Vec<String>| p.last().cloned())
    };

    // Validate that parent is a leaf node before any DB writes.
    if let Some(ref pid) = parent_id {
        if !is_leaf(&state, pid).await {
            return Err(crate::error::AppError::ValidationError(
                format!("parent_id {} is not a leaf node", pid),
            ));
        }
    }

    // Validate branch_viewed_child_variant for the parent if present in the request.
    if let Some(ref pid) = parent_id {
        if let Some(&viewed_variant) = payload.branch_viewed_child_variant.get(pid.as_str()) {
            let sibling_count = count_siblings(&state, pid).await?;
            if viewed_variant < 1 || viewed_variant > sibling_count {
                return Err(crate::error::AppError::ValidationError(
                    format!(
                        "branch_viewed_child_variant[{}] = {} is out of range [1, {}]",
                        pid, viewed_variant, sibling_count
                    ),
                ));
            }
        }
    }

    // Fetch history using the reconstructed path from parent_id.
    let path = if let Some(ref pid) = parent_id {
        path_from_message(&state, pid).await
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

    // Update selected_path: reconstruct from tree via parent_id, extend with new messages.
    let new_path = if let Some(ref pid) = parent_id {
        let mut p = path_from_message(&state, pid).await;
        p.push(user_msg_id.clone());
        p.push(assistant_msg_id.clone());
        p
    } else if conversation_id.is_empty() {
        vec![user_msg_id.clone(), assistant_msg_id.clone()]
    } else {
        vec![user_msg_id.clone(), assistant_msg_id.clone()]
    };

    let path_json = serde_json::to_string(&new_path).unwrap_or_default();
    if !conversation_id.is_empty() {
        sqlx::query!(
            "UPDATE conversations SET selected_path = ? WHERE id = ?",
            path_json,
            conversation_id
        )
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    warn!("POST / reply_len={} conversation_id={}", reply.len(), conversation_id);

    // Build selected_path_variants by looking up each ID's variant.
    let messages_by_id: HashMap<String, i64> = sqlx::query_as!(
        crate::models::ConversationMessage,
        "SELECT id, conversation_id, role, content, created_at, parent_message_id, variant, branch_viewed_child_variant FROM conversation_messages WHERE conversation_id = ? ORDER BY created_at ASC",
        conversation_id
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
