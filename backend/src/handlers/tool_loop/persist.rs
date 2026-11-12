//! Shared persistence + LLM-input plumbing for the tool-loop drivers (plan
//! 0077 pass 10): per-unit node persistence (D8), the D8 unit-2 tool round,
//! the truncation-notice injection, and the DB-path LLM-input rebuild that
//! keeps both drivers restart-safe (D3 / D10). The run driver
//! (`super::run_tool_loop`) and the continue driver
//! (`super::advance::continue_advance`) both build on these — the dependency
//! direction is strictly drivers -> persist.

use super::FirstNodePlacement;
use crate::content::{decode_content, encode_content, ContentBlock};
use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::generation::GenRelay;
use crate::handlers::chat::fetch_history;
use crate::llm::{build_messages, Message};
use crate::models::{ApiConversationMessage, ChainNode, ConversationMessage};
use crate::tools::{execute_tool, ToolSpec};
use crate::tree;
use sqlx::sqlite::SqliteConnection;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Fetch the full persisted row for a just-committed node (plan 0099 inc 4,
/// O7-enrich): the relayed message line and the response's `new_messages`
/// carry the PERSISTED row (the load shape), which is only fully known after
/// the DB write (`created_at` is DB-defaulted). Fetched AFTER the unit's
/// commit, so a relayed row is always a committed row (D8).
pub(crate) async fn fetch_relay_row(state: &Arc<AppState>, id: &str) -> AppResult<ApiConversationMessage> {
    let row = sqlx::query_as!(
        ConversationMessage,
        "SELECT id, conversation_id, role, content, content_type, created_at, parent_message_id, variant, branch_viewed_child_variant, run_id, stop_reason, provisional, revision, last_seen_revision FROM conversation_messages WHERE id = ?",
        id
    )
    .fetch_one(&state.db)
    .await
    .map_err(AppError::DatabaseError)?;
    ApiConversationMessage::from_db_row(row)
}

/// Insert one run-member node (bvcv 0 — every non-U row stores 0; the column
/// defaults to 1, so it must be written explicitly). `run_id` is always a
/// member's run id (`'r_' || head id`).
pub(super) async fn insert_node(
    tx: &mut SqliteConnection,
    conversation_id: &str,
    node: &ChainNode,
    parent: Option<&str>,
    variant: i64,
    run_id: &str,
) -> AppResult<()> {
    let content = encode_content(&node.blocks)?;
    // `stop_reason` is written explicitly (not left to the column's
    // `DEFAULT 'end_turn'`): an `assistant` node carries the raw provider
    // reason, every other node carries NULL — the role-based CHECK rejects a
    // non-NULL stop_reason on a non-assistant row, so the DEFAULT must never
    // apply here (plan 0099 D13).
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, 0, ?)",
        node.id,
        conversation_id,
        node.role,
        content,
        node.content_type,
        parent,
        variant,
        run_id,
        node.stop_reason,
    )
    .execute(tx)
    .await
    .map_err(AppError::DatabaseError)?;
    Ok(())
}

/// Persist the run's HEAD node (round 0) in its own transaction, commit, then
/// fetch + relay the PERSISTED rows (the load shape, plan 0099 inc 4
/// O7-enrich): the branch-flow notice first (if persisted), then the head.
/// Returns the persisted branch notice node (if any) and the U node's post-op
/// variant (branch only). The head is the run's first node, so its id defines
/// the run_id (passed in as `'r_' || head id`).
pub(super) async fn persist_head(
    state: &Arc<AppState>,
    relay: &GenRelay,
    head: &ChainNode,
    run_id: &str,
    first: &FirstNodePlacement,
    conversation_id: &str,
) -> AppResult<(Option<ApiConversationMessage>, Option<i64>)> {
    let mut tx = state.db.begin().await?;

    // `promote_head_in_place` (plan 0123 Inc 4, Option B): a quiet branch run
    // promotes its run-start provisional node IN PLACE (the row already exists
    // as the head slot — UPDATE it to the final fields, no insert); every other
    // placement (chat, and a stale branch whose head hangs off the notice)
    // INSERTS a fresh head row.
    let (notice_id, head_parent, head_variant, branch_viewed_variant, promote_head_in_place) = match first {
        FirstNodePlacement::Chat { head_parent } => (None, head_parent.clone(), 1, None, false),
        FirstNodePlacement::Branch {
            branch_point_id,
            notice,
            bvcv,
            provisional_node_id,
            provisional_variant,
            head_id,
        } => {
            // Plan 0123 Inc 4 (Option B): the run's not-yet-answered node was
            // persisted at RUN START as a provisional node (`provisional_node_id`
            // at `provisional_variant` under the branch point). Promotion:
            // - quiet: the provisional row IS the head slot (`provisional_node_id
            //   == head_id == head.id`) — UPDATE it to the final fields (role,
            //   content, content_type, stop_reason) and clear the flag; no insert.
            // - stale: the provisional row is the branch-flow NOTICE slot
            //   (`provisional_node_id` a pre-generated notice id, final content
            //   and run_id from run start) — clear its flag; the head is a fresh
            //   node under the notice at variant 1 (an insert).
            // The row must still be provisional: a missing row (rolled back by a
            // concurrent stop) or a promoted row (double promotion) is a loud
            // invariant violation — no fallback.
            let prov = sqlx::query!(
                "SELECT id, provisional FROM conversation_messages WHERE id = ? AND conversation_id = ?",
                provisional_node_id,
                conversation_id
            )
            .fetch_optional(&mut *tx)
            .await
            .map_err(AppError::DatabaseError)?
            .ok_or_else(|| {
                AppError::InternalError(anyhow::anyhow!(
                    "branch run's provisional node {provisional_node_id} (conversation {conversation_id}) is missing — it was persisted at run start but is gone (rolled back, or never committed)"
                ))
            })?;
            if !prov.provisional {
                return Err(AppError::InternalError(anyhow::anyhow!(
                    "branch run's provisional node {provisional_node_id} (conversation {conversation_id}) is not provisional — it was already promoted or rolled back before persist_head (corruption)"
                )));
            }
            let is_quiet = notice.is_none();
            if is_quiet {
                // The quiet provisional row IS the head slot: its id must equal
                // both the pre-generated head id and the head node's id.
                if *provisional_node_id != head.id || head.id != *head_id {
                    return Err(AppError::InternalError(anyhow::anyhow!(
                        "quiet branch run's provisional node id {provisional_node_id} / pre-generated head id {head_id} / head node id {} do not all agree (invariant violation)",
                        head.id
                    )));
                }
            }
            let mut notice_id: Option<String> = None;
            let (head_parent, head_variant, promote_head_in_place) = if is_quiet {
                // Quiet: the provisional row IS the head slot — promoted in
                // place below (final fields + clear the flag). No insert.
                (branch_point_id.clone(), *provisional_variant, true)
            } else {
                // Stale: the provisional row is the notice — clear its flag and
                // RE-POINT its run_id from `r_<own id>` (the provisional-window
                // invariant, plan 0123 Inc 5, S7: the run_id names an existing
                // row — itself) to the new run's id `r_<head id>` (the `run_id`
                // parameter); content, role, parent and variant are already
                // final from run start. The head is a fresh node under the
                // notice at variant 1 (inserted below). The notice is not a
                // bvcv-storing node (not a U / user-run-member N), so its
                // stored bvcv stays 0.
                sqlx::query!(
                    "UPDATE conversation_messages
                     SET provisional = 0, source_variant = NULL, run_id = ?
                     WHERE id = ? AND conversation_id = ?",
                    run_id,
                    provisional_node_id,
                    conversation_id
                )
                .execute(&mut *tx)
                .await
                .map_err(AppError::DatabaseError)?;
                notice_id = Some(provisional_node_id.clone());
                (provisional_node_id.clone(), 1, false)
            };

            // Repoint the branch point's bvcv to the new branch's topmost child
            // (the provisional node's variant) over the complete post-op map
            // (payload + branch point → provisional_variant).
            let mut post_op = bvcv.clone();
            post_op.insert(branch_point_id.clone(), *provisional_variant);
            for (id, variant) in &post_op {
                sqlx::query!(
                    "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ? AND conversation_id = ?",
                    variant,
                    id,
                    conversation_id
                )
                .execute(&mut *tx)
                .await
                .map_err(AppError::DatabaseError)?;
            }
            (notice_id, head_parent, head_variant, Some(*provisional_variant), promote_head_in_place)
        }
    };

    if promote_head_in_place {
        // Quiet branch: the head row already exists (the promoted provisional
        // node) — set its FINAL fields (role, content, content_type,
        // stop_reason) and clear the flag. The id, parent, variant and run_id
        // are already correct from run start. `head.stop_reason` is the raw
        // provider reason for an A head (non-NULL) or NULL for a C head — the
        // role-based CHECK is satisfied by the final (role, stop_reason) pair.
        let content = encode_content(&head.blocks)?;
        sqlx::query!(
            "UPDATE conversation_messages
             SET role = ?, content = ?, content_type = ?, stop_reason = ?, provisional = 0, source_variant = NULL
             WHERE id = ? AND conversation_id = ?",
            head.role,
            content,
            head.content_type,
            head.stop_reason,
            head.id,
            conversation_id
        )
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;
    } else {
        insert_node(&mut tx, conversation_id, head, Some(&head_parent), head_variant, run_id).await?;
    }
    // Content commit: bump the conversation's markers in this transaction
    // (plan 0111 Inc 3, D4).
    crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
    // Node-level pair (plan 0124 Inc 1): the head node commits its final
    // content in this transaction (insert, or in-place promotion), so bump
    // it; a stale-branch notice also commits here (its run_id re-point is the
    // run-start node's final write), so bump it too.
    crate::db::bump_node_revision(&mut tx, &head.id).await?;
    if let Some(nid) = &notice_id {
        crate::db::bump_node_revision(&mut tx, nid).await?;
    }
    tx.commit().await.map_err(AppError::DatabaseError)?;

    // O7-enrich: relay the PERSISTED rows (the load shape), fetched after the
    // unit's commit — the notice first (if any), then the head.
    let notice_node = match &notice_id {
        Some(nid) => Some(fetch_relay_row(state, nid).await?),
        None => None,
    };
    if let Some(nn) = &notice_node {
        relay.send_message(nn);
    }
    let head_node = fetch_relay_row(state, &head.id).await?;
    relay.send_message(&head_node);
    Ok((notice_node, branch_viewed_variant))
}

/// Persist a run-INTERNAL node (round ≥ 1: a C or A node that is not the head)
/// in its own transaction, commit, then fetch + relay the PERSISTED row (the
/// load shape, plan 0099 inc 4 O7-enrich). It hangs off `parent` (the previous
/// run node) at variant 0.
pub(super) async fn persist_internal(
    state: &Arc<AppState>,
    relay: &GenRelay,
    node: &ChainNode,
    run_id: &str,
    parent: Option<&str>,
    conversation_id: &str,
) -> AppResult<ApiConversationMessage> {
    let mut tx = state.db.begin().await?;
    insert_node(&mut tx, conversation_id, node, parent, 0, run_id).await?;
    // Content commit: bump the conversation's markers in this transaction
    // (plan 0111 Inc 3, D4).
    crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
    // Node-level pair (plan 0124 Inc 1): the internal node is a freshly
    // created node committing in this transaction, so bump it alongside the
    // conversation.
    crate::db::bump_node_revision(&mut tx, &node.id).await?;
    tx.commit().await.map_err(AppError::DatabaseError)?;
    let row = fetch_relay_row(state, &node.id).await?;
    relay.send_message(&row);
    Ok(row)
}

/// D8 unit 2: execute every tool_use in the round IN the given transaction
/// (writing tools commit atomically with the R node), and build the user-side
/// tool_result blocks. A tool whose name is not in the offered set, or a tool
/// that errors, becomes a FAILED tool_result (plan 0069 catch-and-transport) —
/// the run continues.
pub(super) async fn execute_tools_round(
    state: &Arc<AppState>,
    tx: &mut SqliteConnection,
    uses: &[(String, String, serde_json::Value)],
    in_messages: &[Message],
    conversation_id: &str,
    resolved_specs: &[ToolSpec],
) -> AppResult<Vec<ContentBlock>> {
    let mut result_blocks: Vec<ContentBlock> = Vec::new();
    for (id, name, input) in uses {
        let (content, is_error) = if !resolved_specs.iter().any(|s| s.name == *name) {
            // Enforcement guard (plan 0050 → 0069): a hallucinated tool name
            // becomes a failed tool_result naming the offered set.
            (
                format!(
                    "tool '{name}' was requested but is not in the offered set (offered: {})",
                    resolved_specs.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")
                ),
                true,
            )
        } else {
            // Catch-and-transport (plan 0069): ANY `Err` from `execute_tool`
            // becomes a failed tool_result carrying the raw `Display` text.
            // `in_messages` is the staleness guard's scan input (plan 0078
            // Inc 4): path history + this run's tool results so far, including
            // the assistant turn that asked for this call.
            match execute_tool(&mut *tx, &state.db_ro, name, input, in_messages, conversation_id).await {
                Ok(out) => (out, false),
                Err(e) => (e.to_string(), true),
            }
        };
        result_blocks.push(ContentBlock::ToolResult { tool_use_id: id.clone(), content, is_error });
    }
    Ok(result_blocks)
}

/// Build the LLM input from the DB path to `leaf_id`: walk up to the root,
/// fetch the history, shape it (drop tool nodes when no tools are offered —
/// request shaping only, the DB tree is untouched), and build the message
/// array (system prompt + user background + history). Rebuilding from the DB
/// path after each committed unit is what makes the run restart-safe (D3 / D10).
pub(super) async fn build_llm_input(
    state: &Arc<AppState>,
    leaf_id: &str,
    resolved_specs: &[ToolSpec],
) -> AppResult<Vec<Message>> {
    let path = tree::walk_up_to_root(&state.db, leaf_id).await?;
    let history = fetch_history(state, &path).await?;
    let shaped: Vec<(String, String, Vec<ContentBlock>)> = if resolved_specs.is_empty() {
        history.iter().filter(|(role, _, _)| !matches!(role.as_str(), "tool_use" | "tool_result")).cloned().collect()
    } else {
        history
    };
    build_messages(state, &shaped, None).await
}

/// (plan 0099 D13) Inject the token-limit truncation notice at the resume point
/// after a truncated assistant turn: persist a synthetic-role run-member
/// (the same `run_id`, hanging under the truncated A node at variant 0)
/// carrying the shared [`TRUNCATION_NOTICE_BODY`] (via [`system_notice`]), then
/// rebuild the LLM input from the DB path through the notice (so the next
/// round sees the notice as the last wire entry). Returns the persisted notice
/// row (for the response's `new_messages`), the notice node's id (the new
/// advance parent), and the rebuilt LLM input.
pub(super) async fn inject_truncation_notice(
    state: &Arc<AppState>,
    relay: &GenRelay,
    conversation_id: &str,
    run_id: &str,
    truncated_a_id: &str,
    resolved_specs: &[ToolSpec],
) -> AppResult<(ApiConversationMessage, String, Vec<Message>)> {
    let n_id = uuid::Uuid::new_v4().to_string();
    let notice_blocks =
        vec![ContentBlock::Text { text: crate::content::system_notice(crate::content::TRUNCATION_NOTICE_BODY) }];
    let n_node = ChainNode {
        id: n_id.clone(),
        role: "synthetic".into(),
        content_type: "text".into(),
        blocks: notice_blocks,
        stop_reason: None,
    };
    // Persisted + relayed as its own atomicity unit (per-unit persistence, D3):
    // a disconnect after it leaves the notice intact.
    let n_row = persist_internal(state, relay, &n_node, run_id, Some(truncated_a_id), conversation_id).await?;
    // Rebuild the next round's LLM context from the path through the notice.
    let new_in = build_llm_input(state, &n_id, resolved_specs).await?;
    Ok((n_row, n_id, new_in))
}

/// The parent C's tool_uses (`(id, name, input)`, in the C's order) plus the
/// existing R's results (by `tool_use_id`), fetched from the DB BEFORE the D8
/// unit-2 transaction opens. The reads are of committed rows; keeping them out
/// of the write tx avoids a read-while-write on rollback-journal SQLite.
/// `existing_r_id` is the R to merge from (`None` when the R is being created —
/// the leaf was a C, so there is no prior R).
pub(super) async fn fetch_r_source(
    state: &Arc<AppState>,
    c_id: &str,
    existing_r_id: Option<&str>,
) -> AppResult<(Vec<(String, String, serde_json::Value)>, HashMap<String, ContentBlock>)> {
    let c_row = sqlx::query!("SELECT content FROM conversation_messages WHERE id = ?", c_id)
        .fetch_one(&state.db)
        .await
        .map_err(AppError::DatabaseError)?;
    let c_blocks = decode_content(&c_row.content)?;
    let c_uses: Vec<(String, String, serde_json::Value)> = c_blocks
        .iter()
        .filter_map(|b| match b {
            ContentBlock::ToolUse { id, name, input } => Some((id.clone(), name.clone(), input.clone())),
            _ => None,
        })
        .collect();

    let mut existing: HashMap<String, ContentBlock> = HashMap::new();
    if let Some(r_id) = existing_r_id {
        let r_row = sqlx::query!("SELECT content FROM conversation_messages WHERE id = ?", r_id)
            .fetch_one(&state.db)
            .await
            .map_err(AppError::DatabaseError)?;
        for b in decode_content(&r_row.content)? {
            if let ContentBlock::ToolResult { tool_use_id, .. } = &b {
                existing.insert(tool_use_id.clone(), b.clone());
            }
        }
    }
    Ok((c_uses, existing))
}

/// Merge the existing R's results with `new_results` into the full R content
/// (pure, in-memory): the C's tool_uses, in the C's order, for the tool_uses
/// that have a result (existing or new). A tool_use with no result yet is
/// omitted — the R accumulates as the run answers / executes.
pub(super) fn merge_r_blocks(
    c_uses: &[(String, String, serde_json::Value)],
    mut existing: HashMap<String, ContentBlock>,
    new_results: &[ContentBlock],
) -> Vec<ContentBlock> {
    for b in new_results {
        if let ContentBlock::ToolResult { tool_use_id, .. } = b {
            existing.insert(tool_use_id.clone(), b.clone());
        }
    }
    let mut r_blocks: Vec<ContentBlock> = Vec::new();
    for (id, _, _) in c_uses {
        if let Some(b) = existing.get(id) {
            r_blocks.push(b.clone());
        }
    }
    r_blocks
}

/// The C's tool_uses that still have no result in `r_blocks` (in the C's
/// order): the remaining pending set after an R is built. Empty when every
/// tool_use of the C is answered / executed.
pub(super) fn pending_after_r(
    c_uses: &[(String, String, serde_json::Value)],
    r_blocks: &[ContentBlock],
) -> Vec<(String, String, serde_json::Value)> {
    let r_ids: HashSet<String> = r_blocks
        .iter()
        .filter_map(|b| match b {
            ContentBlock::ToolResult { tool_use_id, .. } => Some(tool_use_id.clone()),
            _ => None,
        })
        .collect();
    c_uses.iter().filter(|(id, _, _)| !r_ids.contains(id)).cloned().collect()
}

/// Persist the R node for the parent C (D8 unit 2) IN the given transaction —
/// the tool execution commits atomically with the R. CREATE a new R under C
/// (`existing_r_id` is `None`) or UPDATE the existing R's content (`Some` — the
/// R accumulates its results). `r_blocks` is the FULL R content. No commit, no
/// relay — the caller commits, then fetches the persisted row (the load shape,
/// plan 0099 inc 4 O7-enrich) and relays it. Returns the R's id.
pub(super) async fn persist_r_in_tx(
    tx: &mut SqliteConnection,
    conversation_id: &str,
    c_id: &str,
    existing_r_id: Option<&str>,
    r_blocks: &[ContentBlock],
    run_id: &str,
) -> AppResult<String> {
    match existing_r_id {
        Some(r_id) => {
            let content = encode_content(r_blocks)?;
            sqlx::query!(
                "UPDATE conversation_messages SET content = ? WHERE id = ? AND conversation_id = ?",
                content,
                r_id,
                conversation_id
            )
            .execute(tx)
            .await
            .map_err(AppError::DatabaseError)?;
            Ok(r_id.to_string())
        }
        None => {
            let r_id = uuid::Uuid::new_v4().to_string();
            let r_node = ChainNode {
                id: r_id.clone(),
                role: "tool_result".into(),
                content_type: "tool_result".into(),
                blocks: r_blocks.to_vec(),
                stop_reason: None,
            };
            insert_node(tx, conversation_id, &r_node, Some(c_id), 0, run_id).await?;
            Ok(r_id)
        }
    }
}
