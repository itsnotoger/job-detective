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

use crate::content::{system_notice, ContentBlock};
use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::generation::{streaming_response, GenRelay, GenerationGuard};
use crate::handlers::bvcv::{validate_dense_bvcv, PathCheck};
use crate::handlers::tool_loop::{fetch_relay_row, run_tool_loop, FirstNodePlacement, RunInput, RunOutcome};
use crate::llm::{build_messages, insert_insight_kind_notice, INSIGHT_KIND_NOTICE};
use crate::models::{ApiConversationMessage, ChatRequest, ChatResponse, Conversation};
use crate::tools::{all_specs, specs_for, ToolSpec};
use crate::tree;
use axum::{extract::State, Json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tracing::debug;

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
        let row = sqlx::query!("SELECT role, content, content_type FROM conversation_messages WHERE id = ?", msg_id)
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
    let count: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE parent_message_id = ?", message_id)
            .fetch_one(&state.db)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;
    Ok(count == 0)
}

/// Describe the actual D4 leaf state of a non-assistant leaf, for the chat
/// generation gate's rejection message (plan 0099 D7/D9). Names the SPECIFIC
/// state — a childless U, a C at a continuation pause, a C with pending
/// non-continuation tool_use(s), an R between rounds, or a run-boundary notice
/// — so the message carries raw detail. The abolished "truncated run" category
/// is gone (D9: every non-terminal leaf is a legal, resumable state, NOT
/// corruption); instead the message names the state and the op that advances it
/// (`continue`). The pending set for a C leaf is the C's own tool_uses (no R
/// yet); each tool's continuation-ness is resolved against the tool registry
/// (`all_specs`), the authoritative source of the `continues` flag — NOT the
/// request's offered tool set, since a C was minted by an EARLIER request with
/// its own set (D6: continuation-ness is a property of the tool).
fn describe_generation_gate_leaf(role: &str, blocks: &[ContentBlock]) -> String {
    match role {
        "user" => "a childless U (the run has not started — start it with `continue`, or delete the run and ask a new question)".to_string(),
        "tool_use" => {
            // A C leaf: the pending set is the C's own tool_uses.
            let specs = all_specs();
            let cont_names: HashSet<&str> =
                specs.iter().filter(|s| s.continues).map(|s| s.name.as_str()).collect();
            let uses: Vec<(String, String)> = blocks
                .iter()
                .filter_map(|b| match b {
                    ContentBlock::ToolUse { id, name, .. } => Some((id.clone(), name.clone())),
                    _ => None,
                })
                .collect();
            let cont_ids: Vec<&str> =
                uses.iter().filter(|(_, n)| cont_names.contains(n.as_str())).map(|(id, _)| id.as_str()).collect();
            let noncont_count = uses.len() - cont_ids.len();
            match (cont_ids.is_empty(), noncont_count) {
                (true, 0) => "a C node with no tool_use (corruption)".to_string(),
                (false, 0) => format!(
                    "a C node at a continuation pause (pending continuation tool_use id(s): {}) — answer it with `continue`",
                    cont_ids.join(", ")
                ),
                (true, _) => format!(
                    "a C node with pending non-continuation tool_use(s) — a run interrupted mid-round (pending tool_use id(s): {}) — execute them with `continue`",
                    uses.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>().join(", ")
                ),
                (false, _) => format!(
                    "a C node with a mixed turn (pending continuation tool_use id(s): {} and non-continuation tool_use id(s): {}) — answer the continuation(s) and execute the rest with `continue`",
                    cont_ids.join(", "),
                    uses.iter().filter(|(_, n)| !cont_names.contains(n.as_str())).map(|(id, _)| id.as_str()).collect::<Vec<_>>().join(", ")
                ),
            }
        }
        "tool_result" => "an R node (a run interrupted between rounds) — advance it to the next LLM round with `continue`".to_string(),
        "synthetic" => "a synthetic run-boundary notice whose run was deleted (the conversation cannot continue from here)".to_string(),
        other => format!("a node with unexpected role '{other}' (a leaf must be U, C, R, or A)"),
    }
}

pub async fn handle_chat(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<ChatRequest>,
) -> AppResult<axum::response::Response> {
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
        let row = sqlx::query!("SELECT id, title, model_id FROM conversations WHERE id = ?", id)
            .fetch_optional(&state.db)
            .await
            .map_err(crate::error::AppError::DatabaseError)?
            .ok_or_else(|| crate::error::AppError::ValidationError(format!("conversation not found: {id}")))?;

        let conv = Conversation { id: row.id, title: row.title, model_id: row.model_id };
        let model_id = crate::db::get_conversation_model_id(&state.db, &conv.id).await?;
        (conv.id, model_id, false)
    } else {
        let cid = uuid::Uuid::new_v4().to_string();
        let mid = payload.model_id.clone().ok_or_else(|| {
            crate::error::AppError::ValidationError("model_id is required when creating a new conversation".to_string())
        })?;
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
            return Err(crate::error::AppError::ValidationError(format!("parent_id {} is not a leaf node", pid)));
        }
    }

    // Fetch history using the tree-derived path up to parent_id.
    // Walk UP from parent_id to root to get the path (avoids relying on
    // potentially stale bvcv in the DB). Hoisted BEFORE the generation gate
    // below so the gate reads the parent's role from this load instead of
    // issuing a redundant single-id fetch (a parent's path is ROOT→TARGET, so
    // the parent is the last loaded row).
    let path = if let Some(ref pid) = parent_id { tree::walk_up_to_root(&state.db, pid).await? } else { Vec::new() };
    let history = fetch_history(&state, &path).await?;

    // Generation gate (plan 0051, Inc 1): a valid generation point is a LEAF
    // whose role is `assistant`. A leaf that is a U node (the childless-U case
    // — e.g. after deleting a run's head, leaving the U with no child) is an
    // unanswered question; a leaf that is a C/R (tool_use/tool_result) node is
    // an in-progress run awaiting the next unit. Neither is a place to generate
    // from. (Note: a run cut short by the token limit is NOT a C/R leaf — D13
    // truncation leaves a childless `A` node with `stop_reason=max_tokens`, which
    // IS a valid assistant parent for `continue`.) Reject BEFORE any
    // insert and BEFORE the post-op dense-bvcv map is built (which would
    // otherwise key this non-assistant leaf and produce the childless-U U→U
    // bvcv bug). `is_leaf` (leaf-ness, checked above) is necessary but not
    // sufficient — this gate adds the `role == assistant` requirement. The role
    // is read from the `history` load above (no new query): with a parent, the
    // path is ROOT→TARGET, so `history.last()` is the parent's
    // (role, content_type, blocks) row.
    if let Some(ref pid) = parent_id {
        let (role, _, blocks) = history.last().ok_or_else(|| {
            crate::error::AppError::InternalError(anyhow::anyhow!(
                "generation gate: history is empty for parent {pid} (path was empty or malformed)"
            ))
        })?;
        if role != "assistant" {
            // Name the ACTUAL D4 leaf state (D7/D9): the "truncated run" category
            // is abolished — every non-terminal leaf is a legal, resumable state.
            // describe_generation_gate_leaf carries the raw detail (the specific
            // state and the op that advances it), never a generic message.
            let leaf_state = describe_generation_gate_leaf(role, blocks);
            return Err(crate::error::AppError::ValidationError(format!(
                "parent {pid} is not a valid generation point: chat requires a leaf assistant node as parent, but the leaf is {leaf_state}"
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
    let notice_blocks: Option<Vec<ContentBlock>> = crate::staleness::compute_notice(&state, &history).await?;

    // Plan 0089 D1 v3: the insight kind notice is a DB-stored synthetic row,
    // inserted ONCE at conversation creation (divergence E — the write
    // transaction, strictly after the LLM call succeeds). It is creation-only
    // and mutually exclusive with the staleness notice (which needs a parent
    // leaf — a new conversation has none, so `notice_blocks` is None on the
    // creation path). For the creation REQUEST the row doesn't exist yet, so
    // insert_insight_kind_notice splices it into `shaped` below (the transient
    // creation case); every SUBSEQUENT request (chat or branch) renders it
    // from the DB row via build_messages.
    let kind_notice_blocks: Option<Vec<ContentBlock>> = if is_new_conv && conversation_kind == "insight" {
        Some(vec![ContentBlock::Text { text: system_notice(INSIGHT_KIND_NOTICE) }])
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
        history.iter().filter(|(role, _, _)| !matches!(role.as_str(), "tool_use" | "tool_result")).cloned().collect()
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
    shaped.push(("user".to_string(), "text".to_string(), vec![ContentBlock::Text { text: payload.message.clone() }]));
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

    // Plan 0099 inc 1 (D8 per-unit persistence + O2 relay): the run is driven
    // by a spawned task that persists and relays each atomicity unit as it
    // lands — unit 0 commits the U node (+ the chat-flow notice) and the
    // creation row BEFORE the first LLM call, then the run loop persists and
    // relays the head and each tool round's C/R. So a first-round LLM failure
    // now leaves a childless U (a legal, resumable D4 state): the pre-0099
    // "divergence E" (LLM failure → zero rows) no longer holds for the chat
    // flow. Pre-stream validation above keeps its HTTP status codes; mid-run
    // failures and the completion are relayed as NDJSON lines.
    //
    // Plan 0111 Inc 4 (D6): the generation is registered BEFORE the spawn —
    // `rx` is the FIRST (pre-spawn) broadcast receiver, so the original
    // request's body is served from the same channel the run task publishes
    // to (and later stream attaches fan out onto). A second generation for
    // the same conversation is a 409 Conflict. The drop guard removes the
    // registry entry unconditionally on every task exit path.
    let (gen, rx) = state.generations.insert(&conversation_id).map_err(AppError::Conflict)?;
    let relay = GenRelay::new(gen);
    let guard = GenerationGuard::new(state.generations.clone(), conversation_id.clone());

    let user_msg_id = uuid::Uuid::new_v4().to_string();
    // The documented default (plan 0052): an absent toggle means "on".
    let generate_reasoning = payload.generate_reasoning.unwrap_or(true);

    // The synthetic notice to persist (0043 chat-flow shape): the staleness
    // notice (existing conversation — a parent leaf present and an app stale)
    // OR the insight kind notice (creation — kind 'insight'). Mutually
    // exclusive per request: a new conversation has no parent leaf (so
    // `notice_blocks` is None), and the kind notice is creation-only (so
    // `kind_notice_blocks` is None on the existing path). Both use the
    // identical insert shape: parent u_id, variant 1, bvcv 0; the head hangs
    // off it (variant 1); the bvcv map keys u_id → 1 either way, so the viewed
    // child is the notice (or the head when there is no notice). The insight
    // KIND notice additionally becomes a branching point (a user-run-member N)
    // and is keyed → 1 as well — see the post-op map below (plan 0102 DD3).
    let persisted_notice: Option<Vec<ContentBlock>> = notice_blocks.clone().or(kind_notice_blocks.clone());
    let notice_id: Option<String> = persisted_notice.as_ref().map(|_| uuid::Uuid::new_v4().to_string());
    // The head (the run's first C/A node, round 0) hangs off the notice when
    // present, else the U node.
    let head_parent = notice_id.clone().unwrap_or_else(|| user_msg_id.clone());

    // The COMPLETE post-op dense bvcv map (== the response map). The dense key
    // set is EXACTLY the branching-point nodes (U OR a user-run-member N) with
    // ≥1 child (plan 0050, generalized by plan 0102 DD3). The new U node is
    // always keyed → 1 (it now has one child — the notice when present, else
    // the new head; both at variant 1). The INSIGHT KIND notice is ALSO a
    // branching point — it is a user-run-member N (run_id `'r_' || U.id`) and
    // the new head hangs off it — so it is keyed → 1 too. The staleness notice
    // is a run-boundary node (run_id NULL), NOT a user-run-member, and is never
    // keyed. The old parent is a leaf assistant — the generation gate above
    // rejects any non-assistant leaf before reaching here — so it is a
    // non-branching-point row, stores 0, and is never keyed; the run-internal
    // nodes are non-branching-point too.
    let mut branch_viewed_child_variant: HashMap<String, i64> = payload.branch_viewed_child_variant.clone();
    branch_viewed_child_variant.insert(user_msg_id.clone(), 1);
    if kind_notice_blocks.is_some() {
        branch_viewed_child_variant.insert(notice_id.clone().unwrap(), 1);
    }

    let u_content: Vec<ContentBlock> = vec![ContentBlock::Text { text: payload.message.clone() }];

    debug!("POST / streaming conversation_id={}", conversation_id);
    tokio::spawn(async move {
        // Held to the task's end: its drop removes the generation from the
        // registry unconditionally (every exit path).
        let _guard = guard;

        // Unit 0: persist the U node (+ the chat-flow notice) and the creation
        // row in ONE transaction, commit. A failure here is relayed as an error
        // line (the run never started; there is no completion to report).
        // Unit 0 relays its own rows (the full persisted U and notice, in that
        // order) after its commit (plan 0099 inc 4 O7-enrich).
        let (u_node, notice_node) = match persist_chat_unit0(
            &state,
            &relay,
            &conversation_id,
            &model_id,
            is_new_conv,
            &conversation_kind,
            parent_id.as_deref(),
            &user_msg_id,
            &u_content,
            match (&notice_id, &persisted_notice) {
                (Some(nid), Some(nb)) => Some((nid.as_str(), nb.as_slice())),
                _ => None,
            },
            &branch_viewed_child_variant,
        )
        .await
        {
            Ok(nodes) => nodes,
            Err(e) => {
                relay.send_error(e.to_string());
                return;
            }
        };

        if relay.is_stopped() {
            // Stopped before the run started: end with the terminal stopped
            // line (no silent endings) — nothing beyond unit 0 was committed.
            relay.send_stopped();
            return;
        }

        match run_tool_loop(
            &state,
            &relay,
            RunInput { model_id: model_id.clone(), messages: in_messages, tools: resolved_specs, generate_reasoning },
            &conversation_id,
            FirstNodePlacement::Chat { head_parent },
        )
        .await
        {
            Ok(RunOutcome::Completed(result)) => {
                let selected_path_variants = match tree::walk_selected_path(&state.db, &conversation_id).await {
                    Ok(sp) => sp,
                    Err(e) => {
                        relay.send_error(e.to_string());
                        return;
                    }
                };
                // The full chain, decoded, for the client, in tree order: U →
                // N (when present) → head → … → A. The frontend rebuilds its
                // tree from parent_id links, so array order is advisory, but it
                // is kept in tree order to match the persisted shape.
                let mut new_messages: Vec<ApiConversationMessage> = Vec::with_capacity(2 + result.nodes.len());
                new_messages.push(u_node.clone());
                if let Some(nn) = &notice_node {
                    new_messages.push(nn.clone());
                }
                new_messages.extend(result.nodes);
                let response = ChatResponse {
                    reply: Some(result.final_text),
                    conversation_id,
                    model_id,
                    user_message_id: u_node.id.clone(),
                    assistant_message_id: result.final_node_id,
                    variant: 1,
                    selected_path_variants,
                    branch_viewed_child_variant,
                    new_messages,
                };
                match serde_json::to_value(&response) {
                    Ok(value) => relay.send_final(value),
                    Err(e) => relay.send_error(format!("failed to serialize the chat completion: {e}")),
                };
            }
            Ok(RunOutcome::Paused { run_id: _, branch_viewed_variant: _, nodes }) => {
                // The run paused at a continuation C-leaf (D6): a resumable
                // leaf, not a completion — the reply is null (no final text
                // yet) and the assistant node is the pause leaf (the C, or the R
                // after a mixed round). `run_id` / `branch_viewed_variant` are
                // unused here (a chat run hardcodes variant 1 and carries no
                // run_id in its response).
                let selected_path_variants = match tree::walk_selected_path(&state.db, &conversation_id).await {
                    Ok(sp) => sp,
                    Err(e) => {
                        relay.send_error(e.to_string());
                        return;
                    }
                };
                let leaf = match nodes.last() {
                    Some(n) => n.clone(),
                    None => {
                        relay.send_error("chat paused with no nodes (invariant violation)".to_string());
                        return;
                    }
                };
                let mut new_messages: Vec<ApiConversationMessage> = Vec::with_capacity(1 + nodes.len());
                new_messages.push(u_node.clone());
                if let Some(nn) = &notice_node {
                    new_messages.push(nn.clone());
                }
                new_messages.extend(nodes);
                let response = ChatResponse {
                    reply: None,
                    conversation_id,
                    model_id,
                    user_message_id: u_node.id.clone(),
                    assistant_message_id: leaf.id,
                    variant: 1,
                    selected_path_variants,
                    branch_viewed_child_variant,
                    new_messages,
                };
                match serde_json::to_value(&response) {
                    Ok(value) => relay.send_final(value),
                    Err(e) => relay.send_error(format!("failed to serialize the chat pause: {e}")),
                };
            }
            Ok(RunOutcome::Stopped) => {
                // Stopped mid-run (D5): the aborted round committed nothing;
                // the run ends at its current leaf (a resumable state).
                relay.send_stopped();
            }
            Err(e) => {
                relay.send_error(e.to_string());
            }
        }
    });

    Ok(streaming_response(rx))
}

/// Plan 0099 inc 1, D8 unit 0 (chat flow): persist the U node (variant 0, run
/// NULL, bvcv 1) + the chat-flow notice (variant 1, run NULL, bvcv 0, when
/// present) + the creation row (new conversation) + the complete post-op dense
/// bvcv map, in ONE transaction, commit. After the commit, the PERSISTED rows
/// (the load shape, plan 0099 inc 4 O7-enrich) are fetched and relayed — U
/// first, then the notice — so a relayed row is always a committed row (D8)
/// and byte-compatible with the GET /conversations/:id load shape. Returns the
/// persisted U node and the notice node (when present) so the caller can fold
/// them into the completion response. This unit commits BEFORE the first LLM
/// call, so a first-round LLM failure leaves a childless U (a legal, resumable
/// D4 state).
///
/// The inputs are heterogeneous (the `state` environment + the relay; the
/// conversation placement — new-row `model_id`/`kind` vs existing
/// `parent_id` — split across `is_new_conv`; and the node + bvcv data to
/// persist), so a parameter bag would obscure which is which rather than
/// clarify.
#[allow(clippy::too_many_arguments)]
async fn persist_chat_unit0(
    state: &Arc<AppState>,
    relay: &GenRelay,
    conversation_id: &str,
    model_id: &str,
    is_new_conv: bool,
    conversation_kind: &str,
    parent_id: Option<&str>,
    u_id: &str,
    u_content: &[ContentBlock],
    notice: Option<(&str, &[ContentBlock])>,
    post_op: &HashMap<String, i64>,
) -> AppResult<(ApiConversationMessage, Option<ApiConversationMessage>)> {
    let mut tx = state.db.begin().await?;

    if is_new_conv {
        // The conversation-creating INSERT sets `updated_at` explicitly (plan
        // 0111 Inc 3): the ADD COLUMN default is a constant placeholder, not
        // `datetime('now')`, so the row's sort timestamp must be written here.
        // `revision` stays at its DEFAULT 0 until the unit-0 commit bumps it.
        sqlx::query!(
            "INSERT INTO conversations (id, title, model_id, kind, updated_at) VALUES (?, ?, ?, ?, datetime('now'))",
            conversation_id,
            "New Chat",
            model_id,
            conversation_kind
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    // U node: hangs off the assistant leaf (parent_id), or is the root when
    // parent_id is None (the new-conversation path). variant 0, run_id NULL,
    // bvcv 1 (the viewed child is the notice — or the head when there is no
    // notice).
    let u_content_enc = crate::content::encode_content(u_content)?;
    // `stop_reason` is written explicitly NULL (a non-assistant row must be
    // NULL per the role-based CHECK — the column's `DEFAULT 'end_turn'` must
    // never apply here, plan 0099 D13).
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason) VALUES (?, ?, ?, ?, ?, ?, 0, NULL, 1, NULL)",
        u_id,
        conversation_id,
        "user",
        u_content_enc,
        "text",
        parent_id,
    )
    .execute(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // The chat-flow notice (staleness OR insight kind): variant 1, bvcv 0; the
    // head hangs off it. Run membership (plan 0102 DD1): the insight KIND
    // notice is a RUN MEMBER of the user run — it carries the user run's
    // `run_id` (`'r_' || U.id`, the U node being the user run's head). The
    // staleness notice stays a run-boundary node (`run_id` NULL) — it sits
    // BETWEEN two turns and is not a member of either run. The two share this
    // INSERT, so the run_id is conditional (only the kind notice is a member).
    let notice_id: Option<String> = match notice {
        Some((nid, nb)) => {
            let content = crate::content::encode_content(nb)?;
            let notice_run_id: Option<String> =
                if is_new_conv && conversation_kind == "insight" { Some(format!("r_{u_id}")) } else { None };
            // `stop_reason` explicit NULL (a non-assistant row, plan 0099 D13).
            sqlx::query!(
                "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason) VALUES (?, ?, ?, ?, ?, ?, 1, ?, 0, NULL)",
                nid,
                conversation_id,
                "synthetic",
                content,
                "text",
                u_id,
                notice_run_id,
            )
            .execute(&mut *tx)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;
            // Only the id is kept in memory here; the persisted row (the load
            // shape) is fetched after the commit (plan 0099 inc 4 O7-enrich).
            Some(nid.to_string())
        }
        None => None,
    };

    // Persist the COMPLETE post-op dense bvcv map (== the response map),
    // scoped to the conversation.
    for (id, variant) in post_op {
        sqlx::query!(
            "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ? AND conversation_id = ?",
            variant,
            id,
            conversation_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    // Content commit: bump the conversation's markers in this transaction
    // (plan 0111 Inc 3, D4) — unit 0 is a content commit on every path
    // (create and non-create).
    crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
    // Node-level pair (plan 0124 Inc 1): each created node commits content in
    // this same transaction, so bump it alongside the conversation.
    crate::db::bump_node_revision(&mut tx, u_id).await?;
    if let Some(nid) = &notice_id {
        crate::db::bump_node_revision(&mut tx, nid).await?;
    }
    tx.commit().await.map_err(crate::error::AppError::DatabaseError)?;

    // O7-enrich: the relayed rows are the PERSISTED rows (the load shape) —
    // fetched AFTER the unit's commit, so a relayed row is always a committed
    // row (D8) carrying the post-op bvcv values (the UPDATEs above are part of
    // this unit).
    let u_node = fetch_relay_row(state, u_id).await?;
    let notice_node = match notice_id {
        Some(nid) => Some(fetch_relay_row(state, &nid).await?),
        None => None,
    };
    relay.send_message(&u_node);
    if let Some(nn) = &notice_node {
        relay.send_message(nn);
    }
    Ok((u_node, notice_node))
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
        Some(other) => {
            Err(crate::error::AppError::ValidationError(format!("kind must be 'chat' or 'insight' (got '{other}')")))
        }
    }
}
