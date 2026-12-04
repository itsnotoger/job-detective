use crate::content::ContentBlock;
use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::generation::{streaming_response, GenRelay, GenerationGuard};
use crate::handlers::bvcv::{validate_dense_bvcv, PathCheck};
use crate::handlers::chat::fetch_history;
use crate::handlers::provisional;
use crate::handlers::tool_loop::{run_tool_loop, FirstNodePlacement, RunInput, RunOutcome};
use crate::llm::{build_messages, CacheTtl};
use crate::models::{BranchRequest, BranchResponse};
use crate::tools::{specs_for, ToolSpec};
use crate::tree;
use axum::{
    extract::{Path, State},
    Json,
};
use std::sync::Arc;
use tracing::{debug, error};

/// Branch re-generates the whole run as a sibling variant of the old head under its U node.
pub async fn branch_message(
    State(state): State<Arc<AppState>>,
    Path(conversation_id): Path<String>,
    Json(payload): Json<BranchRequest>,
) -> AppResult<axum::response::Response> {
    let head_id = match payload.run_id.strip_prefix("r_") {
        Some(h) => h,
        None => {
            return Err(crate::error::AppError::ValidationError(format!(
                "run_id must start with 'r_' (got {})",
                payload.run_id
            )))
        }
    };

    let head = sqlx::query!(
        "SELECT id, conversation_id, role, parent_message_id, variant, run_id
         FROM conversation_messages WHERE id = ?",
        head_id
    )
    .fetch_optional(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?
    .ok_or_else(|| {
        crate::error::AppError::NotFound(format!(
            "run head not found for run_id {} (head id {})",
            payload.run_id, head_id
        ))
    })?;

    let is_user_run_head = head.role == "user" && head.run_id.is_none() && payload.run_id == format!("r_{}", head.id);
    if !is_user_run_head && head.run_id.as_deref() != Some(payload.run_id.as_str()) {
        return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
            "run head {} has stored run_id {:?}, but the request named {} — id/run_id mismatch (corruption)",
            head.id,
            head.run_id,
            payload.run_id
        )));
    }

    let branch_point_id: String = if head.role == "user" {
        head.id.clone()
    } else {
        let head_parent_id = head.parent_message_id.as_ref().ok_or_else(|| {
            crate::error::AppError::InternalError(anyhow::anyhow!(
                "run head {} (run_id {}) has no parent_message_id (expected a U node or a synthetic notice)",
                head.id,
                payload.run_id
            ))
        })?;
        let head_parent = sqlx::query!(
            "SELECT id, role, parent_message_id, run_id FROM conversation_messages WHERE id = ?",
            head_parent_id
        )
        .fetch_optional(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?
        .ok_or_else(|| {
            crate::error::AppError::InternalError(anyhow::anyhow!(
                "run head {}'s parent {} not found",
                head.id,
                head_parent_id
            ))
        })?;
        if head_parent.role == "user" {
            head_parent.id.clone()
        } else if head_parent.role == "synthetic" {
            let notice_parent_id = head_parent.parent_message_id.as_ref().ok_or_else(|| {
                crate::error::AppError::InternalError(anyhow::anyhow!(
                    "run head {}'s parent is synthetic notice {} but the notice has no parent_message_id (expected the run's U node)",
                    head.id, head_parent.id
                ))
            })?;
            let notice_parent = sqlx::query!(
                "SELECT id, role, run_id, parent_message_id FROM conversation_messages WHERE id = ?",
                notice_parent_id
            )
            .fetch_optional(&state.db)
            .await
            .map_err(crate::error::AppError::DatabaseError)?
            .ok_or_else(|| {
                crate::error::AppError::InternalError(anyhow::anyhow!(
                    "synthetic notice {}'s parent (U node or user-run-member N) {} not found",
                    head_parent.id,
                    notice_parent_id
                ))
            })?;
            match notice_parent.role.as_str() {
                "user" => {}
                "synthetic" => {
                    let grandparent_id = notice_parent.parent_message_id.as_ref().ok_or_else(|| {
                        crate::error::AppError::InternalError(anyhow::anyhow!(
                            "run head {}'s parent is synthetic notice {} whose parent {} (a synthetic N) has no parent_message_id (expected the U node)",
                            head.id, head_parent.id, notice_parent.id
                        ))
                    })?;
                    let grandparent =
                        sqlx::query!("SELECT id, role FROM conversation_messages WHERE id = ?", grandparent_id)
                            .fetch_optional(&state.db)
                            .await
                            .map_err(crate::error::AppError::DatabaseError)?
                            .ok_or_else(|| {
                                crate::error::AppError::InternalError(anyhow::anyhow!(
                                    "synthetic notice {}'s parent {}'s parent (U node) {} not found",
                                    head_parent.id,
                                    notice_parent.id,
                                    grandparent_id
                                ))
                            })?;
                    let verified_user_run_member = notice_parent.run_id.as_deref()
                        == Some(format!("r_{}", grandparent.id).as_str())
                        && grandparent.role == "user";
                    if !verified_user_run_member {
                        return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
                            "run head {}'s parent is synthetic notice {} whose parent {} (a synthetic N) is not a verified user-run-member N: its run_id {:?} is not 'r_'||<grandparent>.id (grandparent {}), or the grandparent is not a U node (role '{}') — the notice's parent must be a U node (role 'user') or a synthetic user-run-member N",
                            head.id,
                            head_parent.id,
                            notice_parent.id,
                            notice_parent.run_id,
                            grandparent.id,
                            grandparent.role
                        )));
                    }
                }
                other => {
                    return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
                        "run head {}'s parent is synthetic notice {} whose parent {} has role '{}' — the notice's parent must be a U node (role 'user') or a synthetic user-run-member N",
                        head.id,
                        head_parent.id,
                        notice_parent.id,
                        other
                    )));
                }
            }
            let is_user_run_n = head_parent.run_id.as_deref() == Some(format!("r_{}", notice_parent.id).as_str());
            if is_user_run_n {
                head_parent.id.clone()
            } else {
                notice_parent.id.clone()
            }
        } else {
            return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
                "run head {}'s parent {} has role '{}' — a head's parent must be a U node (role 'user') or a synthetic notice (staleness or kind)",
                head.id, head_parent.id, head_parent.role
            )));
        }
    };

    if head.conversation_id != conversation_id {
        return Err(crate::error::AppError::NotFound(format!(
            "run {} (run_id {}) is in conversation {}, not conversation {}",
            head.id, payload.run_id, head.conversation_id, conversation_id
        )));
    }

    let validated = validate_dense_bvcv(
        &state,
        &conversation_id,
        &payload.branch_viewed_child_variant,
        PathCheck::TargetViewed(head.id.as_str()),
    )
    .await?;

    let path = tree::walk_up_to_root(&state.db, &branch_point_id).await?;
    let history = fetch_history(&state, &path).await?;

    let mut guard_ids: Vec<&str> = path.iter().map(|id| id.as_str()).collect();
    guard_ids.push(head.id.as_str());
    if let Some(prov_id) = provisional::find_provisional(&validated.rows, &guard_ids) {
        return Err(AppError::ValidationError(format!(
            "cannot branch: node {prov_id} is a provisional node of an in-flight branch generation (it has no final content yet) — wait for it to complete or stop it (POST /conversations/{conversation_id}/stop)"
        )));
    }

    let notice: Option<Vec<ContentBlock>> = crate::staleness::compute_notice(&state, &history).await?;

    let model_id = crate::db::get_conversation_model_id(&state.db, &conversation_id).await?;
    let resolved_specs: Vec<ToolSpec> = match &payload.tools {
        Some(names) if !names.is_empty() => specs_for(&state.tools, names)?,
        _ => Vec::new(),
    };

    let mut shaped: Vec<crate::llm::messages::ShapedMessage> = if resolved_specs.is_empty() {
        history.iter().filter(|h| !matches!(h.role.as_str(), "tool_use" | "tool_result")).cloned().collect()
    } else {
        history.clone()
    };
    if let Some(nb) = &notice {
        shaped.push(crate::llm::messages::ShapedMessage {
            id: None,
            role: "synthetic".to_string(),
            blocks: nb.clone(),
        });
    }
    let messages = build_messages(&state, &shaped, None).await?;

    let head_id = uuid::Uuid::new_v4().to_string();
    let provisional_node_id: String = match &notice {
        Some(_) => uuid::Uuid::new_v4().to_string(),
        None => head_id.clone(),
    };
    let run_id = format!("r_{provisional_node_id}");
    // The anchor is the provisional node: the branch's run-start placeholder
    // (the run head at promotion, or the notice node when a staleness notice
    // precedes it). It rides the /generations poll (anchor_node) so the gate
    // can re-derive the indicator by node identity after a reload.
    let (gen, rx) = state.generations.insert(&conversation_id, &provisional_node_id).map_err(AppError::Conflict)?;
    // The stored bvcv lags client-only navigation — the source sibling comes from the validated payload (bvcv module doc).
    let source_variant: i64 = payload.branch_viewed_child_variant.get(&branch_point_id).copied().unwrap_or(0);
    let (provisional_variant, provisional_row) = match provisional::persist_branch_provisional_node(
        &state,
        &branch_point_id,
        &conversation_id,
        &provisional_node_id,
        &run_id,
        notice.as_ref(),
        source_variant,
        &payload.branch_viewed_child_variant,
    )
    .await
    {
        Ok(v) => v,
        Err(e) => {
            state.generations.remove(&conversation_id);
            return Err(e);
        }
    };
    let relay = GenRelay::with_provisional_node(gen, conversation_id.clone(), provisional_row);
    let guard = GenerationGuard::with_provisional_node(
        state.generations.clone(),
        conversation_id.clone(),
        state.db.clone(),
        provisional_node_id.clone(),
    );
    let generate_reasoning = payload.generate_reasoning.unwrap_or(true);
    let cache_ttl = CacheTtl::parse(payload.cache_ttl.as_deref())?;
    // Branch points come from the UNFILTERED history: the run-segment end
    // computation (first assistant/tool_use after a U) needs every node role,
    // including the tool nodes the no-tools shaping filters out below.
    let path_roles: Vec<(String, String)> =
        history.iter().filter_map(|h| h.id.as_ref().map(|id| (id.clone(), h.role.clone()))).collect();
    let branch_points = crate::llm::cache::compute_branch_points(&state.db, &path_roles).await?;

    debug!("branch_message streaming conversation_id={} run_id={}", conversation_id, payload.run_id);
    tokio::spawn(async move {
        let _guard = guard;

        match run_tool_loop(
            &state,
            &relay,
            RunInput { model_id, messages, tools: resolved_specs, generate_reasoning, cache_ttl, branch_points },
            &conversation_id,
            FirstNodePlacement::Branch {
                branch_point_id: branch_point_id.clone(),
                notice: notice.clone(),
                provisional_node_id: provisional_node_id.clone(),
                provisional_variant,
                head_id,
            },
        )
        .await
        {
            Ok(RunOutcome::Completed(result)) => {
                let next_variant = match result.branch_viewed_variant {
                    Some(v) => v,
                    None => {
                        relay.send_error(
                            "branch run returned no branch-point variant (invariant violation)".to_string(),
                        );
                        return;
                    }
                };
                let selected_path_variants = match tree::walk_selected_path(&state.db, &conversation_id).await {
                    Ok(sp) => sp,
                    Err(e) => {
                        relay.send_error(e.to_string());
                        return;
                    }
                };
                // Post-op dense bvcv = the STORED map after persist_head committed
                // (a mid-run view flush may have re-pointed the branch point), not
                // the run-start payload.
                let branch_viewed_child_variant =
                    match crate::handlers::bvcv::stored_dense_bvcv(&state, &conversation_id).await {
                        Ok(m) => m,
                        Err(e) => {
                            relay.send_error(e.to_string());
                            return;
                        }
                    };
                let response = BranchResponse {
                    conversation_id,
                    run_id: result.run_id,
                    assistant_message_id: result.final_node_id,
                    parent_message_id: Some(branch_point_id.clone()),
                    variant: next_variant,
                    reply: Some(result.final_text),
                    selected_path_variants,
                    branch_viewed_child_variant,
                    new_messages: result.nodes,
                };
                match serde_json::to_value(&response) {
                    Ok(value) => relay.send_final(value),
                    Err(e) => relay.send_error(format!("failed to serialize the branch completion: {e}")),
                };
            }
            Ok(RunOutcome::Paused { run_id, branch_viewed_variant, nodes }) => {
                let next_variant = match branch_viewed_variant {
                    Some(v) => v,
                    None => {
                        relay.send_error(
                            "branch pause returned no branch-point variant (invariant violation)".to_string(),
                        );
                        return;
                    }
                };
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
                        relay.send_error("branch paused with no nodes (invariant violation)".to_string());
                        return;
                    }
                };
                // Post-op dense bvcv = the STORED map after persist_head committed
                // (a mid-run view flush may have re-pointed the branch point), not
                // the run-start payload.
                let branch_viewed_child_variant =
                    match crate::handlers::bvcv::stored_dense_bvcv(&state, &conversation_id).await {
                        Ok(m) => m,
                        Err(e) => {
                            relay.send_error(e.to_string());
                            return;
                        }
                    };
                let response = BranchResponse {
                    conversation_id,
                    run_id,
                    assistant_message_id: leaf.id,
                    parent_message_id: Some(branch_point_id.clone()),
                    variant: next_variant,
                    reply: None,
                    selected_path_variants,
                    branch_viewed_child_variant,
                    new_messages: nodes,
                };
                match serde_json::to_value(&response) {
                    Ok(value) => relay.send_final(value),
                    Err(e) => relay.send_error(format!("failed to serialize the branch pause: {e}")),
                };
            }
            Ok(RunOutcome::Stopped) => {
                if let Err(rb_err) =
                    provisional::rollback_provisional_node(&state.db, &conversation_id, &provisional_node_id).await
                {
                    error!(
                        "provisional rollback failed for node {provisional_node_id} (conversation {conversation_id}): {rb_err}"
                    );
                }
                relay.send_stopped();
            }
            Err(e) => {
                if let Err(rb_err) =
                    provisional::rollback_provisional_node(&state.db, &conversation_id, &provisional_node_id).await
                {
                    error!(
                        "provisional rollback failed for node {provisional_node_id} (conversation {conversation_id}): {rb_err}"
                    );
                }
                relay.send_error(e.to_string());
            }
        }
    });

    Ok(streaming_response(rx))
}
