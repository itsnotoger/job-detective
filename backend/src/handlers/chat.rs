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
use tracing::debug;
use crate::content::{ContentBlock, system_notice};
use crate::db::AppState;
use crate::error::AppResult;
use crate::llm::{build_messages, insert_insight_kind_notice, INSIGHT_KIND_NOTICE};
use crate::handlers::bvcv::{validate_dense_bvcv, PathCheck};
use crate::handlers::tool_loop::run_tool_loop;
use crate::models::{ChatRequest, ChatResponse, ChainNode, Conversation, MessageNode};
use crate::tools::{specs_for, ToolSpec};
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


// build_messages is now in llm/messages.rs — imported via crate::llm::build_messages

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
    //
    // `is_new_conv` (plan 0045 E): link-at-birth is gone — a new conversation
    // starts with NO application links; membership is established mid-conversation
    // by the application tools (auto-link, plan 0045 B). The flag only gates
    // the deferred `conversations` INSERT.
    // Plan 0046 D3: validate the optional `kind` at the request boundary
    // (whenever present) so an invalid literal is a 400 on every branch; the
    // value is consumed ONLY at creation (the deferred INSERT below).
    let conversation_kind = parse_conversation_kind(payload.kind.as_deref())?;

    // Plan 0089 D1 v3: the conversation's `kind` is consumed ONLY at creation
    // (the deferred INSERT below and the kind-notice row). The existing-
    // conversation path never reads it — a conversation's kind notice, if it
    // has one, is already a DB row rendered via build_messages — so the fetch
    // carries no `kind` column.
    let (conversation_id, model_id, is_new_conv) = if let Some(id) = payload.conversation_id {
        let row = sqlx::query!(
            "SELECT id, title, model_id FROM conversations WHERE id = ?",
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
            title: row.title,
            model_id: row.model_id,
        };
        let model_id = crate::db::get_conversation_model_id(&state.db, &conv.id).await?;
        (conv.id, model_id, false)
    } else {
        let cid = uuid::Uuid::new_v4().to_string();
        let mid = payload
            .model_id
            .clone()
            .ok_or_else(|| crate::error::AppError::ValidationError("model_id is required when creating a new conversation".to_string()))?;
        (cid, mid, true)
    };

    // Determine the parent for the new user message and reconstruct the path
    // from the tree (walking up from parent_id to root).
    let parent_id = if let Some(ref pid) = payload.parent_id {
        Some(pid.clone())
    } else {
        // No explicit parent_id — find current leaf by walking tree from root.
        // Distinguish a genuinely empty conversation (no root message at all →
        // a valid root-level insert, parent None — the new-conversation path)
        // from a non-empty conversation where leaf resolution failed (a
        // corrupted tree → an error, never a silent root-level fallback). The
        // structural empty-check is `find_root`: None means zero messages,
        // Some means the conversation has a root and therefore a leaf must
        // exist — a failed walk on a non-empty conversation is corruption.
        match tree::find_current_leaf(&state.db, &conversation_id).await {
            Ok(leaf) => Some(leaf),
            Err(e) => match tree::find_root(&state.db, &conversation_id).await? {
                // Genuinely empty conversation: a fresh root-level insert is
                // valid (the new-conversation path).
                None => None,
                // Non-empty conversation with a failed leaf walk: corruption —
                // name the root and the underlying error; no silent `None`.
                Some(root) => {
                    return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
                        "find_current_leaf failed for conversation {conversation_id} (has root {root}): {e}"
                    )));
                }
            },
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

    // Fetch history using the tree-derived path up to parent_id.
    // Walk UP from parent_id to root to get the path (avoids relying on
    // potentially stale bvcv in the DB). Hoisted BEFORE the generation gate
    // below so the gate reads the parent's role from this load instead of
    // issuing a redundant single-id fetch (a parent's path is ROOT→TARGET, so
    // the parent is the last loaded row).
    let path = if let Some(ref pid) = parent_id {
        tree::walk_up_to_root(&state.db, pid).await?
    } else {
        Vec::new()
    };
    let history = fetch_history(&state, &path).await?;

    // Generation gate (plan 0051, Inc 1): a valid generation point is a LEAF
    // whose role is `assistant`. A leaf that is a U node (the childless-U case
    // — e.g. after deleting a run's head, leaving the U with no child) is an
    // unanswered question; a leaf that is a C/R (tool_use/tool_result) node is
    // a truncated run. Neither is a place to generate from. Reject BEFORE any
    // insert and BEFORE the post-op dense-bvcv map is built (which would
    // otherwise key this non-assistant leaf and produce the childless-U U→U
    // bvcv bug). `is_leaf` (leaf-ness, checked above) is necessary but not
    // sufficient — this gate adds the `role == assistant` requirement. The role
    // is read from the `history` load above (no new query): with a parent, the
    // path is ROOT→TARGET, so `history.last()` is the parent's
    // (role, content_type, blocks) row.
    if let Some(ref pid) = parent_id {
        let role = history
            .last()
            .map(|(role, _, _)| role.as_str())
            .ok_or_else(|| {
                crate::error::AppError::InternalError(anyhow::anyhow!(
                    "generation gate: history is empty for parent {pid} (path was empty or malformed)"
                ))
            })?;
        if role != "assistant" {
            return Err(crate::error::AppError::ValidationError(format!(
                "parent {pid} (role: {role}) is not a valid generation point: chat requires a leaf assistant node as parent (a U is an unanswered question; a tool_use/tool_result node is a truncated run; a synthetic node is a run-boundary notice whose run was deleted, and the conversation cannot continue from here)"
            )));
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

    // 0043 staleness scan: a read-only scan of the active path for `@@jd-app`
    // markers. Produces a single `synthetic` notice block when a referenced
    // application's revision bumped since the model last observed it (or a
    // referenced id was deleted); `None` (a no-op) when the path has no
    // markers or nothing is stale. The notice is used TWICE: (1) spliced into
    // the model's INPUT (below) so the model that generates A_new SEES it and
    // can re-fetch the stale app in this same turn; and (2) INSERTed inside
    // the write transaction (only after the LLM call succeeds, so a failed
    // generation writes zero rows — divergence E) to persist it for future
    // turns. The in-memory splice alerts THIS generation; the DB row alerts
    // subsequent ones.
    let notice_blocks: Option<Vec<ContentBlock>> =
        crate::staleness::compute_notice(&state, &history).await?;

    // Plan 0089 D1 v3: the insight kind notice is a DB-stored synthetic row,
    // inserted ONCE at conversation creation (divergence E — the write
    // transaction, strictly after the LLM call succeeds). It is creation-only
    // and mutually exclusive with the staleness notice (which needs a parent
    // leaf — a new conversation has none, so `notice_blocks` is None on the
    // creation path). For the creation REQUEST the row doesn't exist yet, so
    // insert_insight_kind_notice splices it into `shaped` below (the transient
    // creation case); every SUBSEQUENT request (chat or branch) renders it
    // from the DB row via build_messages.
    let kind_notice_blocks: Option<Vec<ContentBlock>> =
        if is_new_conv && conversation_kind == "insight" {
            Some(vec![ContentBlock::Text {
                text: system_notice(INSIGHT_KIND_NOTICE),
            }])
        } else {
            None
        };

    // Resolve the enabled tool set. None or empty → no tools (behavior is
    // byte-identical to the no-tool path). An unknown name is a validation
    // error (specs_for names it) — never a silent drop.
    let resolved_specs: Vec<ToolSpec> = match &payload.tools {
        Some(names) if !names.is_empty() => specs_for(names)?,
        _ => Vec::new(),
    };

    // Empty offered set -> prior-turn tool nodes are excluded from LLM input
    // (request shaping only — the DB tree is untouched).
    let mut shaped: Vec<(String, String, Vec<ContentBlock>)> = if resolved_specs.is_empty() {
        history
            .iter()
            .filter(|(role, _, _)| !matches!(role.as_str(), "tool_use" | "tool_result"))
            .cloned()
            .collect()
    } else {
        history.clone()
    };
    // 0043 staleness notice (0081 follow-up): the model's INPUT carries the new
    // user turn and — when a notice was computed — the notice IN DB ORDER (user
    // turn first, then the notice), so the wire ends [.., A_leaf, U_new, N]:
    // the notice is the LAST entry, immediately after the user turn, and never
    // reads as the model's own prior output (0078 F3 echo). The `synthetic`
    // role is a DISTINCT canonical wire role: provider specialization decides
    // the rendering (Anthropic → `system`, OpenAI → `user`). build_messages
    // renders `shaped` verbatim (NO repositioning), so the user turn is appended
    // to `shaped` here (not via the trailing-user param) and the notice follows
    // it. A notice only exists when a parent leaf is present, so the notice arm
    // is a no-op on the creation path (no markers).
    shaped.push((
        "user".to_string(),
        "text".to_string(),
        vec![ContentBlock::Text {
            text: payload.message.clone(),
        }],
    ));
    if let (Some(nb), Some(_pid)) = (&notice_blocks, &parent_id) {
        shaped.push(("synthetic".to_string(), "text".to_string(), nb.clone()));
    }

    // Build the full transcript the LLM sees. `shaped` already carries the new
    // user turn (and, when present, the trailing staleness notice), so the
    // trailing-user param is None and in_messages ends with exactly the node
    // persisted as the run tail — [.., U_new, N] when noticed, [.., U_new]
    // otherwise.
    // Plan 0089 D1 v3: the insight kind notice (insight only) is spliced right
    // after the FIRST user message — the transient creation case: the DB row
    // doesn't exist yet at request time, so the creation request splices it;
    // every subsequent request renders it from the DB row. Creation-only: an
    // existing conversation already has its notice (or none, if chat-kind), so
    // the splice is gated on `is_new_conv`. `shaped` carries the new user turn
    // (pushed above), so the anchor exists.
    if is_new_conv {
        insert_insight_kind_notice(&mut shaped, &conversation_kind)?;
    }
    let in_messages = build_messages(&state, &shaped, None).await?;

    // The persisted chain, accumulated in memory BEFORE any DB write so an LLM
    // or tool failure mid-loop writes zero rows (divergence E invariant): the
    // user text node first, then the run tail (tool nodes + final text)
    // returned by run_tool_loop.
    let user_msg_id = uuid::Uuid::new_v4().to_string();
    // The documented default (plan 0052): an absent toggle means "on".
    let generate_reasoning = payload.generate_reasoning.unwrap_or(true);
    let (final_text, run_tail) =
        run_tool_loop(&state, &model_id, in_messages, resolved_specs, generate_reasoning, &conversation_id).await?;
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

    if is_new_conv {
        sqlx::query!(
            "INSERT INTO conversations (id, title, model_id, kind) VALUES (?, ?, ?, ?)",
            conversation_id,
            "New Chat",
            model_id,
            conversation_kind
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    // Persist the chain as a linear tail with the staleness notice slotted
    // BETWEEN the U node and the head (0081 follow-up): A_leaf → U_new → N →
    // head. The U node hangs off the assistant leaf (parent_id, or is the root
    // when parent_id is None); the notice, when present, hangs off the U node;
    // the head hangs off the notice (or the U node when there is no notice);
    // each subsequent run-internal node hangs off the previous. Per the two-axis
    // model (plan 0050) + the 0081 follow-up:
    //   U node:         variant 0, run_id NULL,  bvcv 1 (the viewed child is
    //                   the notice — or the head when there is no notice)
    //   notice (N):     variant 1, run_id NULL,  bvcv 0  (chat flow: a separate
    //                   run-boundary node, NOT a run member)
    //   head:           variant 1, run_id 'r_'||head, bvcv 0
    //   internal (i>=2):variant 0, run_id 'r_'||head, bvcv 0
    // The bvcv column has a DEFAULT of 1, so it MUST be written explicitly on
    // every node — a non-U row left to the default would silently carry 1 and
    // violate the "non-U rows store 0" invariant.
    // A notice only hangs off a parent leaf, so it is inserted only when
    // `parent_id` is present AND a notice was computed.
    let head_run_id = format!("r_{}", new_chain[1].id);
    let u_id = new_chain[0].id.clone();

    // U node (new_chain[0]): hangs off the assistant leaf (parent_id), or is
    // the root when parent_id is None (the new-conversation path).
    {
        let node = &new_chain[0];
        let content = crate::content::encode_content(&node.blocks)?;
        sqlx::query!(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, branch_viewed_child_variant) VALUES (?, ?, ?, ?, ?, ?, 0, NULL, 1)",
            node.id,
            conversation_id,
            node.role,
            content,
            node.content_type,
            parent_id,
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    // The synthetic notice to persist (0043 chat-flow shape): the staleness
    // notice (existing conversation — a parent leaf present and an app stale)
    // OR the insight kind notice (creation — kind 'insight'). Mutually
    // exclusive per request: a new conversation has no parent leaf (so
    // `notice_blocks` is None), and the kind notice is creation-only (so
    // `kind_notice_blocks` is None on the existing path). Both use the
    // identical insert shape: parent u_id, variant 1, run_id NULL, bvcv 0
    // (a run-boundary node, NOT a run member); the head hangs off it (variant
    // 1); the bvcv map keys u_id → 1 either way, so the viewed child is the
    // notice (or the head when there is no notice).
    let persisted_notice: Option<&Vec<ContentBlock>> =
        notice_blocks.as_ref().or(kind_notice_blocks.as_ref());
    let notice_id: Option<String> = if let Some(nb) = persisted_notice {
        let nid = uuid::Uuid::new_v4().to_string();
        let content = crate::content::encode_content(nb)?;
        sqlx::query!(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, branch_viewed_child_variant) VALUES (?, ?, ?, ?, ?, ?, 1, NULL, 0)",
            nid,
            conversation_id,
            "synthetic",
            content,
            "text",
            u_id,
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        Some(nid)
    } else {
        None
    };

    // head (new_chain[1]) hangs off the notice when present, else the U node;
    // run-internal nodes (new_chain[2..]) hang off the previous node.
    let mut prev_id: Option<String> = notice_id.clone().or(Some(u_id.clone()));
    for (i, node) in new_chain.iter().enumerate().skip(1) {
        let parent = prev_id.clone();
        let content = crate::content::encode_content(&node.blocks)?;
        let (variant, run_id, bvcv): (i64, Option<String>, i64) = match i {
            1 => (1, Some(head_run_id.clone()), 0),
            _ => (0, Some(head_run_id.clone()), 0),
        };
        sqlx::query!(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, branch_viewed_child_variant) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            node.id,
            conversation_id,
            node.role,
            content,
            node.content_type,
            parent,
            variant,
            run_id,
            bvcv,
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
    // map). The dense key set is EXACTLY the U nodes with ≥1 child (plan
    // 0050): the only new key is the new U node (it now has one child — the
    // staleness notice when present, else the new head; both at variant 1, so
    // the value is 1 either way). The old parent is a leaf assistant — the
    // generation gate above rejects any non-assistant leaf (a childless U, a
    // truncated run's C/R leaf, or a synthetic notice leaf) before reaching
    // here — so it is a non-U row, stores 0, and is never keyed; the notice
    // and the run-internal nodes are non-U too.
    let mut branch_viewed_child_variant: HashMap<String, i64> =
        payload.branch_viewed_child_variant.clone();
    branch_viewed_child_variant.insert(new_chain[0].id.clone(), 1);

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
    // — new_chain is fully consumed here). The 0043 staleness notice (0081
    // follow-up), when present, slots BETWEEN the U node and the head: tree
    // order is U → N → head → … (the notice hangs off the U node). The frontend
    // rebuilds its tree from parent_id links, so array order is advisory, but
    // it is kept in tree order to match the persisted shape.
    let mut new_messages: Vec<MessageNode> = Vec::new();
    {
        let node = &new_chain[0];
        new_messages.push(MessageNode {
            id: node.id.clone(),
            role: node.role.clone(),
            content_type: node.content_type.clone(),
            content: node.blocks.clone(),
        });
    }
    if let (Some(nid), Some(nb)) = (notice_id.clone(), persisted_notice.cloned()) {
        new_messages.push(MessageNode {
            id: nid,
            role: "synthetic".to_string(),
            content_type: "text".to_string(),
            content: nb,
        });
    }
    new_messages.extend(
        new_chain
            .into_iter()
            .skip(1)
            .map(|node| MessageNode {
                id: node.id,
                role: node.role,
                content_type: node.content_type,
                content: node.blocks,
            }),
    );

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

/// Parse + validate the optional conversation `kind` (plan 0046 D3): an absent
/// value defaults to `'chat'`; a present value must be exactly `'chat'` or
/// `'insight'` (an invalid literal is a clear `ValidationError` naming both
/// allowed values — no silent fallback). Validated at the request boundary
/// (whenever present) so an invalid value is a 400 on every branch, not only
/// on creation; the value is then consumed ONLY at creation (the INSERT).
fn parse_conversation_kind(kind: Option<&str>) -> Result<String, crate::error::AppError> {
    match kind {
        None | Some("chat") => Ok("chat".to_string()),
        Some("insight") => Ok("insight".to_string()),
        Some(other) => Err(crate::error::AppError::ValidationError(format!(
            "kind must be 'chat' or 'insight' (got '{other}')"
        ))),
    }
}
