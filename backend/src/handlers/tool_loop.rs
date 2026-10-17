//! The native tool-calling loop (plan 0050: the run as unit of operation),
//! restructured for **per-unit persistence** (plan 0099 inc 1, D8 atomicity
//! units). Each LLM round produces a node (C or A) that is persisted and
//! COMMITTED as its own transaction and relayed to the response stream as it
//! lands — instead of one atomic write at run end. A tool round's tool
//! execution + its R node + the tools' side effects land in ONE transaction
//! (D8 unit 2): `execute_tool` takes the unit's transaction so writing tools
//! commit atomically with their R node (pre-0099 they auto-committed outside
//! the run's tx via `&Arc<AppState>`).
//!
//! Round grammar (unchanged from plan 0050): a tool round emits a C node
//! (role `tool_use`) then a tool-result R node (role `tool_result`); a
//! no-tool round is the final A node (role `assistant`, `text`) and ends the
//! loop. The run is `U, [C, R, …], A` (chat) or the branch sibling run
//! `[N?, head, …, A]` (branch — the head is a C or A node).
//!
//! Failure transport (plan 0069): a tool-execution error — or a tool_use whose
//! name is not in the offered set — no longer aborts the run; the error's raw
//! `Display` text becomes a FAILED tool_result (`is_error: true`) and the loop
//! continues. An LLM error (`call_llm`) still aborts the run (it is returned
//! as `Err` and the spawned run task relays an error line). Per-unit
//! persistence changes the pre-0099 "divergence E" (LLM failure → zero rows)
//! for the chat flow: the run's unit 0 (U + notice) commits BEFORE the first
//! LLM call, so a first-round LLM failure now leaves a childless U (a legal,
//! resumable D4 state). Committed units always survive; only the in-flight
//! unit rolls back.
//!
//! Disconnect (O2 transport): the caller relays each node via [`RunRelay`].
//! When the client drops the connection the relay reports disconnect at the
//! next unit boundary and the run halts there (returning
//! [`RunOutcome::Disconnected`]); every already-committed unit survives.

use crate::content::{decode_content, encode_content, ContentBlock};
use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::handlers::chat::fetch_history;
use crate::handlers::relay::RunRelay;
use crate::llm::{build_messages, call_llm, LlmCallParams, Message, MessageRole, StopReason};
use crate::models::{ApiConversationMessage, ChainNode, ConversationMessage};
use crate::tools::{execute_tool, ToolSpec};
use crate::tree;
use sqlx::sqlite::SqliteConnection;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// (plan 0099 D13) The auto-continue budget: the maximum number of automatic
/// token-limit continuations a single logical turn may undergo BEFORE it stops
/// at a truncated leaf. A run that keeps truncating is capped at
/// `1 + MAX_AUTO_CONTINUE_TURNS` LLM calls (the original call + this many
/// re-invocations); at the cap the run STOPS at the truncated A leaf (a
/// resumable state, advanced by an explicit `continue` — which is NOT bounded
/// by this cap, since that is a deliberate user action, not an automatic one).
const MAX_AUTO_CONTINUE_TURNS: usize = 3;

/// Where the run's HEAD (first C or A node, round 0) hangs. Chat and branch
/// differ only here: chat's U node (and chat-flow notice) were already
/// persisted by the caller's unit 0, so the head is a plain run-internal
/// child of that node; branch creates a fresh sibling under the run's
/// pre-existing BRANCH POINT (a U node, or — for an insight branch, plan 0102
/// DD3 — the user-run-member kind notice N), doing the `max_variant` select,
/// the optional branch notice (a run member), and the branch-point bvcv
/// repoint inside the head's own transaction.
pub enum FirstNodePlacement {
    /// Chat: the head hangs off the unit-0 node (the U node, or the chat-flow
    /// staleness/kind notice) at variant 1. No bvcv change (the caller's unit 0
    /// already repointed U → 1). `head_parent` is that node's id.
    Chat { head_parent: String },
    /// Branch: the head is a new sibling under the run's pre-existing branch
    /// point (`branch_point_id` — a U node for a chat-kind / staleness branch,
    /// or the user-run-member kind notice N for an insight branch, plan 0102
    /// DD3). The head's transaction does: `SELECT MAX(variant)` under
    /// `branch_point_id` → `next_variant`; persist the branch-flow staleness
    /// notice (if any) as a run MEMBER at `next_variant` (plan 0078 B/F4);
    /// insert the head (variant 1 under the notice, else `next_variant`
    /// directly under the branch point); repoint the branch point's bvcv to
    /// `next_variant` over the complete post-op map `bvcv`.
    Branch { branch_point_id: String, notice: Option<Vec<ContentBlock>>, bvcv: HashMap<String, i64> },
}

/// The outcome of a run: it completed (carrying the metadata the caller needs
/// to build the completion response) or the client disconnected mid-run (the
/// committed units survive; there is no completion to report).
pub enum RunOutcome {
    Completed(RunResult),
    /// The run paused at a continuation C-leaf (D6): a round carried only
    /// continuation tool_uses, so the run stops at the C (a resumable leaf)
    /// instead of executing the continuation tool — its answer arrives on a
    /// later `continue`. The C is already persisted (a real, visible, childless
    /// node); `nodes` is the run's tail so far in tree order (its last element
    /// is the pause leaf — the C, or an R after a mixed round's non-continuation
    /// execution); `run_id` is the run's id (`'r_' || <head id>`);
    /// `branch_next_variant` is the U node's post-op variant (`None` for a chat
    /// run, `Some` for a branch run) — the caller needs it to build a
    /// well-formed pause response.
    Paused {
        run_id: String,
        nodes: Vec<ApiConversationMessage>,
        branch_next_variant: Option<i64>,
    },
    Disconnected,
}

/// Metadata the caller needs to build the retained completion response (D2):
/// the run's final text, its id, the final A node's id, the run's persisted
/// nodes (tree order), and — for a branch — the U node's post-op variant.
pub struct RunResult {
    pub final_text: String,
    pub run_id: String,
    pub final_node_id: String,
    /// The run's persisted nodes in tree order. For a chat run this is
    /// `[head, …, A]` (the U node and chat-flow notice were persisted by the
    /// caller's unit 0 and are NOT run members). For a branch run this is
    /// `[branch-notice?, head, …, A]` — the branch-flow notice IS a run member.
    pub nodes: Vec<ApiConversationMessage>,
    /// The U node's post-op bvcv value after a branch run (its repointed
    /// variant); `None` for a chat run (the response hardcodes variant 1).
    pub branch_next_variant: Option<i64>,
}

/// The LLM request configuration for a run: the model to call, the message
/// array to send, the offered tool set, and the reasoning toggle. Bundled so
/// [`run_tool_loop`] stays under the argument-count lint (these four are the
/// "what to generate" inputs, distinct from the run's environment `state`/
/// `relay`, its `conversation_id`, and its structural `first` placement).
pub struct RunInput {
    pub model_id: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSpec>,
    pub generate_reasoning: bool,
}

/// Fetch the full persisted row for a just-committed node (plan 0099 inc 4,
/// O7-enrich): the relayed message line and the response's `new_messages`
/// carry the PERSISTED row (the load shape), which is only fully known after
/// the DB write (`created_at` is DB-defaulted). Fetched AFTER the unit's
/// commit, so a relayed row is always a committed row (D8).
pub(crate) async fn fetch_relay_row(state: &Arc<AppState>, id: &str) -> AppResult<ApiConversationMessage> {
    let row = sqlx::query_as!(
        ConversationMessage,
        "SELECT id, conversation_id, role, content, content_type, created_at, parent_message_id, variant, branch_viewed_child_variant, run_id, stop_reason FROM conversation_messages WHERE id = ?",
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
async fn insert_node(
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
async fn persist_head(
    state: &Arc<AppState>,
    relay: &RunRelay,
    head: &ChainNode,
    run_id: &str,
    first: &FirstNodePlacement,
    conversation_id: &str,
) -> AppResult<(Option<ApiConversationMessage>, Option<i64>)> {
    let mut tx = state.db.begin().await?;

    let (notice_id, head_parent, head_variant, branch_next_variant) = match first {
        FirstNodePlacement::Chat { head_parent } => (None, head_parent.clone(), 1, None),
        FirstNodePlacement::Branch { branch_point_id, notice, bvcv } => {
            let max_variant: i64 = sqlx::query_scalar!(
                "SELECT COALESCE(MAX(variant), 0) FROM conversation_messages WHERE parent_message_id = ?",
                branch_point_id
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(AppError::DatabaseError)?;
            let next_variant = max_variant + 1;

            let mut notice_id: Option<String> = None;
            let (head_parent, head_variant) = if let Some(nb) = notice {
                // The branch-flow notice is a run MEMBER (plan 0078 F4): it
                // carries the new run's run_id and sits at `next_variant`
                // under the branch point; the head hangs off it at variant 1.
                let nid = uuid::Uuid::new_v4().to_string();
                let nnode = ChainNode {
                    id: nid.clone(),
                    role: "synthetic".into(),
                    content_type: "text".into(),
                    blocks: nb.clone(),
                    stop_reason: None,
                };
                insert_node(&mut tx, conversation_id, &nnode, Some(branch_point_id.as_str()), next_variant, run_id)
                    .await?;
                // Only the id is kept in memory here; the persisted row (the
                // load shape) is fetched after the commit (O7-enrich).
                notice_id = Some(nid.clone());
                (nid, 1)
            } else {
                // Quiet branch: the head hangs directly under the branch point
                // at `next_variant`.
                (branch_point_id.clone(), next_variant)
            };

            // Repoint the branch point's bvcv to the new branch's topmost child
            // over the complete post-op map (payload + branch point → next_variant).
            let mut post_op = bvcv.clone();
            post_op.insert(branch_point_id.clone(), next_variant);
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
            (notice_id, head_parent, head_variant, Some(next_variant))
        }
    };

    insert_node(&mut tx, conversation_id, head, Some(&head_parent), head_variant, run_id).await?;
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
    Ok((notice_node, branch_next_variant))
}

/// Persist a run-INTERNAL node (round ≥ 1: a C or A node that is not the head)
/// in its own transaction, commit, then fetch + relay the PERSISTED row (the
/// load shape, plan 0099 inc 4 O7-enrich). It hangs off `parent` (the previous
/// run node) at variant 0.
async fn persist_internal(
    state: &Arc<AppState>,
    relay: &RunRelay,
    node: &ChainNode,
    run_id: &str,
    parent: Option<&str>,
    conversation_id: &str,
) -> AppResult<ApiConversationMessage> {
    let mut tx = state.db.begin().await?;
    insert_node(&mut tx, conversation_id, node, parent, 0, run_id).await?;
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
async fn execute_tools_round(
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

/// The native tool-calling loop with per-unit persistence (plan 0099 inc 1).
///
/// Round 0 produces the run's HEAD (a C or A node) and persists it via
/// `first` (chat: child of the unit-0 node; branch: a new sibling under the
/// run's U node). Each tool round then persists the head/C in one unit and the
/// tools + R node in a second unit (D8). Each no-tool round is the final A.
/// Every unit is committed before its relay, so a client disconnect halts the
/// run at the next unit boundary with all prior units intact.
///
/// `conversation_id` (plan 0045) identifies the conversation this run is being
/// grown into — forwarded to `execute_tool` so the application tools can
/// auto-link the conversation to the applications they touch.
pub async fn run_tool_loop(
    state: &Arc<AppState>,
    relay: &RunRelay,
    input: RunInput,
    conversation_id: &str,
    first: FirstNodePlacement,
) -> AppResult<RunOutcome> {
    let model_id = input.model_id.as_str();
    let mut in_messages = input.messages;
    let resolved_specs = input.tools;
    // The continuation tool names (D6 registry, from the OFFERED set — mirroring
    // `continue_advance`: a round carrying only these pauses at the C (a
    // resumable leaf) instead of executing the continuation tool).
    let cont_names: HashSet<String> = resolved_specs.iter().filter(|s| s.continues).map(|s| s.name.clone()).collect();
    let generate_reasoning = input.generate_reasoning;
    let mut nodes: Vec<ApiConversationMessage> = Vec::new();
    let mut final_text: Option<String> = None;
    let mut run_id: Option<String> = None;
    let mut head_id: Option<String> = None;
    let mut final_node_id: Option<String> = None;
    let mut branch_next_variant: Option<i64> = None;
    let mut prev_id: Option<String> = None;
    // D13 auto-continue budget (see MAX_AUTO_CONTINUE_TURNS): how many
    // token-limit continuations this logical turn has already consumed.
    let mut auto_continue_used: usize = 0;

    const MAX_ROUNDS: usize = 10;
    for round in 0..MAX_ROUNDS {
        // A client that disconnected at a prior unit boundary: stop quietly —
        // the committed units survive, and there is no one to send to.
        if relay.is_disconnected() {
            return Ok(RunOutcome::Disconnected);
        }

        let turn = call_llm(
            &state.client,
            LlmCallParams {
                provider_type: state.provider_type,
                api_key: &state.api_key,
                base_url: &state.api_url,
                model: model_id,
                messages: &in_messages,
                tools: &resolved_specs,
                generate_reasoning,
            },
        )
        .await?;

        // Collect the turn's tool_use blocks (id, name, input) in order.
        let uses: Vec<(String, String, serde_json::Value)> = turn
            .blocks
            .iter()
            .filter_map(|b| match b {
                ContentBlock::ToolUse { id, name, input } => Some((id.clone(), name.clone(), input.clone())),
                _ => None,
            })
            .collect();

        if uses.is_empty() {
            // No tool calls: this turn is a final A node (the run's head on
            // round 0, a run-internal node otherwise). `turn.blocks` is the
            // turn's FULL block array (plan 0052) — a final turn may carry a
            // leading Reasoning block alongside the Text; the A node keeps it
            // verbatim, and `content_type` stays "text" (the kind
            // discriminator, not a description of block composition). The
            // turn's RAW provider stop reason is persisted verbatim (plan
            // 0099 D13): a `max_tokens` reason marks a truncated (resumable)
            // turn; every other reason is terminal.
            let stop_reason = turn.stop_reason.clone();
            let a_id = uuid::Uuid::new_v4().to_string();
            let node = ChainNode {
                id: a_id.clone(),
                role: "assistant".into(),
                content_type: "text".into(),
                blocks: turn.blocks.clone(),
                stop_reason: stop_reason.clone(),
            };
            let a_row = if round == 0 {
                let rid = format!("r_{a_id}");
                let (notice_node, nvariant) = persist_head(state, relay, &node, &rid, &first, conversation_id).await?;
                if relay.is_disconnected() {
                    return Ok(RunOutcome::Disconnected);
                }
                if let Some(nn) = notice_node {
                    nodes.push(nn);
                }
                branch_next_variant = nvariant;
                run_id = Some(rid);
                head_id = Some(a_id.clone());
                // persist_head already relayed the head; fetch the same
                // committed row for the chain (O7-enrich).
                fetch_relay_row(state, &a_id).await?
            } else {
                let a_row = persist_internal(
                    state,
                    relay,
                    &node,
                    run_id.as_ref().unwrap(),
                    prev_id.as_deref(),
                    conversation_id,
                )
                .await?;
                if relay.is_disconnected() {
                    return Ok(RunOutcome::Disconnected);
                }
                a_row
            };
            nodes.push(a_row.clone());

            // Plan 0099 D13 auto-continue: a `max_tokens` turn was truncated
            // (thinking-only or thinking+partial-text, never a `tool_use` —
            // tool_use is atomic and the budget dies in the thinking phase).
            // If the auto-continue budget has not been exhausted, inject a
            // synthetic truncation notice (a run-member at the resume point,
            // same run) and re-invoke the LLM in the same run (a fresh A node)
            // — looping, since the re-invoked turn may itself truncate. At the
            // cap the run STOPS at the truncated A leaf (a resumable state —
            // advanced by `continue`, which is not bounded by this cap), not a
            // terminal A.
            let truncated = match stop_reason.as_deref() {
                Some(raw) => matches!(StopReason::from_raw(raw)?, StopReason::MaxTokens),
                None => {
                    // A provider that omits the stop reason on an assistant
                    // turn: the role-based CHECK would reject the row, so this
                    // is unreachable in practice — surface it loudly, no
                    // fallback.
                    return Err(AppError::InternalError(anyhow::anyhow!(
                        "assistant turn {a_id} carried no provider stop reason (corruption)"
                    )));
                }
            };
            if truncated && auto_continue_used < MAX_AUTO_CONTINUE_TURNS {
                auto_continue_used += 1;
                let (n_row, n_id, new_in) = inject_truncation_notice(
                    state,
                    relay,
                    conversation_id,
                    run_id.as_ref().unwrap(),
                    &a_id,
                    &resolved_specs,
                )
                .await?;
                if relay.is_disconnected() {
                    return Ok(RunOutcome::Disconnected);
                }
                nodes.push(n_row);
                in_messages = new_in;
                prev_id = Some(n_id);
                continue;
            }
            final_text = Some(turn.text());
            final_node_id = Some(a_id);
            break;
        }

        // A tool round: the C node (role `tool_use`), persisted as its own unit.
        let c_id = uuid::Uuid::new_v4().to_string();
        let c_node = ChainNode {
            id: c_id.clone(),
            role: "tool_use".into(),
            content_type: "tool_use".into(),
            blocks: turn.blocks.clone(),
            stop_reason: None,
        };
        if round == 0 {
            let rid = format!("r_{c_id}");
            let (notice_node, nvariant) = persist_head(state, relay, &c_node, &rid, &first, conversation_id).await?;
            if relay.is_disconnected() {
                return Ok(RunOutcome::Disconnected);
            }
            if let Some(nn) = notice_node {
                nodes.push(nn);
            }
            branch_next_variant = nvariant;
            run_id = Some(rid);
            head_id = Some(c_id.clone());
            // persist_head already relayed the head; fetch the same committed
            // row for the chain (O7-enrich).
            nodes.push(fetch_relay_row(state, &c_id).await?);
        } else {
            let c_row =
                persist_internal(state, relay, &c_node, run_id.as_ref().unwrap(), prev_id.as_deref(), conversation_id)
                    .await?;
            if relay.is_disconnected() {
                return Ok(RunOutcome::Disconnected);
            }
            nodes.push(c_row);
        }
        // The assistant tool_use turn is replayed into the wire BEFORE the tools
        // run, so the staleness guard scans it (it is in `in_messages` when the
        // tools execute).
        in_messages.push(Message { role: MessageRole::Assistant, content: turn.blocks.clone() });

        // D6 continuation split (mirrors `continue_advance`): a round carrying
        // only continuation tool_uses pauses at the C (a resumable leaf) instead
        // of executing the continuation tool — its answer arrives on a later
        // `continue`. A mixed round executes the non-continuation tools (D8 unit
        // 2), persists the R, then pauses on the still-pending continuation. An
        // all-non-continuation round runs the tools and advances to the next
        // round (unchanged).
        let uses_noncont: Vec<(String, String, serde_json::Value)> =
            uses.iter().filter(|(_, n, _)| !cont_names.contains(n)).cloned().collect();
        let uses_cont: Vec<(String, String, serde_json::Value)> =
            uses.iter().filter(|(_, n, _)| cont_names.contains(n)).cloned().collect();

        if !uses_noncont.is_empty() {
            // D8 unit 2: execute the non-continuation tools IN a transaction,
            // persist their R node in the SAME transaction (side effects + R
            // commit atomically), commit, and relay the R node. The
            // continuation tools are NOT executed — they are answered on a later
            // `continue`.
            let mut tx = state.db.begin().await?;
            let result_blocks =
                execute_tools_round(state, &mut tx, &uses_noncont, &in_messages, conversation_id, &resolved_specs)
                    .await?;
            let r_id = uuid::Uuid::new_v4().to_string();
            let r_node = ChainNode {
                id: r_id.clone(),
                role: "tool_result".into(),
                content_type: "tool_result".into(),
                blocks: result_blocks.clone(),
                stop_reason: None,
            };
            insert_node(&mut tx, conversation_id, &r_node, Some(&c_id), 0, run_id.as_ref().unwrap()).await?;
            tx.commit().await.map_err(AppError::DatabaseError)?;
            let r_row = fetch_relay_row(state, &r_id).await?;
            relay.send_message(&r_row);
            if relay.is_disconnected() {
                return Ok(RunOutcome::Disconnected);
            }
            nodes.push(r_row);
            in_messages.push(Message { role: MessageRole::User, content: result_blocks });
            prev_id = Some(r_id);
        }

        if !uses_cont.is_empty() {
            // All-continuation (or mixed) round: the continuation tool_use is
            // still pending — pause at the run's leaf (the C, or the R after a
            // mixed round). The C is already persisted (a real, visible,
            // childless node); `nodes` ends at the leaf. `run_id` and
            // `branch_next_variant` were set when the head was persisted.
            return Ok(RunOutcome::Paused {
                run_id: run_id.clone().unwrap(),
                nodes: nodes.clone(),
                branch_next_variant,
            });
        }
        // All non-continuation: advance to the next round.
    }

    // A loop that never produced a final text (hit MAX_ROUNDS) is an error —
    // no silent fallback. The committed C/R units survive (per-unit
    // persistence); the run task relays the error.
    let (final_text, final_node_id, run_id) = match (final_text, head_id, final_node_id, run_id) {
        (Some(t), Some(_), Some(f), Some(r)) => (t, f, r),
        _ => {
            return Err(AppError::InternalError(anyhow::anyhow!(
                "tool loop exceeded {MAX_ROUNDS} rounds without a final text reply"
            )))
        }
    };

    Ok(RunOutcome::Completed(RunResult { final_text, run_id, final_node_id, nodes, branch_next_variant }))
}

// ---------------------------------------------------------------------------
// The continue advance driver (plan 0099 inc 2, D4 / D5 / D6 / D8 / O6).
// ---------------------------------------------------------------------------

/// The continue resume context (plan 0099 D4 / D5 / O6): the run's current leaf
/// (its phase, D4) plus the caller-validated initial step. The advance driver
/// does the leaf's next step (persist an answer, or execute pending
/// non-continuation tools), then the advance loop (LLM rounds) until a
/// terminal A or a continuation pause.
pub struct ContinueResume {
    /// The run's id: `None` for a childless-U start (minted from the first
    /// round's head, `'r_' || head id`); `Some` for an existing run (unchanged,
    /// D5 — never re-minted).
    pub run_id: Option<String>,
    /// The run's current leaf node id (its phase, D4): a childless U, a C, or
    /// an R. A terminal A is rejected by the caller.
    pub leaf_id: String,
    /// The parent C's id (the C whose tool_uses define `pending`): the leaf
    /// itself when the leaf is a C; the R's parent when the leaf is an R.
    /// `None` for a childless U.
    pub c_id: Option<String>,
    /// The leaf's R node's id (to UPDATE): `Some` when the leaf is an R; `None`
    /// when the leaf is a C (the R is CREATED) or a U.
    pub r_id: Option<String>,
    /// The pending tool_uses — the parent C's tool_uses minus the R's results,
    /// by tool_use_id, in the C's order. Empty for a childless U (no C) and for
    /// an R whose results are complete.
    pub pending: Vec<(String, String, serde_json::Value)>,
    /// The continuation answer (a `tool_result` block) when the leaf is a pure
    /// continuation pause (the caller validated its presence + tool_use_id
    /// match). `None` otherwise.
    pub answer: Option<ContentBlock>,
    /// The leaf's `stop_reason` (plan 0099 D13): `Some("max_tokens")` when the
    /// leaf is a truncated A (the run stopped at the auto-continue cap) and is
    /// resumable by an explicit `continue`; `None` for every other leaf phase
    /// (a childless U, a C, an R — those carry `NULL` stop_reason by the
    /// schema's role-based CHECK). The advance driver's pending-empty branch
    /// uses this to decide whether to re-inject the truncation notice before
    /// re-invoking the LLM.
    pub leaf_stop_reason: Option<String>,
}

/// The outcome of a continue: it reached a terminal A (completed), paused at a
/// new continuation point (chained, still resumable), or the client
/// disconnected mid-advance (the committed units survive, D3).
pub enum ContinueOutcome {
    Completed(ContinueResult),
    /// Paused at a new continuation point: the run is resumable, not complete.
    /// `run_id` is the run's (unchanged or newly-minted) id; `nodes` is this
    /// continue's new tail in tree order (its last element is the pause leaf —
    /// a C with a pending continuation tool_use, or an R whose pending set is
    /// exactly a continuation tool_use).
    Paused {
        run_id: String,
        nodes: Vec<ApiConversationMessage>,
    },
    Disconnected,
}

/// Metadata the caller needs to build the continue completion response (D2):
/// the run's id (unchanged, D5), the final text, and the newly-persisted nodes
/// (tree order, this continue's tail). The final leaf node is the tail's last
/// node.
pub struct ContinueResult {
    pub final_text: String,
    pub run_id: String,
    /// The newly-persisted nodes in tree order — this continue's tail (the
    /// created/updated R from the initial step, then each C/R/A the advance
    /// produced).
    pub nodes: Vec<ApiConversationMessage>,
}

/// Build the LLM input from the DB path to `leaf_id`: walk up to the root,
/// fetch the history, shape it (drop tool nodes when no tools are offered —
/// request shaping only, the DB tree is untouched), and build the message
/// array (system prompt + user background + history). Rebuilding from the DB
/// path after each committed unit is what makes the run restart-safe (D3 / D10).
async fn build_llm_input(state: &Arc<AppState>, leaf_id: &str, resolved_specs: &[ToolSpec]) -> AppResult<Vec<Message>> {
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
async fn inject_truncation_notice(
    state: &Arc<AppState>,
    relay: &RunRelay,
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

/// Persist the run's HEAD for a continue start (the run's first round): the
/// head (C or A) hangs off the start leaf at variant 1 — a childless U (form B
/// off a U), or the chat-flow notice under such a U (form B off a `[U, N]`
/// user run — the chat-flow shape `U -> N -> head`). When the parent is a U,
/// the U's stored bvcv is repointed to 1 (the U now has a child, so it is
/// keyed — plan 0050's dense contract); a non-U parent (the notice) keeps its
/// stored bvcv of 0 (dense contract: non-U rows store 0). The head's id mints
/// the run_id (`'r_' || head id`, D5). After the commit, the PERSISTED head row
/// (the load shape, plan 0099 inc 4 O7-enrich) is fetched and relayed. Returns
/// the persisted head row and the minted run_id.
async fn persist_head_continue(
    state: &Arc<AppState>,
    relay: &RunRelay,
    conversation_id: &str,
    head: &ChainNode,
    parent_id: &str,
) -> AppResult<(ApiConversationMessage, String)> {
    let run_id = format!("r_{}", head.id);
    let mut tx = state.db.begin().await?;
    insert_node(&mut tx, conversation_id, head, Some(parent_id), 1, &run_id).await?;
    // Repoint the parent's stored bvcv to 1 — only when the parent is a
    // branching-point node (the dense contract: non-branching-point rows,
    // including a chat-flow / staleness notice, store 0). A U node always
    // qualifies; a synthetic node qualifies iff it is a user-run-member N
    // (run_id = 'r_' || <grandparent>.id, grandparent a U node) — plan 0102
    // DD3, the branch point moved from U to N.
    let parent_row = sqlx::query!(
        "SELECT role, run_id, parent_message_id FROM conversation_messages WHERE id = ? AND conversation_id = ?",
        parent_id,
        conversation_id
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;
    let is_branch_point = match parent_row.role.as_str() {
        "user" => true,
        "synthetic" => match (&parent_row.run_id, &parent_row.parent_message_id) {
            (Some(rid), Some(pid)) => {
                let grandparent_role: String = sqlx::query_scalar!(
                    "SELECT role FROM conversation_messages WHERE id = ? AND conversation_id = ?",
                    pid,
                    conversation_id
                )
                .fetch_one(&mut *tx)
                .await
                .map_err(AppError::DatabaseError)?;
                grandparent_role == "user" && rid == &format!("r_{}", pid)
            }
            _ => false,
        },
        _ => false,
    };
    if is_branch_point {
        sqlx::query!(
            "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ? AND conversation_id = ?",
            1,
            parent_id,
            conversation_id
        )
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;
    }
    tx.commit().await.map_err(AppError::DatabaseError)?;
    let row = fetch_relay_row(state, &head.id).await?;
    relay.send_message(&row);
    Ok((row, run_id))
}

/// The parent C's tool_uses (`(id, name, input)`, in the C's order) plus the
/// existing R's results (by `tool_use_id`), fetched from the DB BEFORE the D8
/// unit-2 transaction opens. The reads are of committed rows; keeping them out
/// of the write tx avoids a read-while-write on rollback-journal SQLite.
/// `existing_r_id` is the R to merge from (`None` when the R is being created —
/// the leaf was a C, so there is no prior R).
async fn fetch_r_source(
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
fn merge_r_blocks(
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
fn pending_after_r(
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
async fn persist_r_in_tx(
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

/// The continue advance driver (plan 0099 D4 / D5 / D6 / D8 / O6). Advances an
/// EXISTING run at its leaf (the run's phase, D4): it does the leaf's next step
/// — persist a continuation answer, or execute the pending non-continuation
/// tools (D8 unit 2) — then the advance loop (LLM rounds) until the run reaches
/// a terminal A or a continuation pause. Each unit is committed before its
/// relay (D8), so a client disconnect halts the run at the next unit boundary
/// with all prior units intact (D3), and a mid-advance death just leaves a new
/// resumable leaf (D4).
pub async fn continue_advance(
    state: &Arc<AppState>,
    relay: &RunRelay,
    resume: ContinueResume,
    model_id: String,
    resolved_specs: Vec<ToolSpec>,
    generate_reasoning: bool,
    conversation_id: &str,
) -> AppResult<ContinueOutcome> {
    // The continuation tool names (D6 registry): the run may legally end on
    // their pending tool_use.
    let cont_names: HashSet<String> = resolved_specs.iter().filter(|s| s.continues).map(|s| s.name.clone()).collect();

    // The calibration-recording tool names (plan 0048 D3 registry): when the
    // answer branch processes one of these tools' tool_result, a
    // `calibration_questions` row is recorded (question from the answered
    // tool_use, answer from the tool_result verbatim). Mirrors the `cont_names`
    // registry read — the continue path keys on the flag, never the tool name.
    let recording_names: HashSet<String> =
        resolved_specs.iter().filter(|s| s.records_calibration).map(|s| s.name.clone()).collect();

    let mut run_id = resume.run_id.clone();
    let mut nodes: Vec<ApiConversationMessage> = Vec::new();
    // D13 auto-continue budget (see MAX_AUTO_CONTINUE_TURNS): how many
    // token-limit continuations this logical turn has already consumed.
    let mut auto_continue_used: usize = 0;

    // --- The leaf's next step (D4). ---
    // Determine the advance loop's starting parent and input. A start leaf
    // (empty pending, no C — a childless U, or a chat-flow notice under such a
    // U, the `[U, N]` user-run unit) starts the run: the first round produces
    // the head (minting the run_id) under the start leaf. A C/R leaf first
    // resolves its pending tool_uses.
    let (mut current_parent, mut in_messages) = if resume.pending.is_empty() {
        // No pending: the leaf is a start leaf (run never started — a childless
        // U or a chat-flow notice under one), an R whose
        // results are complete (interrupted between rounds), or a truncated A
        // (plan 0099 D13 — the run stopped at the auto-continue cap). Next
        // step is an LLM round; for a truncated A we re-inject the truncation
        // notice first (the explicit-continue path mirrors auto-continue — the
        // notice is the run's resume point, same shape in both). A truncation
        // is any token-limit stop reason (`max_tokens`/`length` → MaxTokens),
        // decided via the canonical enum, never a hardcoded raw value.
        let is_max_tokens = match resume.leaf_stop_reason.as_deref() {
            Some(raw) => matches!(StopReason::from_raw(raw)?, StopReason::MaxTokens),
            None => false,
        };
        if is_max_tokens {
            // A truncated A: re-inject the shared truncation notice as a fresh
            // run-member under the A (same run_id), then rebuild the input from
            // the path through the notice. The notice is this continue's first
            // persisted node (its own atomicity unit, D3).
            let run_id_str = run_id.clone().ok_or_else(|| {
                AppError::InternalError(anyhow::anyhow!(
                    "continue: a truncated-A leaf {} has no run_id (corruption)",
                    resume.leaf_id
                ))
            })?;
            let (n_row, n_id, new_in) =
                inject_truncation_notice(state, relay, conversation_id, &run_id_str, &resume.leaf_id, &resolved_specs)
                    .await?;
            if relay.is_disconnected() {
                return Ok(ContinueOutcome::Disconnected);
            }
            nodes.push(n_row);
            (n_id, new_in)
        } else {
            (resume.leaf_id.clone(), build_llm_input(state, &resume.leaf_id, &resolved_specs).await?)
        }
    } else if let Some(answer) = resume.answer.clone() {
        // Pure continuation pause: the pending set is exactly the
        // continuation tool_use(s), and the caller validated the answer.
        // Persist it to the R (CREATE if the leaf is a C, UPDATE if an R),
        // then advance — or pause again if this answer left other
        // continuation tool_uses still pending (a chained pause).
        let c_id = resume.c_id.clone().ok_or_else(|| {
            AppError::InternalError(anyhow::anyhow!(
                "continue: a pending leaf {} has no parent C (corruption)",
                resume.leaf_id
            ))
        })?;
        let run_id_str = run_id.as_deref().ok_or_else(|| {
            AppError::InternalError(anyhow::anyhow!(
                "continue: a pending leaf {} has no run_id (corruption)",
                resume.leaf_id
            ))
        })?;
        // Read the C's tool_uses and the existing R's results BEFORE opening
        // the write transaction (rollback-journal mode: a writer blocks
        // readers).
        let (c_uses, existing) = fetch_r_source(state, &c_id, resume.r_id.as_deref()).await?;
        let r_blocks = merge_r_blocks(&c_uses, existing, std::slice::from_ref(&answer));
        // The answered tool_use and its answer content (the tool_result that
        // resumes the pause). A non-tool_result answer here is corruption — a
        // loud error, never a silent default.
        let (answered_tu_id, answered_content) = match &answer {
            ContentBlock::ToolResult { tool_use_id, content, .. } => (tool_use_id.clone(), content.clone()),
            other => {
                return Err(AppError::InternalError(anyhow::anyhow!(
                    "continue: the continuation answer must be a tool_result block, got {other:?} (corruption)"
                )))
            }
        };
        let mut tx = state.db.begin().await?;
        let r_id =
            persist_r_in_tx(&mut tx, conversation_id, &c_id, resume.r_id.as_deref(), &r_blocks, run_id_str).await?;
        // Record-on-answer (plan 0048 D3): if the answered tool is a
        // calibration-recording continuation tool, insert its Q&A row in the
        // SAME transaction (atomic with the R persist — a failure here rolls
        // the R back too, so the transcript and the library never diverge).
        // The question comes from the answered tool_use's `question` input; the
        // answer is the tool_result content verbatim (D10 — the DB stays
        // wire-format, so a skip stores the skip signal `[skipped]` exactly as
        // sent). One row per answered tool_use: `compute_pending` excludes
        // already-answered ids, so a re-`continue` of the same id 400s before
        // reaching here — no duplicate rows on re-processing.
        if let Some((_, answered_name, answered_input)) = c_uses.iter().find(|(id, _, _)| id == &answered_tu_id) {
            if recording_names.contains(answered_name) {
                let question = answered_input.get("question").and_then(|v| v.as_str()).ok_or_else(|| {
                    AppError::InternalError(anyhow::anyhow!(
                        "continue: calibration tool {answered_name} (tool_use {answered_tu_id}) has no string `question` in its input (corruption); input = {answered_input}"
                    ))
                })?;
                let q_id = uuid::Uuid::new_v4().to_string();
                sqlx::query!(
                    "INSERT INTO calibration_questions (id, question, answer) VALUES (?, ?, ?)",
                    q_id,
                    question,
                    answered_content
                )
                .execute(&mut *tx)
                .await
                .map_err(AppError::DatabaseError)?;
            }
        }
        tx.commit().await.map_err(AppError::DatabaseError)?;
        let r_row = fetch_relay_row(state, &r_id).await?;
        relay.send_message(&r_row);
        if relay.is_disconnected() {
            return Ok(ContinueOutcome::Disconnected);
        }
        nodes.push(r_row);
        if !pending_after_r(&c_uses, &r_blocks).is_empty() {
            // Chained pause: this answer left other continuation tool_uses
            // still pending — pause at the (now more-complete) R.
            return Ok(ContinueOutcome::Paused { run_id: run_id_str.to_string(), nodes: nodes.clone() });
        }
        (r_id.clone(), build_llm_input(state, &r_id, &resolved_specs).await?)
    } else {
        // No answer: the pending set is mixed (continuation + non-continuation)
        // or all non-continuation — execute the non-continuation tools (D8
        // unit 2), persist their R, then pause if a continuation remains (the
        // D4 mixed-turn nail-down) or advance.
        let c_id = resume.c_id.clone().ok_or_else(|| {
            AppError::InternalError(anyhow::anyhow!(
                "continue: a pending leaf {} has no parent C (corruption)",
                resume.leaf_id
            ))
        })?;
        let run_id_str = run_id.as_deref().ok_or_else(|| {
            AppError::InternalError(anyhow::anyhow!(
                "continue: a pending leaf {} has no run_id (corruption)",
                resume.leaf_id
            ))
        })?;
        let pending_noncont: Vec<(String, String, serde_json::Value)> =
            resume.pending.iter().filter(|(_, n, _)| !cont_names.contains(n)).cloned().collect();
        let pending_cont: Vec<(String, String, serde_json::Value)> =
            resume.pending.iter().filter(|(_, n, _)| cont_names.contains(n)).cloned().collect();
        if pending_noncont.is_empty() {
            // The pending set is continuation-only, but no answer was supplied —
            // the caller's answer-required check should have rejected this. A
            // loud invariant violation, not a silent pause.
            return Err(AppError::InternalError(anyhow::anyhow!(
                "continue: leaf {} is a pure continuation pause but the request carried no answer (corruption)",
                resume.leaf_id
            )));
        }
        // Read the C's tool_uses and the existing R's results BEFORE opening
        // the write transaction (rollback-journal mode: a writer blocks
        // readers).
        let (c_uses, existing) = fetch_r_source(state, &c_id, resume.r_id.as_deref()).await?;
        // The staleness guard's scan input: the path to the C (which includes
        // the C's assistant turn that asked for these calls).
        let scan_input = build_llm_input(state, &c_id, &resolved_specs).await?;
        let mut tx = state.db.begin().await?;
        let new_results =
            execute_tools_round(state, &mut tx, &pending_noncont, &scan_input, conversation_id, &resolved_specs)
                .await?;
        let r_blocks = merge_r_blocks(&c_uses, existing, &new_results);
        let r_id =
            persist_r_in_tx(&mut tx, conversation_id, &c_id, resume.r_id.as_deref(), &r_blocks, run_id_str).await?;
        tx.commit().await.map_err(AppError::DatabaseError)?;
        let r_row = fetch_relay_row(state, &r_id).await?;
        relay.send_message(&r_row);
        if relay.is_disconnected() {
            return Ok(ContinueOutcome::Disconnected);
        }
        nodes.push(r_row);
        if !pending_cont.is_empty() {
            // Mixed turn: the non-continuation tools are done, the
            // continuation tool_use is still pending — pause (D4 nail-down).
            return Ok(ContinueOutcome::Paused { run_id: run_id_str.to_string(), nodes: nodes.clone() });
        }
        (r_id.clone(), build_llm_input(state, &r_id, &resolved_specs).await?)
    };

    // --- D10: re-evaluate staleness at the resume point. ---
    // A resume (a run_id is present) re-scans the visible path for a NEW
    // divergence since the last notice on it. The scan is idempotent per
    // revision: a fact already noticed at this revision is NOT re-emitted
    // (the prior notice's `notified:<rev>` stamp keeps a re-scan of the same
    // revision quiet), and a new divergence — the revision bumped again during
    // the pause — gets a NEW notice node at the resume point. The tree is
    // append-only: no fusing, no deleting; the resumed context is rebuilt from
    // the DB path (which carries the old notice). The new notice is a RUN
    // MEMBER (same run_id, plan 0099 D10 lean — the in-run case mirrors the
    // branch-flow run-member notice): it hangs under the leaf (`current_parent`)
    // at variant 0 (a non-U node → bvcv 0), and the advance loop's first node
    // hangs under it. Wire-valid: at the resume LLM call the notice is the LAST
    // wire entry (the next A/C is being generated, not yet a node) — the same
    // shape as the chat-flow notice (user → system → generation). A start
    // (run_id None — a childless U or a `[U, N]` user-run unit) is not a
    // resume: its notice is the chat-flow unit-0 notice, so it is skipped here.
    if let Some(run_id_str) = run_id.as_deref() {
        let path = tree::walk_up_to_root(&state.db, &current_parent).await?;
        let history = fetch_history(state, &path).await?;
        if let Some(nb) = crate::staleness::compute_notice(state, &history).await? {
            let n_id = uuid::Uuid::new_v4().to_string();
            let n_node = ChainNode {
                id: n_id.clone(),
                role: "synthetic".into(),
                content_type: "text".into(),
                blocks: nb,
                stop_reason: None,
            };
            // The notice is its own atomicity unit (per-unit persistence): one
            // tx, committed before its relay, so a disconnect after it leaves it
            // intact (D3).
            let mut tx = state.db.begin().await?;
            insert_node(&mut tx, conversation_id, &n_node, Some(&current_parent), 0, run_id_str).await?;
            tx.commit().await.map_err(AppError::DatabaseError)?;
            let n_row = fetch_relay_row(state, &n_id).await?;
            relay.send_message(&n_row);
            if relay.is_disconnected() {
                return Ok(ContinueOutcome::Disconnected);
            }
            nodes.push(n_row);
            // The advance loop's first node now hangs under the notice, and the
            // resumed LLM context is rebuilt from the path through it.
            current_parent = n_id;
            in_messages = build_llm_input(state, &current_parent, &resolved_specs).await?;
        }
    }

    // --- The advance loop: LLM rounds until a terminal A or a pause. ---
    // `run_id` is `None` only for a childless-U start: the first node produced
    // here is the run's head (variant 1 under the U, minting the run_id). Every
    // later node is run-internal (variant 0 under its parent).
    const MAX_ROUNDS: usize = 10;
    for _round in 0..MAX_ROUNDS {
        if relay.is_disconnected() {
            return Ok(ContinueOutcome::Disconnected);
        }
        let turn = call_llm(
            &state.client,
            LlmCallParams {
                provider_type: state.provider_type,
                api_key: &state.api_key,
                base_url: &state.api_url,
                model: &model_id,
                messages: &in_messages,
                tools: &resolved_specs,
                generate_reasoning,
            },
        )
        .await?;

        let uses: Vec<(String, String, serde_json::Value)> = turn
            .blocks
            .iter()
            .filter_map(|b| match b {
                ContentBlock::ToolUse { id, name, input } => Some((id.clone(), name.clone(), input.clone())),
                _ => None,
            })
            .collect();

        if uses.is_empty() {
            // No tool calls: a final A node (the run's head on a
            // continue-from-U start, run-internal otherwise). The turn's RAW
            // provider stop reason is persisted verbatim (plan 0099 D13): a
            // `max_tokens` reason marks a truncated (resumable) turn; every
            // other reason is terminal.
            let stop_reason = turn.stop_reason.clone();
            let a_id = uuid::Uuid::new_v4().to_string();
            let node = ChainNode {
                id: a_id.clone(),
                role: "assistant".into(),
                content_type: "text".into(),
                blocks: turn.blocks.clone(),
                stop_reason: stop_reason.clone(),
            };
            let (a_node, rid) = if run_id.is_none() {
                // The run's head (a continue-from-U start): variant 1 under the
                // U, minting the run_id.
                persist_head_continue(state, relay, conversation_id, &node, &current_parent).await?
            } else {
                let row = persist_internal(
                    state,
                    relay,
                    &node,
                    run_id.as_deref().unwrap(),
                    Some(&current_parent),
                    conversation_id,
                )
                .await?;
                (row, run_id.clone().unwrap())
            };
            if relay.is_disconnected() {
                return Ok(ContinueOutcome::Disconnected);
            }
            nodes.push(a_node.clone());
            // Plan 0099 D13 auto-continue: a `max_tokens` turn was truncated
            // (thinking-only or thinking+partial-text, never a `tool_use` —
            // tool_use is atomic and the budget dies in the thinking phase).
            // If the auto-continue budget has not been exhausted, inject a
            // synthetic truncation notice (a run-member at the resume point,
            // same run) and re-invoke the LLM in the same run (a fresh A node)
            // — looping, since the re-invoked turn may itself truncate. At the
            // cap the run STOPS at the truncated A leaf (a resumable state —
            // advanced by a later explicit `continue`, which is NOT bounded by
            // this cap), not a terminal A.
            let truncated = match stop_reason.as_deref() {
                Some(raw) => matches!(StopReason::from_raw(raw)?, StopReason::MaxTokens),
                None => {
                    // A provider that omits the stop reason on an assistant
                    // turn: the role-based CHECK would reject the row, so this
                    // is unreachable in practice — surface it loudly, no
                    // fallback.
                    return Err(AppError::InternalError(anyhow::anyhow!(
                        "assistant turn {a_id} carried no provider stop reason (corruption)"
                    )));
                }
            };
            if truncated && auto_continue_used < MAX_AUTO_CONTINUE_TURNS {
                auto_continue_used += 1;
                let (n_row, n_id, new_in) =
                    inject_truncation_notice(state, relay, conversation_id, &rid, &a_id, &resolved_specs).await?;
                if relay.is_disconnected() {
                    return Ok(ContinueOutcome::Disconnected);
                }
                nodes.push(n_row);
                in_messages = new_in;
                current_parent = n_id;
                continue;
            }
            return Ok(ContinueOutcome::Completed(ContinueResult { final_text: turn.text(), run_id: rid, nodes }));
        }

        // A tool round: the C node (role `tool_use`).
        let c_id = uuid::Uuid::new_v4().to_string();
        let c_node = ChainNode {
            id: c_id.clone(),
            role: "tool_use".into(),
            content_type: "tool_use".into(),
            blocks: turn.blocks.clone(),
            stop_reason: None,
        };
        let c_node_msg = if run_id.is_none() {
            let (n, r) = persist_head_continue(state, relay, conversation_id, &c_node, &current_parent).await?;
            run_id = Some(r);
            n
        } else {
            persist_internal(state, relay, &c_node, run_id.as_deref().unwrap(), Some(&current_parent), conversation_id)
                .await?
        };
        if relay.is_disconnected() {
            return Ok(ContinueOutcome::Disconnected);
        }
        nodes.push(c_node_msg.clone());

        // Split the C's tool_uses into continuation and non-continuation.
        let uses_noncont: Vec<(String, String, serde_json::Value)> =
            uses.iter().filter(|(_, n, _)| !cont_names.contains(n)).cloned().collect();
        let uses_cont: Vec<(String, String, serde_json::Value)> =
            uses.iter().filter(|(_, n, _)| cont_names.contains(n)).cloned().collect();

        if uses_noncont.is_empty() {
            // All continuation tool_uses: pause at the C (no R yet — the answer
            // arrives on the next continue). `run_id` is set (the C was just
            // persisted, minting it when it was the head).
            return Ok(ContinueOutcome::Paused { run_id: run_id.clone().unwrap(), nodes: nodes.clone() });
        }

        // Read the C's tool_uses BEFORE opening the write transaction
        // (rollback-journal mode: a writer blocks readers). There is no R yet
        // — this C was just persisted — so `existing` is empty.
        let (c_uses, existing) = fetch_r_source(state, &c_id, None).await?;
        // Execute the non-continuation tools (D8 unit 2): the C's assistant turn
        // is the staleness guard's scan input.
        let scan_input = build_llm_input(state, &c_id, &resolved_specs).await?;
        let mut tx = state.db.begin().await?;
        let new_results =
            execute_tools_round(state, &mut tx, &uses_noncont, &scan_input, conversation_id, &resolved_specs).await?;
        let r_blocks = merge_r_blocks(&c_uses, existing, &new_results);
        let r_id =
            persist_r_in_tx(&mut tx, conversation_id, &c_id, None, &r_blocks, run_id.as_deref().unwrap()).await?;
        tx.commit().await.map_err(AppError::DatabaseError)?;
        let r_row = fetch_relay_row(state, &r_id).await?;
        relay.send_message(&r_row);
        if relay.is_disconnected() {
            return Ok(ContinueOutcome::Disconnected);
        }
        nodes.push(r_row);
        if !uses_cont.is_empty() {
            // Mixed turn: non-continuation tools done, continuation pending —
            // pause (D4 nail-down).
            return Ok(ContinueOutcome::Paused { run_id: run_id.clone().unwrap(), nodes: nodes.clone() });
        }
        // All non-continuation: advance to the next round.
        current_parent = r_id;
        in_messages = build_llm_input(state, &current_parent, &resolved_specs).await?;
    }

    Err(AppError::InternalError(anyhow::anyhow!(
        "continue advance exceeded {MAX_ROUNDS} rounds without a terminal reply"
    )))
}
