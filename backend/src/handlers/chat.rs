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
//! Default is 1 (first child). All values are returned (dense), not just
//! non-defaults — the frontend (and testkit) need the full map to reconstruct
//! the active path from bvcv alone.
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
use crate::tree::find_root;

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

    // Validate the full navigation path from parent(target) → root.
    //
    // Walk up from the target to root in the DB to get each ancestor.
    // At each ancestor, check that the frontend's declared
    // `branch_viewed_child_variant` (from the request) matches the target's
    // actual variant at that level. A mismatch means the user's navigation
    // state is stale — they last viewed a different sibling but are now
    // appending to another.
    //
    // For ancestors not in the request, default to 1 (first child).
    if let Some(ref target_id) = parent_id {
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
    }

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
    // Only user messages have a bvcv column — assistant messages do not.
    if let Some(ref pid) = parent_id {
        let parent_role: String = sqlx::query_scalar!(
            "SELECT role FROM conversation_messages WHERE id = ?",
            pid
        )
        .fetch_one(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        if parent_role == "user" {
            sqlx::query!(
                "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ?",
                user_variant,
                pid
            )
            .execute(&state.db)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;
        }
    }

    debug!("POST / reply_len={} conversation_id={}", reply.len(), conversation_id);

    // Build full branch_viewed_child_variant map (all values, including default=1).
    // Use the frontend's navigation state to determine which path the user is on,
    // then derive bvcv from that path. This ensures bvcv reflects the user's
    // actual navigation even if the DB has stale values.
    let messages: Vec<crate::models::ConversationMessage> = sqlx::query_as!(
        crate::models::ConversationMessage,
        "SELECT id, conversation_id, role, content, created_at, parent_message_id, variant, branch_viewed_child_variant FROM conversation_messages WHERE conversation_id = ? ORDER BY created_at ASC",
        conversation_id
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
    // This determines the user's actual navigation path.
    let root_id = find_root(&state.db, &conversation_id).await?.ok_or_else(|| {
        crate::error::AppError::InternalError(anyhow::anyhow!("No root message found"))
    })?;

    let mut current_id = root_id.clone();
    let mut path_ids: Vec<String> = vec![root_id.clone()];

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
                conversation_id,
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

    // Derive bvcv from the path the frontend is on
    let mut branch_viewed_child_variant: HashMap<String, i64> = HashMap::new();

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
                    current_id, viewed, conversation_id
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
        path_ids.push(current_id.clone());
    }

    // After the chat, the target's bvcv must point to the new user message
    // (variant 1). The walk follows the input bvcv to find the active path,
    // but doesn't know about the new user message that was just created.
    if let Some(ref pid) = parent_id {
        branch_viewed_child_variant.insert(pid.clone(), 1);
    }

    // Persist derived bvcv to the database so subsequent walks see correct values.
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
    // freshly derived bvcv.
    let selected_path_variants = tree::walk_selected_path(&state.db, &conversation_id, None).await?;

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
