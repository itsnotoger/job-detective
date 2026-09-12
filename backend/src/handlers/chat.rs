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
use crate::llm::{build_messages, call_llm, Message, MessageRole};
use crate::handlers::bvcv::{validate_dense_bvcv, PathCheck};
use crate::models::{ChatRequest, ChatResponse, ChainNode, Conversation, MessageNode};
use crate::tools::{execute_tool, specs_for, ToolSpec};
use crate::tree;

/// Fetch message history for a conversation, following the given path.
/// Each ID in `path` is resolved to its (role, content_type, blocks) triple,
/// where `blocks` is the strict-decoded canonical content-block array
/// (plan 0041 keystone). Unknown roles are rejected by the caller
/// (build_messages); unparseable content is a clear error from
/// `decode_content`.
pub(crate) async fn fetch_history(
    state: &Arc<AppState>,
    path: &[String],
) -> Result<Vec<(String, String, Vec<crate::content::ContentBlock>)>, crate::error::AppError> {
    if path.is_empty() {
        return Ok(Vec::new());
    }

    // Walk the path to get messages in order.
    let mut history = Vec::new();
    for msg_id in path {
        let row = sqlx::query!(
            "SELECT role, content, content_type FROM conversation_messages WHERE id = ?",
            msg_id
        )
        .fetch_one(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        let blocks = crate::content::decode_content(&row.content)?;
        history.push((row.role, row.content_type, blocks));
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

/// The native tool-calling loop, extracted from the chat handler (plan 0050:
/// the run as unit of operation). Each round: call the LLM; if the turn
/// carries tool_use blocks, accumulate the assistant(tool_use) ChainNode,
/// execute each call (enforcement guard: the name must be in the offered set),
/// accumulate the user(tool_result) ChainNode, and feed the results back; a
/// turn with no tool_use is the final text and ends the loop.
///
/// Returns `(final_text, run_tail)` where `run_tail` is the FULL run: the
/// tool_use/tool_result ChainNodes accumulated by the loop PLUS the final
/// assistant(text) node. The caller persists `[new user(text) node] + run_tail`
/// as one linear tail.
pub async fn run_tool_loop(
    state: &Arc<AppState>,
    model_id: &str,
    in_messages: Vec<Message>,
    resolved_specs: Vec<ToolSpec>,
) -> AppResult<(String, Vec<ChainNode>)> {
    let mut in_messages = in_messages;
    let mut run_tail: Vec<ChainNode> = Vec::new();
    let mut final_text: Option<String> = None;

    const MAX_ROUNDS: usize = 10;
    for _round in 0..MAX_ROUNDS {
        let turn = call_llm(
            &state.client,
            state.provider_type,
            &state.api_key,
            &state.api_url,
            &model_id,
            &in_messages,
            &resolved_specs,
        )
        .await?;

        // Collect the turn's tool_use blocks (id, name, input) in order.
        let uses: Vec<(String, String, serde_json::Value)> = turn.blocks
            .iter()
            .filter_map(|b| match b {
                crate::content::ContentBlock::ToolUse { id, name, input } => {
                    Some((id.clone(), name.clone(), input.clone()))
                }
                _ => None,
            })
            .collect();

        if uses.is_empty() {
            // No tool calls: this turn is the final text.
            final_text = Some(turn.text());
            break;
        }

        // Accumulate the assistant(tool_use) node and replay its blocks.
        let asst_id = uuid::Uuid::new_v4().to_string();
        run_tail.push(ChainNode {
            id: asst_id,
            role: "assistant".to_string(),
            content_type: "tool_use".to_string(),
            blocks: turn.blocks.clone(),
        });
        in_messages.push(Message {
            role: MessageRole::Assistant,
            content: turn.blocks.clone(),
        });

        // Execute each tool_use (copying the id from the block — never
        // hardcoded) and build the user-side tool_result blocks.
        let mut result_blocks: Vec<crate::content::ContentBlock> = Vec::new();
        for (id, name, input) in &uses {
            // Enforcement guard (plan 0050): never execute a tool_use whose
            // name is not in the offered set — clear error naming the tool
            // and the offered set, no silent fallback. The mock provider
            // cannot trigger this (it only offers its tool from the enabled
            // set); it is a real-provider correctness guard.
            if !resolved_specs.iter().any(|s| s.name == *name) {
                return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
                    "tool '{name}' was requested but is not in the offered set: [{}]",
                    resolved_specs
                        .iter()
                        .map(|s| s.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
            let out = execute_tool(name, input)?;
            result_blocks.push(crate::content::ContentBlock::ToolResult {
                tool_use_id: id.clone(),
                content: out,
            });
        }
        let res_id = uuid::Uuid::new_v4().to_string();
        run_tail.push(ChainNode {
            id: res_id,
            role: "user".to_string(),
            content_type: "tool_result".to_string(),
            blocks: result_blocks.clone(),
        });
        in_messages.push(Message {
            role: MessageRole::User,
            content: result_blocks,
        });
    }

    // A loop that never produced a final text (hit MAX_ROUNDS) is an error —
    // no silent fallback.
    let final_text = match final_text {
        Some(t) => t,
        None => {
            return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
                "tool loop exceeded {MAX_ROUNDS} rounds without a final text reply"
            )))
        }
    };

    // The final assistant(text) node — the branchable leaf of the run.
    let final_id = uuid::Uuid::new_v4().to_string();
    run_tail.push(ChainNode {
        id: final_id,
        role: "assistant".to_string(),
        content_type: "text".to_string(),
        blocks: vec![crate::content::ContentBlock::Text {
            text: final_text.clone(),
        }],
    });

    Ok((final_text, run_tail))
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
        .fetch_optional(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?
        .ok_or_else(|| crate::error::AppError::ValidationError(format!(
            "conversation not found: {id}"
        )))?;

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
        tree::walk_up_to_root(&state.db, pid).await?
    } else {
        Vec::new()
    };
    let history = fetch_history(&state, &path).await?;

    // Resolve the enabled tool set. None or empty → no tools (behavior is
    // byte-identical to the no-tool path). An unknown name is a validation
    // error (specs_for names it) — never a silent drop.
    let resolved_specs: Vec<ToolSpec> = match &payload.tools {
        Some(names) if !names.is_empty() => specs_for(names)?,
        _ => Vec::new(),
    };

    // Build the full transcript the LLM sees. build_messages already appends
    // the new user text as the trailing User message, so in_messages ends with
    // exactly the user node persisted as new_chain[0].
    let in_messages = build_messages(&state, &history, Some(&payload.message)).await?;

    // The persisted chain, accumulated in memory BEFORE any DB write so an LLM
    // or tool failure mid-loop writes zero rows (divergence E invariant): the
    // user text node first, then the run tail (tool nodes + final text)
    // returned by run_tool_loop.
    let user_msg_id = uuid::Uuid::new_v4().to_string();
    let (final_text, run_tail) =
        run_tool_loop(&state, &model_id, in_messages, resolved_specs).await?;
    let mut new_chain: Vec<ChainNode> = vec![ChainNode {
        id: user_msg_id,
        role: "user".to_string(),
        content_type: "text".to_string(),
        blocks: vec![crate::content::ContentBlock::Text {
            text: payload.message.clone(),
        }],
    }];
    new_chain.extend(run_tail);

    // Transaction: [creation path: conversations INSERT (divergence E)] + the
    // whole chain INSERTs + the bvcv persist loop. A mid-sequence failure
    // rolls back via `Transaction: Drop` (no explicit rollback).
    let mut tx = state.db.begin().await?;

    if let Some(app_id) = new_conv_app_id {
        sqlx::query!(
            "INSERT INTO conversations (id, title, model_id, application_id) VALUES (?, ?, ?, ?)",
            conversation_id,
            "New Chat",
            model_id,
            app_id.as_ref().map(|s| s.as_str()),
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    // Persist the whole chain as one linear tail: node 0 hangs off the parent
    // (or is the root when parent_id is None); each subsequent node hangs off
    // the previous. Every node is the sole child of its parent in this op, so
    // variant is always 1.
    let mut prev_id: Option<String> = None;
    for node in &new_chain {
        let parent = prev_id.clone().or_else(|| parent_id.clone());
        let content = crate::content::encode_content(&node.blocks)?;
        sqlx::query!(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant) VALUES (?, ?, ?, ?, ?, ?, ?)",
            node.id,
            conversation_id,
            node.role,
            content,
            node.content_type,
            parent,
            1,
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        prev_id = Some(node.id.clone());
    }

    debug!(
        "POST / chain_len={} conversation_id={}",
        new_chain.len(),
        conversation_id
    );

    // Build the COMPLETE post-op dense bvcv map in memory (== the response
    // map). The target is a leaf (checked above), so the chain is a linear
    // tail off it: parent → node0 (when a parent exists), then each node
    // except the last → its successor (variant 1). The last node is the leaf.
    // This generalizes the no-tool case: chain = [user, assistant] gives
    // parent→1, user→1 (assistant is the leaf) — identical to the old 2-entry
    // update; a root no-tool turn gives user→1 only.
    let mut branch_viewed_child_variant: HashMap<String, i64> =
        payload.branch_viewed_child_variant.clone();
    if let Some(ref pid) = parent_id {
        branch_viewed_child_variant.insert(pid.clone(), 1);
    }
    for node in new_chain.iter().take(new_chain.len().saturating_sub(1)) {
        branch_viewed_child_variant.insert(node.id.clone(), 1);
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

    // new_chain always has ≥2 nodes (user text + final assistant text): the
    // first is the user node, the last is the final assistant node. Capture
    // their ids before moving the chain into the response.
    let user_message_id = new_chain[0].id.clone();
    let assistant_message_id = new_chain[new_chain.len() - 1].id.clone();

    // The full chain, decoded, for the client (moves the accumulated nodes out
    // — new_chain is fully consumed here).
    let new_messages: Vec<MessageNode> = new_chain
        .into_iter()
        .map(|node| MessageNode {
            id: node.id,
            role: node.role,
            content_type: node.content_type,
            content: node.blocks,
        })
        .collect();

    Ok(Json(ChatResponse {
        reply: final_text,
        conversation_id,
        model_id,
        user_message_id,
        assistant_message_id,
        variant: 1,
        selected_path_variants,
        branch_viewed_child_variant,
        new_messages,
    }))
}
