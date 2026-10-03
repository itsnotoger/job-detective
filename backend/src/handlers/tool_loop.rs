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

use crate::content::encode_content;
use crate::content::ContentBlock;
use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::handlers::relay::RunRelay;
use crate::llm::{call_llm, LlmCallParams, Message, MessageRole};
use crate::models::{ChainNode, MessageNode};
use crate::tools::{execute_tool, ToolSpec};
use sqlx::sqlite::SqliteConnection;
use std::collections::HashMap;
use std::sync::Arc;

/// Where the run's HEAD (first C or A node, round 0) hangs. Chat and branch
/// differ only here: chat's U node (and chat-flow notice) were already
/// persisted by the caller's unit 0, so the head is a plain run-internal
/// child of that node; branch creates a fresh sibling under the run's
/// pre-existing U node, doing the `max_variant` select, the optional branch
/// notice (a run member), and the U-node bvcv repoint inside the head's own
/// transaction.
pub enum FirstNodePlacement {
    /// Chat: the head hangs off the unit-0 node (the U node, or the chat-flow
    /// staleness/kind notice) at variant 1. No bvcv change (the caller's unit 0
    /// already repointed U → 1). `head_parent` is that node's id.
    Chat { head_parent: String },
    /// Branch: the head is a new sibling under the run's pre-existing U node.
    /// The head's transaction does: `SELECT MAX(variant)` under `u_id` →
    /// `next_variant`; persist the branch-flow staleness notice (if any) as a
    /// run MEMBER at `next_variant` (plan 0078 B/F4); insert the head (variant
    /// 1 under the notice, else `next_variant` directly under U); repoint the
    /// U node's bvcv to `next_variant` over the complete post-op map `bvcv`.
    Branch { u_id: String, notice: Option<Vec<ContentBlock>>, bvcv: HashMap<String, i64> },
}

/// The outcome of a run: it completed (carrying the metadata the caller needs
/// to build the completion response) or the client disconnected mid-run (the
/// committed units survive; there is no completion to report).
pub enum RunOutcome {
    Completed(RunResult),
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
    pub nodes: Vec<MessageNode>,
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

fn to_message_node(node: &ChainNode) -> MessageNode {
    MessageNode {
        id: node.id.clone(),
        role: node.role.clone(),
        content_type: node.content_type.clone(),
        content: node.blocks.clone(),
    }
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
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, branch_viewed_child_variant)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, 0)",
        node.id,
        conversation_id,
        node.role,
        content,
        node.content_type,
        parent,
        variant,
        run_id,
    )
    .execute(tx)
    .await
    .map_err(AppError::DatabaseError)?;
    Ok(())
}

/// Persist the run's HEAD node (round 0) in its own transaction, commit, and
/// relay it (and, for a branch, the branch-flow notice first). Returns the
/// branch notice node (if persisted) and the U node's post-op variant
/// (branch only). The head is the run's first node, so its id defines the
/// run_id (passed in as `'r_' || head id`).
async fn persist_head(
    state: &Arc<AppState>,
    relay: &RunRelay,
    head: &ChainNode,
    run_id: &str,
    first: &FirstNodePlacement,
    conversation_id: &str,
) -> AppResult<(Option<MessageNode>, Option<i64>)> {
    let mut tx = state.db.begin().await?;

    let (notice_node, head_parent, head_variant, branch_next_variant) = match first {
        FirstNodePlacement::Chat { head_parent } => (None, head_parent.clone(), 1, None),
        FirstNodePlacement::Branch { u_id, notice, bvcv } => {
            let max_variant: i64 = sqlx::query_scalar!(
                "SELECT COALESCE(MAX(variant), 0) FROM conversation_messages WHERE parent_message_id = ?",
                u_id
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(AppError::DatabaseError)?;
            let next_variant = max_variant + 1;

            let mut notice_node: Option<MessageNode> = None;
            let (head_parent, head_variant) = if let Some(nb) = notice {
                // The branch-flow notice is a run MEMBER (plan 0078 F4): it
                // carries the new run's run_id and sits at `next_variant`
                // under the U node; the head hangs off it at variant 1.
                let nid = uuid::Uuid::new_v4().to_string();
                let nnode = ChainNode {
                    id: nid.clone(),
                    role: "synthetic".into(),
                    content_type: "text".into(),
                    blocks: nb.clone(),
                };
                insert_node(&mut tx, conversation_id, &nnode, Some(u_id), next_variant, run_id).await?;
                notice_node = Some(to_message_node(&nnode));
                (nid, 1)
            } else {
                // Quiet branch: the head hangs directly under the U node at
                // `next_variant`.
                (u_id.clone(), next_variant)
            };

            // Repoint the U node's bvcv to the new branch's topmost child over
            // the complete post-op map (payload + U → next_variant).
            let mut post_op = bvcv.clone();
            post_op.insert(u_id.clone(), next_variant);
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
            (notice_node, head_parent, head_variant, Some(next_variant))
        }
    };

    insert_node(&mut tx, conversation_id, head, Some(&head_parent), head_variant, run_id).await?;
    tx.commit().await.map_err(AppError::DatabaseError)?;

    if let Some(nn) = &notice_node {
        relay.send_message(nn);
    }
    relay.send_message(&to_message_node(head));
    Ok((notice_node, branch_next_variant))
}

/// Persist a run-INTERNAL node (round ≥ 1: a C or A node that is not the head)
/// in its own transaction, commit, and relay it. It hangs off `parent` (the
/// previous run node) at variant 0.
async fn persist_internal(
    state: &Arc<AppState>,
    relay: &RunRelay,
    node: &ChainNode,
    run_id: &str,
    parent: Option<&str>,
    conversation_id: &str,
) -> AppResult<()> {
    let mut tx = state.db.begin().await?;
    insert_node(&mut tx, conversation_id, node, parent, 0, run_id).await?;
    tx.commit().await.map_err(AppError::DatabaseError)?;
    relay.send_message(&to_message_node(node));
    Ok(())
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
    let generate_reasoning = input.generate_reasoning;
    let mut nodes: Vec<MessageNode> = Vec::new();
    let mut final_text: Option<String> = None;
    let mut run_id: Option<String> = None;
    let mut head_id: Option<String> = None;
    let mut final_node_id: Option<String> = None;
    let mut branch_next_variant: Option<i64> = None;
    let mut prev_id: Option<String> = None;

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
            // No tool calls: this turn is the final A node (the run's head on
            // round 0, a run-internal node otherwise). `turn.blocks` is the
            // turn's FULL block array (plan 0052) — a final turn may carry a
            // leading Reasoning block alongside the Text; the A node keeps it
            // verbatim, and `content_type` stays "text" (the kind
            // discriminator, not a description of block composition).
            let a_id = uuid::Uuid::new_v4().to_string();
            let node = ChainNode {
                id: a_id.clone(),
                role: "assistant".into(),
                content_type: "text".into(),
                blocks: turn.blocks.clone(),
            };
            if round == 0 {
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
            } else {
                persist_internal(state, relay, &node, run_id.as_ref().unwrap(), prev_id.as_deref(), conversation_id)
                    .await?;
                if relay.is_disconnected() {
                    return Ok(RunOutcome::Disconnected);
                }
            }
            nodes.push(to_message_node(&node));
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
        } else {
            persist_internal(state, relay, &c_node, run_id.as_ref().unwrap(), prev_id.as_deref(), conversation_id)
                .await?;
            if relay.is_disconnected() {
                return Ok(RunOutcome::Disconnected);
            }
        }
        nodes.push(to_message_node(&c_node));
        // The assistant tool_use turn is replayed into the wire BEFORE the tools
        // run, so the staleness guard scans it (it is in `in_messages` when the
        // tools execute).
        in_messages.push(Message { role: MessageRole::Assistant, content: turn.blocks.clone() });

        // D8 unit 2: execute the tools IN a transaction, persist their R node in
        // the SAME transaction (side effects + R commit atomically), commit, and
        // relay the R node.
        let mut tx = state.db.begin().await?;
        let result_blocks =
            execute_tools_round(state, &mut tx, &uses, &in_messages, conversation_id, &resolved_specs).await?;
        let r_id = uuid::Uuid::new_v4().to_string();
        let r_node = ChainNode {
            id: r_id.clone(),
            role: "tool_result".into(),
            content_type: "tool_result".into(),
            blocks: result_blocks.clone(),
        };
        insert_node(&mut tx, conversation_id, &r_node, Some(&c_id), 0, run_id.as_ref().unwrap()).await?;
        tx.commit().await.map_err(AppError::DatabaseError)?;
        relay.send_message(&to_message_node(&r_node));
        if relay.is_disconnected() {
            return Ok(RunOutcome::Disconnected);
        }
        nodes.push(to_message_node(&r_node));
        in_messages.push(Message { role: MessageRole::User, content: result_blocks });
        prev_id = Some(r_id);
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
