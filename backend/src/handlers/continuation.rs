use crate::content::ContentBlock;
use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::generation::{streaming_response, GenRelay, GenerationGuard};
use crate::handlers::bvcv::{validate_dense_bvcv, PathCheck};
use crate::handlers::provisional;
use crate::handlers::tool_loop::{continue_advance, ContinueOutcome, ContinueResume};
use crate::llm::{CacheTtl, StopReason};
use crate::models::{ContinueRequest, ContinueResponse};
use crate::tools::{specs_for, ToolSpec};
use crate::tree;
use axum::{
    extract::{Path, State},
    Json,
};
use std::collections::HashSet;
use std::sync::Arc;
use tracing::debug;

pub async fn continue_run(
    State(state): State<Arc<AppState>>,
    Path(conversation_id): Path<String>,
    Json(payload): Json<ContinueRequest>,
) -> AppResult<axum::response::Response> {
    let resolved_specs: Vec<ToolSpec> = match &payload.tools {
        Some(names) if !names.is_empty() => specs_for(&state.tools, names)?,
        _ => Vec::new(),
    };
    let cont_names: HashSet<String> = resolved_specs.iter().filter(|s| s.continues).map(|s| s.name.clone()).collect();

    let resume = if let Some(run_id) = &payload.run_id {
        form_a(&state, &conversation_id, run_id, &payload, &cont_names).await?
    } else {
        form_b(&state, &conversation_id, &payload).await?
    };

    let model_id = crate::db::get_conversation_model_id(&state.db, &conversation_id).await?;
    let generate_reasoning = payload.generate_reasoning.unwrap_or(true);
    let cache_ttl = CacheTtl::parse(payload.cache_ttl.as_deref())?;

    // The anchor node: form_a -> the run head node id (run_id minus its 'r_'
    // prefix; form_a already validated the prefix, so this strip is guaranteed
    // to succeed and the None arm is a defensive invariant, not a fallback).
    // form_b -> the leaf U id (the childless U / run_id-less notice the run
    // resumes from). It rides the /generations poll (anchor_node) so the
    // frontend ellipsis gate can re-derive the indicator by node identity.
    let anchor_node = match &resume.run_id {
        Some(run_id) => run_id
            .strip_prefix("r_")
            .map(str::to_string)
            .ok_or_else(|| AppError::ValidationError(format!("run_id must start with 'r_' (got {run_id})")))?,
        None => resume.leaf_id.clone(),
    };

    // The generation is registered before the spawn, so `rx` is the first (full-replay) broadcast receiver; `Conflict` if a generation is already active.
    let (gen, rx) = state.generations.insert(&conversation_id, &anchor_node).map_err(AppError::Conflict)?;
    let relay = GenRelay::new(gen, conversation_id.clone());
    let guard = GenerationGuard::new(state.generations.clone(), conversation_id.clone());

    debug!(
        "continue_run streaming conversation_id={} run_id={:?} leaf_id={}",
        conversation_id, resume.run_id, resume.leaf_id
    );
    tokio::spawn(async move {
        let _guard = guard;

        match continue_advance(
            &state,
            &relay,
            resume,
            model_id,
            resolved_specs,
            generate_reasoning,
            cache_ttl,
            &conversation_id,
        )
        .await
        {
            Ok(ContinueOutcome::Completed(result)) => {
                let selected_path_variants = match tree::walk_selected_path(&state.db, &conversation_id).await {
                    Ok(sp) => sp,
                    Err(e) => {
                        relay.send_error(e.to_string());
                        return;
                    }
                };
                let final_leaf = match result.nodes.last() {
                    Some(n) => n.clone(),
                    None => {
                        relay.send_error("continue completed with no nodes (invariant violation)".to_string());
                        return;
                    }
                };
                let branch_viewed_child_variant =
                    match crate::handlers::bvcv::stored_dense_bvcv(&state, &conversation_id).await {
                        Ok(m) => m,
                        Err(e) => {
                            relay.send_error(e.to_string());
                            return;
                        }
                    };
                let response = ContinueResponse {
                    conversation_id,
                    run_id: result.run_id,
                    final_leaf,
                    completed: true,
                    reply: Some(result.final_text),
                    new_messages: result.nodes,
                    selected_path_variants,
                    branch_viewed_child_variant,
                };
                match serde_json::to_value(&response) {
                    Ok(value) => relay.send_final(value),
                    Err(e) => relay.send_error(format!("failed to serialize the continue completion: {e}")),
                };
            }
            Ok(ContinueOutcome::Paused { run_id, nodes }) => {
                let selected_path_variants = match tree::walk_selected_path(&state.db, &conversation_id).await {
                    Ok(sp) => sp,
                    Err(e) => {
                        relay.send_error(e.to_string());
                        return;
                    }
                };
                let final_leaf = match nodes.last() {
                    Some(n) => n.clone(),
                    None => {
                        relay.send_error("continue paused with no nodes (invariant violation)".to_string());
                        return;
                    }
                };
                let branch_viewed_child_variant =
                    match crate::handlers::bvcv::stored_dense_bvcv(&state, &conversation_id).await {
                        Ok(m) => m,
                        Err(e) => {
                            relay.send_error(e.to_string());
                            return;
                        }
                    };
                let response = ContinueResponse {
                    conversation_id,
                    run_id,
                    final_leaf,
                    completed: false,
                    reply: None,
                    new_messages: nodes,
                    selected_path_variants,
                    branch_viewed_child_variant,
                };
                match serde_json::to_value(&response) {
                    Ok(value) => relay.send_final(value),
                    Err(e) => relay.send_error(format!("failed to serialize the continue completion: {e}")),
                };
            }
            Ok(ContinueOutcome::Stopped) => {
                relay.send_stopped();
            }
            Err(e) => {
                relay.send_error(e.to_string());
            }
        }
    });

    Ok(streaming_response(rx))
}

async fn form_a(
    state: &Arc<AppState>,
    conversation_id: &str,
    run_id: &str,
    payload: &ContinueRequest,
    cont_names: &HashSet<String>,
) -> AppResult<ContinueResume> {
    let head_id = match run_id.strip_prefix("r_") {
        Some(h) => h.to_string(),
        None => return Err(AppError::ValidationError(format!("run_id must start with 'r_' (got {run_id})"))),
    };

    let head = sqlx::query!(
        "SELECT id, conversation_id, role, run_id, provisional FROM conversation_messages WHERE id = ?",
        head_id
    )
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::DatabaseError)?
    .ok_or_else(|| AppError::NotFound(format!("run head not found for run_id {run_id} (head id {head_id})")))?;

    let is_user_run_head = head.role == "user" && head.run_id.is_none() && run_id == format!("r_{}", head.id).as_str();
    if !is_user_run_head && head.run_id.as_deref() != Some(run_id) {
        return Err(AppError::InternalError(anyhow::anyhow!(
            "run head {} has stored run_id {:?}, but the request named {} — id/run_id mismatch (corruption)",
            head.id,
            head.run_id,
            run_id
        )));
    }

    if head.conversation_id != conversation_id {
        return Err(AppError::NotFound(format!(
            "run {} (run_id {run_id}) is in conversation {}, not conversation {conversation_id}",
            head.id, head.conversation_id
        )));
    }

    if head.provisional {
        return Err(AppError::ValidationError(format!(
            "cannot continue: run head {head_id} is a provisional node of an in-flight branch generation (it has no final content yet) — wait for it to complete or stop it (POST /conversations/{conversation_id}/stop)"
        )));
    }

    let leaf_id = derive_run_leaf(state, conversation_id, &head.id).await?;

    validate_dense_bvcv(
        state,
        conversation_id,
        &payload.branch_viewed_child_variant,
        PathCheck::TargetViewed(&leaf_id),
    )
    .await?;

    let leaf = sqlx::query!(
        "SELECT id, role, parent_message_id, stop_reason, provisional FROM conversation_messages WHERE id = ? AND conversation_id = ?",
        leaf_id,
        conversation_id
    )
    .fetch_one(&state.db)
    .await
    .map_err(AppError::DatabaseError)?;

    if leaf.provisional {
        return Err(AppError::ValidationError(format!(
            "cannot continue: run leaf {leaf_id} is a provisional node of an in-flight branch generation (it has no final content yet) — wait for it to complete or stop it (POST /conversations/{conversation_id}/stop)"
        )));
    }

    match leaf.role.as_str() {
        "assistant" => {
            // An explicit continue is a user action, not subject to the in-run auto-continue cap.
            let is_max_tokens = match leaf.stop_reason.as_deref() {
                Some(raw) => matches!(StopReason::from_raw(raw)?, StopReason::MaxTokens),
                None => false,
            };
            if is_max_tokens {
                // The advance re-injects the truncation notice before the next LLM round.
                Ok(ContinueResume {
                    run_id: Some(run_id.to_string()),
                    leaf_id: leaf_id.clone(),
                    c_id: None,
                    r_id: None,
                    pending: Vec::new(),
                    answers: Vec::new(),
                    leaf_stop_reason: leaf.stop_reason.clone(),
                })
            } else {
                Err(AppError::ValidationError(format!(
                    "the run already completed at its terminal A node {leaf_id}; nothing to advance"
                )))
            }
        }
        "tool_use" => {
            let pending = compute_pending(state, &leaf_id, None).await?;
            let answers = validate_and_build_answers(payload, &pending, "a C node", cont_names)?.unwrap_or_default();
            Ok(ContinueResume {
                run_id: Some(run_id.to_string()),
                leaf_id: leaf_id.clone(),
                c_id: Some(leaf_id.clone()),
                r_id: None,
                pending,
                answers,
                leaf_stop_reason: None,
            })
        }
        "tool_result" => {
            let c_id = leaf.parent_message_id.clone().ok_or_else(|| {
                AppError::InternalError(anyhow::anyhow!(
                    "run leaf R {leaf_id} has no parent_message_id (expected its parent C) — tree corruption"
                ))
            })?;
            let pending = compute_pending(state, &c_id, Some(&leaf_id)).await?;
            let answers = validate_and_build_answers(payload, &pending, "an R node", cont_names)?.unwrap_or_default();
            Ok(ContinueResume {
                run_id: Some(run_id.to_string()),
                leaf_id: leaf_id.clone(),
                c_id: Some(c_id),
                r_id: Some(leaf_id.clone()),
                pending,
                answers,
                leaf_stop_reason: None,
            })
        }
        other => Err(AppError::InternalError(anyhow::anyhow!(
            "run leaf {leaf_id} has role '{other}' — a run leaf must be a C (tool_use), R (tool_result), or A (assistant); walking down from a head should never yield '{other}' (corruption)"
        ))),
    }
}

async fn form_b(state: &Arc<AppState>, conversation_id: &str, payload: &ContinueRequest) -> AppResult<ContinueResume> {
    // The dense bvcv contract (see bvcv.rs) guarantees a U leaf is childless: dense in, dense out.
    let validated =
        validate_dense_bvcv(state, conversation_id, &payload.branch_viewed_child_variant, PathCheck::SelectedPath)
            .await?;
    let selected_path = validated.selected_path.ok_or_else(|| {
        AppError::InternalError(anyhow::anyhow!(
            "continue: validator returned no selected path despite PathCheck::SelectedPath"
        ))
    })?;

    {
        let path_ids: Vec<&str> = selected_path.iter().map(|(id, _)| id.as_str()).collect();
        if let Some(prov_id) = provisional::find_provisional(&validated.rows, &path_ids) {
            return Err(AppError::ValidationError(format!(
                "cannot continue: node {prov_id} on the selected path is a provisional node of an in-flight branch generation — wait for it to complete or stop it (POST /conversations/{conversation_id}/stop)"
            )));
        }
    }

    let viewed_leaf = selected_path.last().map(|(id, _)| id.clone()).ok_or_else(|| {
        AppError::ValidationError("continue: the viewed path is empty (no leaf to continue from)".to_string())
    })?;

    let leaf = sqlx::query!(
        "SELECT id, role, parent_message_id, run_id FROM conversation_messages WHERE id = ? AND conversation_id = ?",
        viewed_leaf,
        conversation_id
    )
    .fetch_one(&state.db)
    .await
    .map_err(AppError::DatabaseError)?;
    let start_leaf = match leaf.role.as_str() {
        "user" => leaf.id.clone(),
        "synthetic" => {
            if leaf.run_id.is_none() {
                let parent_id = leaf.parent_message_id.as_deref().ok_or_else(|| {
                    AppError::InternalError(anyhow::anyhow!(
                        "the viewed leaf {viewed_leaf} is a run_id-less synthetic notice with no parent_message_id — tree corruption"
                    ))
                })?;
                let parent = sqlx::query!(
                    "SELECT id, role FROM conversation_messages WHERE id = ? AND conversation_id = ?",
                    parent_id,
                    conversation_id
                )
                .fetch_one(&state.db)
                .await
                .map_err(AppError::DatabaseError)?;
                if parent.role != "user" {
                    return Err(AppError::InternalError(anyhow::anyhow!(
                        "the viewed leaf {viewed_leaf} is a run_id-less synthetic notice whose parent {} has role '{}' — a chat-flow notice's parent must be a user node (corruption)",
                        parent_id, parent.role
                    )));
                }
                let run_heads: i64 = sqlx::query_scalar!(
                    "SELECT COUNT(*) FROM conversation_messages WHERE parent_message_id = ? AND conversation_id = ? AND run_id IS NOT NULL",
                    parent_id,
                    conversation_id
                )
                .fetch_one(&state.db)
                .await
                .map_err(AppError::DatabaseError)?;
                if run_heads > 0 {
                    return Err(AppError::ValidationError(format!(
                        "a run_id-less continue requires the viewed leaf's parent U {parent_id} to have no run-head children; it has {run_heads} — the run has already started; use run_id to advance it"
                    )));
                }
                leaf.id.clone()
            } else {
                let parent_id = leaf.parent_message_id.as_deref().ok_or_else(|| {
                    AppError::InternalError(anyhow::anyhow!(
                        "the viewed leaf {viewed_leaf} is a user-run synthetic notice with no parent_message_id — tree corruption"
                    ))
                })?;
                let parent = sqlx::query!(
                    "SELECT id, role FROM conversation_messages WHERE id = ? AND conversation_id = ?",
                    parent_id,
                    conversation_id
                )
                .fetch_one(&state.db)
                .await
                .map_err(AppError::DatabaseError)?;
                let expected_run_id = format!("r_{}", parent.id);
                if parent.role != "user" || leaf.run_id.as_deref() != Some(expected_run_id.as_str()) {
                    return Err(AppError::ValidationError(format!(
                        "a run_id-less continue requires the viewed leaf to be a childless U, a run_id-less chat-flow notice, or the user-run N (a synthetic child of U with run_id 'r_'||U.id); the viewed leaf {viewed_leaf} (role 'synthetic', run_id {:?}) is none of these — the run has already started; use run_id to advance it",
                        leaf.run_id
                    )));
                }
                let assistant_children: i64 = sqlx::query_scalar!(
                    "SELECT COUNT(*) FROM conversation_messages WHERE parent_message_id = ? AND conversation_id = ? AND run_id IS NOT NULL AND run_id != ?",
                    &leaf.id,
                    conversation_id,
                    &leaf.run_id
                )
                .fetch_one(&state.db)
                .await
                .map_err(AppError::DatabaseError)?;
                if assistant_children > 0 {
                    return Err(AppError::ValidationError(format!(
                        "the user run {expected_run_id} has already started (its notice {viewed_leaf} has {assistant_children} assistant-run children); use run_id to advance it"
                    )));
                }
                leaf.id.clone()
            }
        }
        other => {
            return Err(AppError::ValidationError(format!(
                "a run_id-less continue requires the viewed leaf to be a childless U (the run's first resumable row); the viewed leaf {} has role '{}' — the run has already started; use run_id to advance it",
                viewed_leaf, other
            )));
        }
    };
    if !payload.answers.is_empty() {
        return Err(AppError::ValidationError(format!(
            "answers were provided, but the run has not started (the viewed leaf {viewed_leaf} resolves to a U with no run head — there is no pending tool_use to answer)"
        )));
    }
    Ok(ContinueResume {
        run_id: None,
        leaf_id: start_leaf,
        c_id: None,
        r_id: None,
        pending: Vec::new(),
        answers: Vec::new(),
        leaf_stop_reason: None,
    })
}

async fn derive_run_leaf(state: &Arc<AppState>, conversation_id: &str, head_id: &str) -> AppResult<String> {
    const MAX_DEPTH: usize = 1000;
    let mut current_id = head_id.to_string();
    for _ in 0..MAX_DEPTH {
        let children = sqlx::query!(
            "SELECT id, role FROM conversation_messages WHERE parent_message_id = ? AND conversation_id = ?",
            current_id,
            conversation_id
        )
        .fetch_all(&state.db)
        .await
        .map_err(AppError::DatabaseError)?;
        match children.len() {
            0 => return Ok(current_id),
            1 => {
                if children[0].role == "user" {
                    return Ok(current_id);
                }
                current_id = children[0].id.clone();
            }
            _ => {
                return Err(AppError::InternalError(anyhow::anyhow!(
                    "continue: run-chain node {current_id} has {} children (expected ≤1 run-internal child) — tree corruption",
                    children.len()
                )));
            }
        }
    }
    Err(AppError::InternalError(anyhow::anyhow!(
        "continue: run-chain walk from {head_id} exceeded {MAX_DEPTH} nodes — tree corruption"
    )))
}

async fn compute_pending(
    state: &Arc<AppState>,
    c_id: &str,
    r_id: Option<&str>,
) -> AppResult<Vec<(String, String, serde_json::Value)>> {
    let c_blocks = crate::content::regroup_blocks(&state.db, c_id).await?;
    let c_uses: Vec<(String, String, serde_json::Value)> = c_blocks
        .into_iter()
        .filter_map(|b| match b {
            ContentBlock::ToolUse { id, name, input } => Some((id, name, input)),
            _ => None,
        })
        .collect();
    let Some(r_id) = r_id else {
        return Ok(c_uses);
    };
    let r_blocks = crate::content::regroup_blocks(&state.db, r_id).await?;
    let r_ids: HashSet<String> = r_blocks
        .into_iter()
        .filter_map(|b| match b {
            ContentBlock::ToolResult { tool_use_id, .. } => Some(tool_use_id),
            _ => None,
        })
        .collect();
    Ok(c_uses.into_iter().filter(|(id, _, _)| !r_ids.contains(id)).collect())
}

fn validate_and_build_answers(
    payload: &ContinueRequest,
    pending: &[(String, String, serde_json::Value)],
    leaf_desc: &str,
    cont_names: &HashSet<String>,
) -> AppResult<Option<Vec<ContentBlock>>> {
    let cont_ids: Vec<&str> =
        pending.iter().filter(|(_, n, _)| cont_names.contains(n)).map(|(id, _, _)| id.as_str()).collect();
    let noncont_count = pending.len() - cont_ids.len();
    let is_pure_cont_pause = !cont_ids.is_empty() && noncont_count == 0;

    if is_pure_cont_pause {
        // A partial batch leaves the rest pending (the run re-pauses).
        if payload.answers.is_empty() {
            return Err(AppError::ValidationError(format!(
                "the leaf is a continuation pause awaiting answers (the pending continuation tool_use id(s): {}); provide `answers[].tool_use_id`",
                cont_ids.join(", ")
            )));
        }
        let mut seen: HashSet<&str> = HashSet::new();
        let mut blocks = Vec::with_capacity(payload.answers.len());
        for (i, answer) in payload.answers.iter().enumerate() {
            if !cont_ids.contains(&answer.tool_use_id.as_str()) {
                return Err(AppError::ValidationError(format!(
                    "answers[{i}].tool_use_id {} does not match a pending continuation tool_use (pending: {})",
                    answer.tool_use_id,
                    cont_ids.join(", ")
                )));
            }
            if !seen.insert(answer.tool_use_id.as_str()) {
                return Err(AppError::ValidationError(format!(
                    "answers[{i}].tool_use_id {} is answered twice (each pending continuation tool_use may be answered once per continue)",
                    answer.tool_use_id
                )));
            }
            blocks.push(ContentBlock::ToolResult {
                tool_use_id: answer.tool_use_id.clone(),
                content: serde_json::Value::String(answer.content.clone()),
                is_error: false,
            });
        }
        Ok(Some(blocks))
    } else {
        if !payload.answers.is_empty() {
            let desc = if pending.is_empty() {
                "its results are complete (the next step is an LLM round)"
            } else if noncont_count > 0 {
                "non-continuation tool_use(s) still pending (they will be executed, not answered)"
            } else {
                "continuation tool_use(s) pending but not alone"
            };
            return Err(AppError::ValidationError(format!(
                "answers were provided, but the leaf is {leaf_desc} with {desc} — no answers are expected"
            )));
        }
        Ok(None)
    }
}
