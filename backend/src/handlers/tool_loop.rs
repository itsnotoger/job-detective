//! Failure transport: a tool-execution error — or a tool_use whose name is not
//! in the offered set — becomes a FAILED tool_result and the loop continues
//! (see [`execute_tools_round`]); an LLM (`call_llm`) error instead aborts the
//! run (returned as `Err`; the run task relays it).

use crate::content::ContentBlock;
use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::generation::GenRelay;
use crate::llm::{call_llm, BranchPoint, CacheTtl, LlmCallParams, Message, MessageRole, StopReason};
use crate::models::{ApiConversationMessage, ChainNode};
use crate::tools::ToolSpec;
use std::collections::HashSet;
use std::sync::Arc;

mod advance;
mod persist;
pub use self::advance::{continue_advance, ContinueOutcome, ContinueResume};
pub(crate) use self::persist::fetch_relay_row;
use self::persist::{execute_tools_round, inject_truncation_notice, insert_node, persist_head, persist_internal};

const MAX_AUTO_CONTINUE_TURNS: usize = 3;

pub enum FirstNodePlacement {
    Chat {
        head_parent: String,
    },
    /// Branch: the head is a new sibling under the run's pre-existing branch point
    /// (`branch_point_id`). `provisional_node_id` is the pre-generated not-yet-answered
    /// node (the head slot in the quiet case, the branch-flow notice slot in the stale
    /// case); the head's transaction promotes it. The branch point's stored bvcv is
    /// re-pointed to the new variant at RUN START (the provisional persist), and
    /// `persist_head` does NOT rewrite it — a mid-run client view flush is
    /// authoritative and survives the run's completion.
    Branch {
        branch_point_id: String,
        notice: Option<Vec<ContentBlock>>,
        provisional_node_id: String,
        provisional_variant: i64,
        head_id: String,
    },
}

pub enum RunOutcome {
    Completed(RunResult),
    Paused { run_id: String, nodes: Vec<ApiConversationMessage>, branch_viewed_variant: Option<i64> },
    Stopped,
}

pub struct RunResult {
    pub final_text: String,
    pub run_id: String,
    pub final_node_id: String,
    pub nodes: Vec<ApiConversationMessage>,
    pub branch_viewed_variant: Option<i64>,
}

pub struct RunInput {
    pub model_id: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSpec>,
    pub generate_reasoning: bool,
    /// Prompt-cache marker TTL setting (`off` = no cache fields anywhere).
    pub cache_ttl: CacheTtl,
    /// Branch points on the current path (user runs with ≥2 variant children);
    /// empty when no run qualifies.
    pub branch_points: Vec<BranchPoint>,
}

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
    let cont_names: HashSet<String> = resolved_specs.iter().filter(|s| s.continues).map(|s| s.name.clone()).collect();
    let generate_reasoning = input.generate_reasoning;
    let cache_ttl = input.cache_ttl;
    let branch_points = input.branch_points;
    let mut nodes: Vec<ApiConversationMessage> = Vec::new();
    let mut final_text: Option<String> = None;
    let mut run_id: Option<String> = None;
    let mut head_id: Option<String> = None;
    let mut final_node_id: Option<String> = None;
    let mut branch_viewed_variant: Option<i64> = None;
    let mut prev_id: Option<String> = None;
    let mut auto_continue_used: usize = 0;

    const MAX_ROUNDS: usize = 10;
    for round in 0..MAX_ROUNDS {
        if relay.is_stopped() {
            return Ok(RunOutcome::Stopped);
        }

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
                    cache_ttl,
                    branch_points: &branch_points,
                    started_relay: Some(relay),
                },
            ) => res?,
            _ = relay.token().cancelled() => return Ok(RunOutcome::Stopped),
        };

        let uses: Vec<(String, String, serde_json::Value)> = turn
            .blocks
            .iter()
            .filter_map(|b| match b {
                ContentBlock::ToolUse { id, name, input } => Some((id.clone(), name.clone(), input.clone())),
                _ => None,
            })
            .collect();

        if uses.is_empty() {
            let stop_reason = turn.stop_reason.clone();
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
                branch_viewed_variant = nvariant;
                run_id = Some(rid);
                head_id = Some(a_id.clone());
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

            // A truncated `max_tokens` turn is thinking-only or thinking+partial-text,
            // never a `tool_use` (tool_use is atomic; the budget dies in the thinking
            // phase). At the cap the run stops at the truncated A leaf (resumable).
            let truncated = match stop_reason.as_deref() {
                Some(raw) => matches!(StopReason::from_raw(raw)?, StopReason::MaxTokens),
                None => {
                    return Err(AppError::InternalError(anyhow::anyhow!(
                        "assistant turn {a_id} carried no provider stop reason (corruption)"
                    )));
                }
            };
            if truncated && auto_continue_used < MAX_AUTO_CONTINUE_TURNS {
                auto_continue_used += 1;
                // The rebuilt branch points are dropped: this run keeps its
                // request-time snapshot (the truncation path would count the
                // branch's new variant head against the branch point, demoting
                // an earlier run's marker — the tail slot already covers that U).
                let (n_row, n_id, new_in, _new_bps) = inject_truncation_notice(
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

        let c_id = if round == 0 {
            match &first {
                FirstNodePlacement::Branch { head_id: h, .. } => h.clone(),
                FirstNodePlacement::Chat { .. } => uuid::Uuid::new_v4().to_string(),
            }
        } else {
            uuid::Uuid::new_v4().to_string()
        };
        let c_node =
            ChainNode { id: c_id.clone(), role: "tool_use".into(), blocks: turn.blocks.clone(), stop_reason: None };
        if round == 0 {
            let rid = format!("r_{c_id}");
            let (notice_node, nvariant) = persist_head(state, relay, &c_node, &rid, &first, conversation_id).await?;
            if relay.is_stopped() {
                return Ok(RunOutcome::Stopped);
            }
            if let Some(nn) = notice_node {
                nodes.push(nn);
            }
            branch_viewed_variant = nvariant;
            run_id = Some(rid);
            head_id = Some(c_id.clone());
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
        in_messages.push(Message { role: MessageRole::Assistant, content: turn.blocks.clone(), source_id: None });

        let uses_noncont: Vec<(String, String, serde_json::Value)> =
            uses.iter().filter(|(_, n, _)| !cont_names.contains(n)).cloned().collect();
        let uses_cont: Vec<(String, String, serde_json::Value)> =
            uses.iter().filter(|(_, n, _)| cont_names.contains(n)).cloned().collect();

        if !uses_noncont.is_empty() {
            let mut tx = state.db.begin().await?;
            let result_blocks =
                execute_tools_round(state, &mut tx, &uses_noncont, &in_messages, conversation_id, &resolved_specs)
                    .await?;
            let r_id = uuid::Uuid::new_v4().to_string();
            let r_node = ChainNode {
                id: r_id.clone(),
                role: "tool_result".into(),
                blocks: result_blocks.clone(),
                stop_reason: None,
            };
            insert_node(&mut tx, conversation_id, &r_node, Some(&c_id), 0, run_id.as_ref().unwrap()).await?;
            crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
            crate::db::bump_node_revision(&mut tx, &r_id).await?;
            tx.commit().await.map_err(AppError::DatabaseError)?;
            let r_row = fetch_relay_row(state, &r_id).await?;
            relay.send_message(&r_row);
            if relay.is_stopped() {
                return Ok(RunOutcome::Stopped);
            }
            nodes.push(r_row);
            in_messages.push(Message { role: MessageRole::User, content: result_blocks, source_id: None });
            prev_id = Some(r_id);
        }

        if !uses_cont.is_empty() {
            return Ok(RunOutcome::Paused {
                run_id: run_id.clone().unwrap(),
                nodes: nodes.clone(),
                branch_viewed_variant,
            });
        }
    }

    let (final_text, final_node_id, run_id) = match (final_text, head_id, final_node_id, run_id) {
        (Some(t), Some(_), Some(f), Some(r)) => (t, f, r),
        _ => {
            return Err(AppError::InternalError(anyhow::anyhow!(
                "tool loop exceeded {MAX_ROUNDS} rounds without a final text reply"
            )))
        }
    };

    Ok(RunOutcome::Completed(RunResult { final_text, run_id, final_node_id, nodes, branch_viewed_variant }))
}
