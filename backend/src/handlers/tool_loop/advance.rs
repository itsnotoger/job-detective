use super::persist::{
    build_llm_input, execute_tools_round, fetch_r_source, fetch_relay_row, inject_truncation_notice, insert_node,
    merge_r_blocks, pending_after_r, persist_internal, persist_r_in_tx,
};
use super::MAX_AUTO_CONTINUE_TURNS;
use crate::content::ContentBlock;
use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::generation::GenRelay;
use crate::handlers::chat::fetch_history;
use crate::handlers::tangent::round_limit_eval_continue;
use crate::llm::{call_llm, CacheTtl, LlmCallParams, StopReason};
use crate::models::{ApiConversationMessage, ChainNode};
use crate::tools::ToolSpec;
use crate::tree;
use std::collections::HashSet;
use std::sync::Arc;

pub struct ContinueResume {
    pub run_id: Option<String>,
    pub leaf_id: String,
    pub c_id: Option<String>,
    pub r_id: Option<String>,
    pub pending: Vec<(String, String, serde_json::Value)>,
    pub answers: Vec<ContentBlock>,
    pub leaf_stop_reason: Option<String>,
}

pub enum ContinueOutcome {
    Completed(ContinueResult),
    Paused { run_id: String, nodes: Vec<ApiConversationMessage> },
    Stopped,
}

pub struct ContinueResult {
    pub final_text: String,
    pub run_id: String,
    pub nodes: Vec<ApiConversationMessage>,
}

async fn persist_head_continue(
    state: &Arc<AppState>,
    relay: &GenRelay,
    conversation_id: &str,
    head: &ChainNode,
    parent_id: &str,
) -> AppResult<(ApiConversationMessage, String)> {
    let run_id = format!("r_{}", head.id);
    let mut tx = state.db.begin().await?;
    insert_node(&mut tx, conversation_id, head, Some(parent_id), 1, &run_id).await?;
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
    crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
    crate::db::bump_node_revision(&mut tx, &head.id).await?;
    tx.commit().await.map_err(AppError::DatabaseError)?;
    let row = fetch_relay_row(state, &head.id).await?;
    relay.send_message(&row);
    Ok((row, run_id))
}

#[allow(clippy::too_many_arguments)]
pub async fn continue_advance(
    state: &Arc<AppState>,
    relay: &GenRelay,
    resume: ContinueResume,
    model_id: String,
    resolved_specs: Vec<ToolSpec>,
    generate_reasoning: bool,
    cache_ttl: CacheTtl,
    conversation_id: &str,
) -> AppResult<ContinueOutcome> {
    let cont_names: HashSet<String> =
        resolved_specs.iter().filter(|s| s.await_user_input).map(|s| s.name.clone()).collect();

    let recording_names: HashSet<String> =
        resolved_specs.iter().filter(|s| s.records_calibration).map(|s| s.name.clone()).collect();

    let mut run_id = resume.run_id.clone();
    let mut nodes: Vec<ApiConversationMessage> = Vec::new();
    let mut auto_continue_used: usize = 0;

    let (mut current_parent, mut in_messages, mut branch_points) = if resume.pending.is_empty() {
        let is_max_tokens = match resume.leaf_stop_reason.as_deref() {
            Some(raw) => matches!(StopReason::from_raw(raw)?, StopReason::MaxTokens),
            None => false,
        };
        if is_max_tokens {
            let run_id_str = run_id.clone().ok_or_else(|| {
                AppError::InternalError(anyhow::anyhow!(
                    "continue: a truncated-A leaf {} has no run_id (corruption)",
                    resume.leaf_id
                ))
            })?;
            let (n_row, n_id, new_in, bps) =
                inject_truncation_notice(state, relay, conversation_id, &run_id_str, &resume.leaf_id, &resolved_specs)
                    .await?;
            if relay.is_stopped() {
                return Ok(ContinueOutcome::Stopped);
            }
            nodes.push(n_row);
            (n_id, new_in, bps)
        } else {
            let (new_in, bps) = build_llm_input(state, &resume.leaf_id, &resolved_specs).await?;
            (resume.leaf_id.clone(), new_in, bps)
        }
    } else if !resume.answers.is_empty() {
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
        let (c_uses, existing) = fetch_r_source(state, &c_id, resume.r_id.as_deref()).await?;
        let r_blocks = merge_r_blocks(&c_uses, existing, &resume.answers);
        let mut answered: Vec<(String, String)> = Vec::with_capacity(resume.answers.len());
        for answer in &resume.answers {
            let (answered_tu_id, answered_content) = match answer {
                ContentBlock::ToolResult { tool_use_id, content, .. } => {
                    (tool_use_id.clone(), crate::content::tool_result_content_string(content))
                }
                other => {
                    return Err(AppError::InternalError(anyhow::anyhow!(
                        "continue: a continuation answer must be a tool_result block, got {other:?} (corruption)"
                    )))
                }
            };
            answered.push((answered_tu_id, answered_content));
        }
        let mut stamped = r_blocks.clone();
        let mut recorded: Vec<(String, String, String)> = Vec::new();
        for (answered_tu_id, answered_content) in &answered {
            if let Some((_, answered_name, answered_input)) = c_uses.iter().find(|(id, _, _)| id == answered_tu_id) {
                if recording_names.contains(answered_name) {
                    let question = answered_input.get("question").and_then(|v| v.as_str()).ok_or_else(|| {
                        AppError::InternalError(anyhow::anyhow!(
                            "continue: calibration tool {answered_name} (tool_use {answered_tu_id}) has no string `question` in its input (corruption); input = {answered_input}"
                        ))
                    })?;
                    let q_id = uuid::Uuid::new_v4().to_string();
                    let content = match stamped.iter_mut().find(|b| {
                        matches!(b, ContentBlock::ToolResult { tool_use_id, .. } if *tool_use_id == *answered_tu_id)
                    }) {
                        Some(ContentBlock::ToolResult { content, .. }) => content,
                        _ => {
                            return Err(AppError::InternalError(anyhow::anyhow!(
                                "continue: the answered tool_result {answered_tu_id} is missing from the merged R blocks (corruption)"
                            )))
                        }
                    };
                    *content = serde_json::Value::String(format!(
                        "{}\n(question_id: {q_id})",
                        crate::content::tool_result_content_string(content)
                    ));
                    recorded.push((q_id, question.to_string(), answered_content.clone()));
                }
            }
        }
        let mut tx = state.db.begin().await?;
        let r_id =
            persist_r_in_tx(&mut tx, conversation_id, &c_id, resume.r_id.as_deref(), &stamped, run_id_str).await?;
        for (q_id, question, answer) in recorded {
            sqlx::query!(
                r#"INSERT INTO calibration_questions (id, question, answer, created_by, origin_conversation_id, origin_message_id)
                   VALUES (?, ?, ?, ?, ?, ?)"#,
                q_id,
                question,
                answer,
                &model_id,
                conversation_id,
                &c_id
            )
            .execute(&mut *tx)
            .await
            .map_err(AppError::DatabaseError)?;
        }
        crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
        crate::db::bump_node_revision(&mut tx, &r_id).await?;
        tx.commit().await.map_err(AppError::DatabaseError)?;
        let r_row = fetch_relay_row(state, &r_id).await?;
        relay.send_message(&r_row);
        if relay.is_stopped() {
            return Ok(ContinueOutcome::Stopped);
        }
        nodes.push(r_row);
        if !pending_after_r(&c_uses, &r_blocks).is_empty() {
            return Ok(ContinueOutcome::Paused { run_id: run_id_str.to_string(), nodes: nodes.clone() });
        }
        let (new_in, bps) = build_llm_input(state, &r_id, &resolved_specs).await?;
        (r_id.clone(), new_in, bps)
    } else {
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
            return Err(AppError::InternalError(anyhow::anyhow!(
                "continue: leaf {} is a pure continuation pause but the request carried no answers (corruption)",
                resume.leaf_id
            )));
        }
        let (c_uses, existing) = fetch_r_source(state, &c_id, resume.r_id.as_deref()).await?;
        let (scan_input, _scan_bps) = build_llm_input(state, &c_id, &resolved_specs).await?;
        let mut tx = state.db.begin().await?;
        let new_results = execute_tools_round(
            state,
            relay,
            &model_id,
            &mut tx,
            &pending_noncont,
            &scan_input,
            conversation_id,
            &resolved_specs,
        )
        .await?;
        let r_blocks = merge_r_blocks(&c_uses, existing, &new_results);
        let r_id =
            persist_r_in_tx(&mut tx, conversation_id, &c_id, resume.r_id.as_deref(), &r_blocks, run_id_str).await?;
        crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
        crate::db::bump_node_revision(&mut tx, &r_id).await?;
        tx.commit().await.map_err(AppError::DatabaseError)?;
        let r_row = fetch_relay_row(state, &r_id).await?;
        relay.send_message(&r_row);
        if relay.is_stopped() {
            return Ok(ContinueOutcome::Stopped);
        }
        nodes.push(r_row);
        if !pending_cont.is_empty() {
            return Ok(ContinueOutcome::Paused { run_id: run_id_str.to_string(), nodes: nodes.clone() });
        }
        let (new_in, bps) = build_llm_input(state, &r_id, &resolved_specs).await?;
        (r_id.clone(), new_in, bps)
    };

    if let Some(run_id_str) = run_id.as_deref() {
        let path = tree::walk_up_to_root(&state.db, &current_parent).await?;
        let history = fetch_history(state, &path).await?;
        if let Some(nb) = crate::staleness::compute_notice(state, &history).await? {
            let n_id = uuid::Uuid::new_v4().to_string();
            let n_node = ChainNode { id: n_id.clone(), role: "synthetic".into(), blocks: nb, stop_reason: None };
            let mut tx = state.db.begin().await?;
            insert_node(&mut tx, conversation_id, &n_node, Some(&current_parent), 0, run_id_str).await?;
            crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
            crate::db::bump_node_revision(&mut tx, &n_id).await?;
            tx.commit().await.map_err(AppError::DatabaseError)?;
            let n_row = fetch_relay_row(state, &n_id).await?;
            relay.send_message(&n_row);
            if relay.is_stopped() {
                return Ok(ContinueOutcome::Stopped);
            }
            nodes.push(n_row);
            current_parent = n_id;
            let (new_in, bps) = build_llm_input(state, &current_parent, &resolved_specs).await?;
            in_messages = new_in;
            branch_points = bps;
        }
    }

    const MAX_ROUNDS: usize = 10;
    let mut budget: usize = MAX_ROUNDS;
    let mut round: usize = 0;
    loop {
        if round == budget {
            let eval_continue = round_limit_eval_continue(
                state,
                relay,
                &current_parent,
                &model_id,
                &resolved_specs,
                cache_ttl,
                MAX_ROUNDS,
            )
            .await;
            if eval_continue {
                budget += MAX_ROUNDS;
                continue;
            }
            break;
        }
        if relay.is_stopped() {
            return Ok(ContinueOutcome::Stopped);
        }
        round += 1;
        let turn = tokio::select! {
            res = call_llm(
                &state.client,
                LlmCallParams {
                    provider_type: state.provider_type,
                    api_key: &state.api_key,
                    base_url: &state.api_url,
                    chat_path: state.chat_path(),
                    model: &model_id,
                    messages: &in_messages,
                    tools: &resolved_specs,
                    generate_reasoning,
                    max_completion_tokens: state.max_completion_tokens,
                    thinking_budget_tokens: state.thinking_budget_tokens,
                    cache_ttl,
                    branch_points: &branch_points,
                    started_relay: Some(relay),
                },
            ) => res?,
            _ = relay.token().cancelled() => return Ok(ContinueOutcome::Stopped),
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
            let a_id = uuid::Uuid::new_v4().to_string();
            let node = ChainNode {
                id: a_id.clone(),
                role: "assistant".into(),
                blocks: turn.blocks.clone(),
                stop_reason: stop_reason.clone(),
            };
            let (a_node, rid) = if run_id.is_none() {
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
            if relay.is_stopped() {
                return Ok(ContinueOutcome::Stopped);
            }
            nodes.push(a_node.clone());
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
                let (n_row, n_id, new_in, bps) =
                    inject_truncation_notice(state, relay, conversation_id, &rid, &a_id, &resolved_specs).await?;
                if relay.is_stopped() {
                    return Ok(ContinueOutcome::Stopped);
                }
                nodes.push(n_row);
                in_messages = new_in;
                branch_points = bps;
                current_parent = n_id;
                continue;
            }
            return Ok(ContinueOutcome::Completed(ContinueResult { final_text: turn.text(), run_id: rid, nodes }));
        }

        let c_id = uuid::Uuid::new_v4().to_string();
        let c_node =
            ChainNode { id: c_id.clone(), role: "tool_use".into(), blocks: turn.blocks.clone(), stop_reason: None };
        let c_node_msg = if run_id.is_none() {
            let (n, r) = persist_head_continue(state, relay, conversation_id, &c_node, &current_parent).await?;
            run_id = Some(r);
            n
        } else {
            persist_internal(state, relay, &c_node, run_id.as_deref().unwrap(), Some(&current_parent), conversation_id)
                .await?
        };
        if relay.is_stopped() {
            return Ok(ContinueOutcome::Stopped);
        }
        nodes.push(c_node_msg.clone());

        let uses_noncont: Vec<(String, String, serde_json::Value)> =
            uses.iter().filter(|(_, n, _)| !cont_names.contains(n)).cloned().collect();
        let uses_cont: Vec<(String, String, serde_json::Value)> =
            uses.iter().filter(|(_, n, _)| cont_names.contains(n)).cloned().collect();

        if uses_noncont.is_empty() {
            return Ok(ContinueOutcome::Paused { run_id: run_id.clone().unwrap(), nodes: nodes.clone() });
        }

        let (c_uses, existing) = fetch_r_source(state, &c_id, None).await?;
        let (scan_input, _scan_bps) = build_llm_input(state, &c_id, &resolved_specs).await?;
        let mut tx = state.db.begin().await?;
        let new_results = execute_tools_round(
            state,
            relay,
            &model_id,
            &mut tx,
            &uses_noncont,
            &scan_input,
            conversation_id,
            &resolved_specs,
        )
        .await?;
        let r_blocks = merge_r_blocks(&c_uses, existing, &new_results);
        let r_id =
            persist_r_in_tx(&mut tx, conversation_id, &c_id, None, &r_blocks, run_id.as_deref().unwrap()).await?;
        crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
        crate::db::bump_node_revision(&mut tx, &r_id).await?;
        tx.commit().await.map_err(AppError::DatabaseError)?;
        let r_row = fetch_relay_row(state, &r_id).await?;
        relay.send_message(&r_row);
        if relay.is_stopped() {
            return Ok(ContinueOutcome::Stopped);
        }
        nodes.push(r_row);
        if !uses_cont.is_empty() {
            return Ok(ContinueOutcome::Paused { run_id: run_id.clone().unwrap(), nodes: nodes.clone() });
        }
        current_parent = r_id;
        let (new_in, bps) = build_llm_input(state, &current_parent, &resolved_specs).await?;
        in_messages = new_in;
        branch_points = bps;
    }

    Err(AppError::InternalError(anyhow::anyhow!(
        "continue advance exceeded {MAX_ROUNDS} rounds without a terminal reply"
    )))
}
