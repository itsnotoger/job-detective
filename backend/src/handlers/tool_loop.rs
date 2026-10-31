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
//! Stop (plan 0111 Inc 4, D5): the caller relays each node via [`GenRelay`]
//! (a seq-stamped broadcast fan-out — a client disconnect no longer halts the
//! run). A stop cancels the generation's token: an in-flight LLM call is
//! `select`ed against it (the partial response is discarded, nothing of the
//! aborted round is committed), and every unit boundary polls it (returning
//! [`RunOutcome::Stopped`]). Every already-committed unit survives; the run
//! ends at its current leaf (a resumable state).

use crate::content::ContentBlock;
use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::generation::GenRelay;
use crate::llm::{call_llm, LlmCallParams, Message, MessageRole, StopReason};
use crate::models::{ApiConversationMessage, ChainNode};
use crate::tools::ToolSpec;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

mod advance;
mod persist;
pub use self::advance::{continue_advance, ContinueOutcome, ContinueResume};
pub(crate) use self::persist::fetch_relay_row;
use self::persist::{execute_tools_round, inject_truncation_notice, insert_node, persist_head, persist_internal};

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
    /// DD3). Plan 0123 Inc 4 (Option B): the run's not-yet-answered node is
    /// persisted at RUN START (by the caller) as a PROVISIONAL node —
    /// `provisional_node_id` at variant `provisional_variant` under the
    /// branch point (quiet: the head slot itself, `provisional_node_id ==
    /// head_id`; stale: the branch-flow notice slot, a pre-generated notice
    /// id). The head's transaction PROMOTES that row: quiet — UPDATE the row
    /// (final content/stop_reason, clear the flag, the id is already the
    /// head's); stale — clear the flag on the notice row (its content and
    /// run_id are already final) and insert the head (variant 1 under the
    /// notice); then repoint the branch point's bvcv to
    /// `provisional_variant` over the complete post-op map `bvcv`. `head_id`
    /// is the pre-generated head id the promotion must land on.
    Branch {
        branch_point_id: String,
        notice: Option<Vec<ContentBlock>>,
        bvcv: HashMap<String, i64>,
        provisional_node_id: String,
        provisional_variant: i64,
        head_id: String,
    },
}

/// The outcome of a run: it completed (carrying the metadata the caller needs
/// to build the completion response) or it was stopped mid-run (plan 0111
/// Inc 4, D5 — the committed units survive; there is no completion to report).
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
    /// The run was stopped mid-flight (plan 0111 Inc 4, D5): the in-flight LLM
    /// round was aborted (nothing of it committed) and the run ends at its
    /// current leaf (a resumable state).
    Stopped,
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

/// The native tool-calling loop with per-unit persistence (plan 0099 inc 1).
///
/// Round 0 produces the run's HEAD (a C or A node) and persists it via
/// `first` (chat: child of the unit-0 node; branch: a new sibling under the
/// run's U node). Each tool round then persists the head/C in one unit and the
/// tools + R node in a second unit (D8). Each no-tool round is the final A.
/// Every unit is committed before its relay, so a stop (plan 0111 Inc 4, D5)
/// aborts the in-flight LLM round (mid-unit, via `select`) and halts the run
/// at the next unit boundary with all prior units intact.
///
/// `conversation_id` (plan 0045) identifies the conversation this run is being
/// grown into — forwarded to `execute_tool` so the application tools can
/// auto-link the conversation to the applications they touch.
pub async fn run_tool_loop(
    state: &Arc<AppState>,
    relay: &GenRelay,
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
        // Stopped at a prior unit boundary (D5): the committed units survive;
        // the caller sends the terminal stopped line.
        if relay.is_stopped() {
            return Ok(RunOutcome::Stopped);
        }

        // The in-flight LLM call is `select`ed against the generation's
        // cancellation token (D5): a stop mid-call aborts the round — the
        // partial response is discarded, nothing of the round is committed
        // (commits are post-unit), and the run ends at its current leaf.
        let turn = tokio::select! {
            res = call_llm(
                &state.client,
                LlmCallParams {
                    provider_type: state.provider_type,
                    api_key: &state.api_key,
                    base_url: &state.api_url,
                    model: model_id,
                    messages: &in_messages,
                    tools: &resolved_specs,
                    generate_reasoning,
                    started_relay: Some(relay),
                },
            ) => res?,
            _ = relay.token().cancelled() => return Ok(RunOutcome::Stopped),
        };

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
            // Plan 0123 Inc 4 (Option B): a branch run's head reuses the
            // PRE-GENERATED head id (persisted at run start as the provisional
            // node) — promotion lands on that row. A chat run (or any
            // round > 0) mints a fresh id.
            let a_id = if round == 0 {
                match &first {
                    FirstNodePlacement::Branch { head_id: h, .. } => h.clone(),
                    FirstNodePlacement::Chat { .. } => uuid::Uuid::new_v4().to_string(),
                }
            } else {
                uuid::Uuid::new_v4().to_string()
            };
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
                if relay.is_stopped() {
                    return Ok(RunOutcome::Stopped);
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
                if relay.is_stopped() {
                    return Ok(RunOutcome::Stopped);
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
                if relay.is_stopped() {
                    return Ok(RunOutcome::Stopped);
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
        // Plan 0123 Inc 4 (Option B): a branch run's head reuses the
        // PRE-GENERATED head id (persisted at run start as the provisional
        // node) — promotion lands on that row. A chat run (or any
        // round > 0) mints a fresh id.
        let c_id = if round == 0 {
            match &first {
                FirstNodePlacement::Branch { head_id: h, .. } => h.clone(),
                FirstNodePlacement::Chat { .. } => uuid::Uuid::new_v4().to_string(),
            }
        } else {
            uuid::Uuid::new_v4().to_string()
        };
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
            if relay.is_stopped() {
                return Ok(RunOutcome::Stopped);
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
            if relay.is_stopped() {
                return Ok(RunOutcome::Stopped);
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
            // Content commit: bump the conversation's markers in this
            // transaction (plan 0111 Inc 3, D4).
            crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
            // Node-level pair (plan 0124 Inc 1): the R node is a freshly
            // created node committing in this transaction, so bump it
            // alongside the conversation.
            crate::db::bump_node_revision(&mut tx, &r_id).await?;
            tx.commit().await.map_err(AppError::DatabaseError)?;
            let r_row = fetch_relay_row(state, &r_id).await?;
            relay.send_message(&r_row);
            if relay.is_stopped() {
                return Ok(RunOutcome::Stopped);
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
