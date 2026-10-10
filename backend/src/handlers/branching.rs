use crate::content::ContentBlock;
use crate::db::AppState;
use crate::error::AppResult;
use crate::handlers::bvcv::{validate_dense_bvcv, PathCheck};
use crate::handlers::chat::fetch_history;
use crate::handlers::relay::{streaming_response, RunRelay};
use crate::handlers::tool_loop::{run_tool_loop, FirstNodePlacement, RunInput, RunOutcome};
use crate::llm::build_messages;
use crate::models::{BranchRequest, BranchResponse};
use crate::tools::{specs_for, ToolSpec};
use crate::tree;
use axum::{
    extract::{Path, State},
    Json,
};
use std::collections::HashMap;
use std::sync::Arc;
use tracing::debug;

/// Branch a specific RUN: re-generate the whole run as a new sibling run under
/// the same U node (plan 0050: the run as unit of operation).
///
/// The branch unit is the run, addressed by `run_id` (`'r_' || head id`). Any
/// run is branchable — its head may be a `tool_use` or an `assistant` node — so
/// the run_id contract replaces the old "target must be an assistant message"
/// role guard. The new run's head becomes a new sibling of the old head under
/// the run's U node (a fresh dense variant 1..M), and the U node's stored bvcv
/// is repointed to the new head so the tree walk follows the new branch.
///
/// Staleness (plan 0078 B): the branch re-scans the viewed path (root→U
/// inclusive) before generating; when a referenced application is stale, a
/// synthetic notice node N is persisted under the U node at the next dense
/// variant and the new head hangs off N at variant 1 (U → N → head). A quiet
/// branch keeps the plain shape (head directly under U).
///
/// Run membership (plan 0078 F4): the branch-flow notice is INSIDE the new
/// run's span, so it is a run member and carries the new run's run_id
/// (`'r_' || new head id`) — unlike the chat-flow notice (chat.rs), which
/// sits BETWEEN two turns (P → N → U → head) and correctly carries run_id
/// NULL. Run membership is `run_id` equality (run ids are a first-class
/// citizen), which is what makes the branch-noticed run deletable as a unit
/// (apps.rs `delete_run`) and forkable as a consistent clone (forking.rs).
pub async fn branch_message(
    State(state): State<Arc<AppState>>,
    Path(conversation_id): Path<String>,
    Json(payload): Json<BranchRequest>,
) -> AppResult<axum::response::Response> {
    // 1. run_id contract: must be `'r_'`-prefixed (a run id, not a bare node
    // id). A bare node id is a 400 naming the offending value.
    let head_id = match payload.run_id.strip_prefix("r_") {
        Some(h) => h,
        None => {
            return Err(crate::error::AppError::ValidationError(format!(
                "run_id must start with 'r_' (got {})",
                payload.run_id
            )))
        }
    };

    // 2. PK lookup of the head row. Not found → 404 naming the run_id (no
    // fallback).
    let head = sqlx::query!(
        "SELECT id, conversation_id, role, content, content_type, parent_message_id, variant, run_id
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

    // 3. Consistency (corruption check): the head row's stored run_id must
    // equal the requested run_id exactly. A mismatch means the id was not this
    // row's run id — fail loudly, no fallback. EXCEPTION (plan 0102 DD1): a
    // USER run's head is the U node ITSELF (role 'user', `run_id` NULL — the
    // head is the branch point, not a run member); its run is addressed by
    // `'r_' || U.id`. Recognize that shape before the strict equality check.
    let is_user_run_head = head.role == "user" && head.run_id.is_none() && payload.run_id == format!("r_{}", head.id);
    if !is_user_run_head && head.run_id.as_deref() != Some(payload.run_id.as_str()) {
        return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
            "run head {} has stored run_id {:?}, but the request named {} — id/run_id mismatch (corruption)",
            head.id,
            head.run_id,
            payload.run_id
        )));
    }

    // 4. The branch point is the run's U node: the nearest user ancestor of
    // the head within distance 1 (plan 0078 B). A head's direct parent is
    // either a U node (role='user') or a synthetic notice (the staleness
    // notice, or the 0089 D1 insight kind notice — the shape U → N → head); in
    // the latter case the notice's parent MUST be the U node. Anything deeper,
    // missing, or of any other role is corruption — fail loudly, no fallbacks.
    let u_id: String = if head.role == "user" {
        // User-run head (plan 0102 DD1): the head IS the U node (the branch
        // point) — no parent lookup, the U is the root of its branch.
        head.id.clone()
    } else {
        let head_parent_id = head.parent_message_id.as_ref().ok_or_else(|| {
            crate::error::AppError::InternalError(anyhow::anyhow!(
                "run head {} (run_id {}) has no parent_message_id (expected a U node or a synthetic notice)",
                head.id,
                payload.run_id
            ))
        })?;
        let head_parent =
            sqlx::query!("SELECT id, role, parent_message_id FROM conversation_messages WHERE id = ?", head_parent_id)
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
            // Synthetic notice (staleness or kind): the notice's parent is the U node.
            let notice_parent_id = head_parent.parent_message_id.as_ref().ok_or_else(|| {
            crate::error::AppError::InternalError(anyhow::anyhow!(
                "run head {}'s parent is synthetic notice {} but the notice has no parent_message_id (expected the run's U node)",
                head.id, head_parent.id
            ))
        })?;
            let notice_parent =
                sqlx::query!("SELECT id, role FROM conversation_messages WHERE id = ?", notice_parent_id)
                    .fetch_optional(&state.db)
                    .await
                    .map_err(crate::error::AppError::DatabaseError)?
                    .ok_or_else(|| {
                        crate::error::AppError::InternalError(anyhow::anyhow!(
                            "synthetic notice {}'s parent (U node) {} not found",
                            head_parent.id,
                            notice_parent_id
                        ))
                    })?;
            if notice_parent.role != "user" {
                return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
                "run head {}'s parent is synthetic notice {} whose parent {} has role '{}' — the notice's parent must be a U node (role 'user')",
                head.id, head_parent.id, notice_parent.id, notice_parent.role
            )));
            }
            notice_parent.id.clone()
        } else {
            return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
                "run head {}'s parent {} has role '{}' — a head's parent must be a U node (role 'user') or a synthetic notice (staleness or kind)",
                head.id, head_parent.id, head_parent.role
            )));
        }
    };

    // 5. Conversation guard: the head must belong to the URL's conversation —
    // a cross-conversation id must not silently operate on the other
    // conversation. Checked before validation so a cross-conversation head is
    // a 404 (not a 400 from a failed up-walk in the wrong conversation).
    if head.conversation_id != conversation_id {
        return Err(crate::error::AppError::NotFound(format!(
            "run {} (run_id {}) is in conversation {}, not conversation {}",
            head.id, payload.run_id, head.conversation_id, conversation_id
        )));
    }

    // 6. Validate the dense bvcv payload against the tree — before any history
    // fetch or LLM call. The shared validator up-walks the HEAD to the root, so
    // the head's own variant is checked against its U node's bvcv entry first
    // (an off-viewed head → 400 "does not match child's variant"); the walk
    // then continues through the U node's ancestors as for chat/edit. A miss
    // is a 400, never a default.
    validate_dense_bvcv(
        &state,
        &conversation_id,
        &payload.branch_viewed_child_variant,
        PathCheck::TargetViewed(head.id.as_str()),
    )
    .await?;

    // 7. Build the history path: walk UP from the U node along the parent
    // chain — pure topology. The current run's chain lives BELOW the U node,
    // so walking from the U node (not the head) keeps the entire run being
    // re-generated out of the history. The DB's stored bvcv lags client-only
    // navigation and must not select the path; the payload just validated in
    // step 6 proved this path is the viewed one.
    let path = tree::walk_up_to_root(&state.db, &u_id).await?;
    let history = fetch_history(&state, &path).await?;

    // 7b. 0078 B staleness scan: the branch re-generates the run from the same
    // viewed path, so this history (root→U inclusive) IS the scan input —
    // sibling runs' markers below U are correctly excluded. A stale app
    // produces a notice that is spliced after U in the model input (below)
    // and persisted under U strictly after the LLM call succeeds
    // (divergence E).
    let notice: Option<Vec<ContentBlock>> = crate::staleness::compute_notice(&state, &history).await?;

    // 8. Resolve the enabled tool set for the new run (mirrors chat.rs). None
    // or empty → a single text A run. An unknown name is a validation error
    // (specs_for names it) — never a silent drop.
    let model_id = crate::db::get_conversation_model_id(&state.db, &conversation_id).await?;
    let resolved_specs: Vec<ToolSpec> = match &payload.tools {
        Some(names) if !names.is_empty() => specs_for(names)?,
        _ => Vec::new(),
    };

    // 9. Build messages array with system prompt + user background + history.
    // Empty offered set -> prior-turn tool nodes are excluded from LLM input
    // (request shaping only — the DB tree is untouched).
    let mut shaped: Vec<(String, String, Vec<ContentBlock>)> = if resolved_specs.is_empty() {
        history.iter().filter(|(role, _, _)| !matches!(role.as_str(), "tool_use" | "tool_result")).cloned().collect()
    } else {
        history.clone()
    };
    // 0078 B: the branch-flow notice (if any) is appended AFTER U — history
    // ends at the U node, so the splice lands exactly where the new run's
    // model input needs it (…U, N). The U node is role='user', so it survives
    // the tool-node filter in both arms above.
    if let Some(nb) = &notice {
        shaped.push(("synthetic".to_string(), "text".to_string(), nb.clone()));
    }
    // Plan 0089 D1 v3: the insight kind notice is a DB row (rendered from the
    // tree via build_messages when it is on the walked path). It is EXCLUDED
    // from a branch request: the branch walk (step 7) stops at the run's U
    // node, and the kind notice sits BELOW the root U (parent = root U), so it
    // never lands in the history — the new first-reply variant is parented
    // UNDER the U node (sibling of the notice), NOT under the notice. No
    // re-insertion here.
    let messages = build_messages(&state, &shaped, None).await?;

    // 10. Plan 0099 inc 1 (D8 per-unit persistence + O2 relay): the run is
    // driven by a spawned task that persists and relays each atomicity unit as
    // it lands. For a branch there is NO unit 0 — the run's U node pre-exists.
    // The first head unit (inside run_tool_loop) does the `max_variant` select,
    // the optional branch-flow notice (a run member, plan 0078 F4), the head
    // insert, and the U-node bvcv repoint in ONE transaction; each subsequent
    // tool round is its own C unit and (tools + R) unit. Pre-stream validation
    // above keeps its HTTP status codes; mid-run failures and the completion
    // are relayed as NDJSON lines.
    let (relay, rx) = RunRelay::new();
    // The documented default (plan 0052): an absent toggle means "on".
    let generate_reasoning = payload.generate_reasoning.unwrap_or(true);

    debug!("branch_message streaming conversation_id={} run_id={}", conversation_id, payload.run_id);
    tokio::spawn(async move {
        match run_tool_loop(
            &state,
            &relay,
            RunInput { model_id, messages, tools: resolved_specs, generate_reasoning },
            &conversation_id,
            FirstNodePlacement::Branch {
                u_id: u_id.clone(),
                notice: notice.clone(),
                bvcv: payload.branch_viewed_child_variant.clone(),
            },
        )
        .await
        {
            Ok(RunOutcome::Completed(result)) => {
                // The U node's post-op variant (the repointed value persist_head
                // computed and persisted to the DB). A branch run always returns
                // Some; a missing value is a loud invariant violation, not a
                // default.
                let next_variant = match result.branch_next_variant {
                    Some(v) => v,
                    None => {
                        relay.send_error("branch run returned no U-node variant (invariant violation)".to_string());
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
                // The response's post-op dense bvcv map: the payload with the U
                // node repointed to the new branch's topmost child (== the map
                // persist_head persisted to the DB — the view now follows the new
                // branch). The U node already had a key (it had ≥1 child — the old
                // head), so the insert overwrites it. No interior keys: run-
                // internal rows and the notice are non-U and never keyed.
                let mut branch_viewed_child_variant: HashMap<String, i64> = payload.branch_viewed_child_variant.clone();
                branch_viewed_child_variant.insert(u_id.clone(), next_variant);
                let response = BranchResponse {
                    conversation_id,
                    run_id: result.run_id,
                    assistant_message_id: result.final_node_id,
                    parent_message_id: Some(u_id.clone()),
                    variant: next_variant,
                    reply: Some(result.final_text),
                    selected_path_variants,
                    branch_viewed_child_variant,
                    // The full new run in tree order: [branch-notice?, head, …,
                    // A] — the branch-flow notice PREPENDS the chain when present
                    // (it is the head's new parent).
                    new_messages: result.nodes,
                };
                match serde_json::to_value(&response) {
                    Ok(value) => relay.send_final(value),
                    Err(e) => relay.send_error(format!("failed to serialize the branch completion: {e}")),
                };
            }
            Ok(RunOutcome::Paused { run_id, branch_next_variant, nodes }) => {
                // The branch run paused at a continuation C-leaf (D6): a
                // resumable leaf, not a completion — the reply is null (no final
                // text yet) and the assistant node is the pause leaf (the C, or
                // the R after a mixed round). The U node's post-op variant is set
                // (persist_head repointed it); a missing value is a loud
                // invariant violation, not a default.
                let next_variant = match branch_next_variant {
                    Some(v) => v,
                    None => {
                        relay.send_error("branch pause returned no U-node variant (invariant violation)".to_string());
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
                // The response's post-op dense bvcv map: the payload with the U
                // node repointed to the new branch's topmost child (== the map
                // persist_head persisted to the DB — the view now follows the
                // new branch).
                let mut branch_viewed_child_variant: HashMap<String, i64> = payload.branch_viewed_child_variant.clone();
                branch_viewed_child_variant.insert(u_id.clone(), next_variant);
                let response = BranchResponse {
                    conversation_id,
                    run_id,
                    assistant_message_id: leaf.id,
                    parent_message_id: Some(u_id.clone()),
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
            Ok(RunOutcome::Disconnected) => {}
            Err(e) => {
                relay.send_error(e.to_string());
            }
        }
    });

    Ok(streaming_response(rx))
}
