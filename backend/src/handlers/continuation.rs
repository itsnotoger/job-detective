//! `POST /conversations/:id/continue` (plan 0099 O6 / D4 / D5 / D6).
//!
//! Advances an EXISTING run at its leaf node (the run's phase IS its leaf,
//! D4): it does the leaf's next step — persist a continuation answer, or
//! execute the pending non-continuation tools (D8 unit 2) — then advances
//! (LLM rounds) until the run reaches a terminal A or pauses at a new
//! continuation point (a chained pause). It creates no new run and no new
//! composer message (D5: the same turn, the same `run_id`).
//!
//! Two targeting forms (exactly one valid):
//! - `run_id = Some("r_<head id>")`: advance an existing run. The leaf is
//!   derived by walking DOWN the run chain from the head (variant 0), stopping
//!   at a childless node or the run's terminal A (whose child is the next
//!   turn's U).
//! - `run_id = None`: the run has not started — the viewed leaf must resolve
//!   to a U with no run-head children: either a childless U (the first
//!   resumable row, D4) or a chat-flow notice (run_id NULL) under such a U
//!   (the `[U, N]` "user run" unit — the run starts from the U, preserving the
//!   notice; the head hangs off the notice). The run's head is minted from the
//!   first round the advance produces (`'r_' || head id`).
//!
//! Rejections (no silent fallbacks): a terminal-A leaf is rejected naming the
//! leaf; a leaf that is not a PURE continuation pause rejects any `answers`
//! naming the actual leaf state (a mixed turn executes its non-continuation
//! tools first, then pauses); a pure continuation pause REQUIRES `answers`
//! (at least one, each a `tool_use_id` matching a DISTINCT pending
//! continuation `tool_use` — a partial batch leaves the rest pending and the
//! run re-pauses).

use crate::content::{decode_content, ContentBlock};
use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::generation::{streaming_response, GenRelay, GenerationGuard};
use crate::handlers::bvcv::{validate_dense_bvcv, PathCheck};
use crate::handlers::provisional;
use crate::handlers::tool_loop::{continue_advance, ContinueOutcome, ContinueResume};
use crate::llm::StopReason;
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
    // Resolve the enabled tool set BEFORE the targeting form: the answer
    // validation needs the continuation tool names (D6 registry). Mirrors
    // chat.rs / branching.rs — an unknown name is a validation error
    // (specs_for names it), never a silent drop.
    let resolved_specs: Vec<ToolSpec> = match &payload.tools {
        Some(names) if !names.is_empty() => specs_for(names)?,
        _ => Vec::new(),
    };
    let cont_names: HashSet<String> = resolved_specs.iter().filter(|s| s.continues).map(|s| s.name.clone()).collect();

    // The targeting form picks the run's leaf and its caller-validated initial
    // step (the answers, when the leaf is a pure continuation pause).
    let resume = if let Some(run_id) = &payload.run_id {
        form_a(&state, &conversation_id, run_id, &payload, &cont_names).await?
    } else {
        form_b(&state, &conversation_id, &payload).await?
    };

    let model_id = crate::db::get_conversation_model_id(&state.db, &conversation_id).await?;
    // The documented default (plan 0052): an absent toggle means "on".
    let generate_reasoning = payload.generate_reasoning.unwrap_or(true);

    // Plan 0099 (D8 per-unit persistence + O2 relay): the advance is driven by
    // a spawned task that persists and relays each atomicity unit as it lands.
    // Pre-stream validation above keeps its HTTP status codes; mid-advance
    // failures and the completion are relayed as NDJSON lines.
    //
    // Plan 0111 Inc 4 (D6): the generation is registered BEFORE the spawn —
    // `rx` is the FIRST (pre-spawn) broadcast receiver serving the original
    // request's body; a second generation for the same conversation is a 409
    // Conflict; the drop guard removes the registry entry on every task exit
    // path.
    let (gen, rx) = state.generations.insert(&conversation_id).map_err(AppError::Conflict)?;
    let relay = GenRelay::new(gen);
    let guard = GenerationGuard::new(state.generations.clone(), conversation_id.clone());

    debug!(
        "continue_run streaming conversation_id={} run_id={:?} leaf_id={}",
        conversation_id, resume.run_id, resume.leaf_id
    );
    tokio::spawn(async move {
        // Held to the task's end: its drop removes the generation from the
        // registry unconditionally (every exit path).
        let _guard = guard;

        match continue_advance(&state, &relay, resume, model_id, resolved_specs, generate_reasoning, &conversation_id)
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
                let response = ContinueResponse {
                    conversation_id,
                    run_id: result.run_id,
                    final_leaf,
                    completed: true,
                    reply: Some(result.final_text),
                    new_messages: result.nodes,
                    selected_path_variants,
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
                let response = ContinueResponse {
                    conversation_id,
                    run_id,
                    final_leaf,
                    completed: false,
                    reply: None,
                    new_messages: nodes,
                    selected_path_variants,
                };
                match serde_json::to_value(&response) {
                    Ok(value) => relay.send_final(value),
                    Err(e) => relay.send_error(format!("failed to serialize the continue completion: {e}")),
                };
            }
            Ok(ContinueOutcome::Stopped) => {
                // Stopped mid-advance (D5): the aborted round committed
                // nothing; the run ends at its current leaf (a resumable
                // state).
                relay.send_stopped();
            }
            Err(e) => {
                relay.send_error(e.to_string());
            }
        }
    });

    Ok(streaming_response(rx))
}

/// Form A: advance an EXISTING run (the request named a `run_id`). The leaf is
/// derived by walking DOWN the run chain from the head (the run's phase, D4),
/// then classified: a terminal A is rejected; a C or R leaf has its pending
/// set computed and its answers validated.
async fn form_a(
    state: &Arc<AppState>,
    conversation_id: &str,
    run_id: &str,
    payload: &ContinueRequest,
    cont_names: &HashSet<String>,
) -> AppResult<ContinueResume> {
    // 1. run_id contract: must be `'r_'`-prefixed (a run id, not a bare node
    // id). A bare node id is a 400 naming the offending value.
    let head_id = match run_id.strip_prefix("r_") {
        Some(h) => h.to_string(),
        None => return Err(AppError::ValidationError(format!("run_id must start with 'r_' (got {run_id})"))),
    };

    // 2. PK lookup of the head row. Not found → 404 naming the run_id (no
    // fallback).
    let head = sqlx::query!(
        "SELECT id, conversation_id, role, run_id, provisional FROM conversation_messages WHERE id = ?",
        head_id
    )
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::DatabaseError)?
    .ok_or_else(|| AppError::NotFound(format!("run head not found for run_id {run_id} (head id {head_id})")))?;

    // 3. Consistency (corruption): the head row's stored run_id must equal the
    // requested run_id exactly. A mismatch means the id was not this row's run
    // id — fail loudly, no fallback. EXCEPTION (plan 0102 DD1): a USER run's
    // head is the U node ITSELF (role 'user', `run_id` NULL — the head is the
    // branch point, not a run member); its run is addressed by `'r_' || U.id`.
    // Recognize that shape before the strict equality check.
    let is_user_run_head = head.role == "user" && head.run_id.is_none() && run_id == format!("r_{}", head.id).as_str();
    if !is_user_run_head && head.run_id.as_deref() != Some(run_id) {
        return Err(AppError::InternalError(anyhow::anyhow!(
            "run head {} has stored run_id {:?}, but the request named {} — id/run_id mismatch (corruption)",
            head.id,
            head.run_id,
            run_id
        )));
    }

    // 4. Conversation guard: the head must belong to the URL's conversation —
    // a cross-conversation id must not silently operate on the other
    // conversation. Checked before the leaf derivation so a cross-conversation
    // head is a 404 (not a 400 from a failed up-walk in the wrong
    // conversation).
    if head.conversation_id != conversation_id {
        return Err(AppError::NotFound(format!(
            "run {} (run_id {run_id}) is in conversation {}, not conversation {conversation_id}",
            head.id, head.conversation_id
        )));
    }

    // 4b. Plan 0123 Inc 4 op-guard: a provisional head is an in-flight branch
    // generation's placeholder (a quiet branch's head row, persisted at run
    // start with no final content). Advancing it would continue a half-run —
    // reject with the escape hatch (wait or stop the run).
    if head.provisional {
        return Err(AppError::ValidationError(format!(
            "cannot continue: run head {head_id} is a provisional node of an in-flight branch generation (it has no final content yet) — wait for it to complete or stop it (POST /conversations/{conversation_id}/stop)"
        )));
    }

    // 5. Derive the run's leaf (its phase, D4) by walking DOWN the run chain
    // from the head.
    let leaf_id = derive_run_leaf(state, conversation_id, &head.id).await?;

    // 6. Validate the dense bvcv against the leaf (up-walk to the root): the
    // viewed path must pass through the leaf. A miss is a 400, never a default.
    validate_dense_bvcv(
        state,
        conversation_id,
        &payload.branch_viewed_child_variant,
        PathCheck::TargetViewed(&leaf_id),
    )
    .await?;

    // 7. Fetch the leaf's row and classify it. `stop_reason` is read so a
    // truncated A leaf (plan 0099 D13 — the run stopped at the auto-continue
    // cap) can be told apart from a normally-completed terminal A.
    let leaf = sqlx::query!(
        "SELECT id, role, parent_message_id, stop_reason, provisional FROM conversation_messages WHERE id = ? AND conversation_id = ?",
        leaf_id,
        conversation_id
    )
    .fetch_one(&state.db)
    .await
    .map_err(AppError::DatabaseError)?;

    // Plan 0123 Inc 4 op-guard (defensive): a provisional leaf would mean the
    // run's chain includes an in-flight branch placeholder. The head check
    // above (4b) already rejects the quiet-branch shape where the head IS the
    // provisional row; this guards the invariant that a finalized head's
    // down-walk can never reach a provisional node.
    if leaf.provisional {
        return Err(AppError::ValidationError(format!(
            "cannot continue: run leaf {leaf_id} is a provisional node of an in-flight branch generation (it has no final content yet) — wait for it to complete or stop it (POST /conversations/{conversation_id}/stop)"
        )));
    }

    match leaf.role.as_str() {
        "assistant" => {
            // A truncated A leaf (plan 0099 D13): a token-limit stop reason
            // (`max_tokens` for Anthropic, `length` for OpenAI — both map to
            // `StopReason::MaxTokens`) means the run was cut off by the token
            // limit (the auto-continue cap was hit) and is RESUMABLE — an
            // explicit `continue` advances it (NOT bounded by the auto-continue
            // cap; it is a user action). Any other stop reason (a
            // normally-completed A) is terminal. The decision goes through the
            // canonical enum, never a hardcoded raw value.
            let is_max_tokens = match leaf.stop_reason.as_deref() {
                Some(raw) => matches!(StopReason::from_raw(raw)?, StopReason::MaxTokens),
                None => false,
            };
            if is_max_tokens {
                // A truncated A has no C, so no pending set and no answers — the
                // advance's next step is a fresh LLM round (continue_advance's
                // pending-empty branch), which re-injects the truncation notice
                // before re-invoking the LLM.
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
            // A C leaf: the pending set is the C's tool_uses (no R yet).
            let pending = compute_pending(state, &leaf_id, None).await?;
            // `None` (not a pure continuation pause) encodes as the empty vec.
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
            // An R leaf: the pending set is the R's parent C's tool_uses minus
            // the R's results, by tool_use_id.
            let c_id = leaf.parent_message_id.clone().ok_or_else(|| {
                AppError::InternalError(anyhow::anyhow!(
                    "run leaf R {leaf_id} has no parent_message_id (expected its parent C) — tree corruption"
                ))
            })?;
            let pending = compute_pending(state, &c_id, Some(&leaf_id)).await?;
            // `None` (not a pure continuation pause) encodes as the empty vec.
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

/// Form B: a run_id-less continue — the run has not started; its leaf resolves
/// to a U with no run-head children: either a childless U (the run's first
/// resumable row, D4) or a chat-flow synthetic notice (run_id NULL) under such
/// a U (the `[U, N]` "user run" unit — the run starts from the U, preserving
/// the notice; the head hangs off the notice, the chat-flow shape). The run's
/// head is minted from the first round the advance produces (`'r_' || head id`).
async fn form_b(state: &Arc<AppState>, conversation_id: &str, payload: &ContinueRequest) -> AppResult<ContinueResume> {
    // `PathCheck::SelectedPath` walks root→down following the payload and
    // returns the path. Check 2 (the dense contract) guarantees a U leaf has
    // no children, so the viewed leaf being a U implies it is childless (the
    // run's first resumable row); and the walk descends a non-U node only via
    // its unique child, so the viewed leaf being a non-U (a notice) implies it
    // is childless too (no run has started under it).
    let validated =
        validate_dense_bvcv(state, conversation_id, &payload.branch_viewed_child_variant, PathCheck::SelectedPath)
            .await?;
    let selected_path = validated.selected_path.ok_or_else(|| {
        AppError::InternalError(anyhow::anyhow!(
            "continue: validator returned no selected path despite PathCheck::SelectedPath"
        ))
    })?;

    // Plan 0123 Inc 4 op-guard: the viewed path is the continue's target, so it
    // must not contain a provisional node — an in-flight branch generation's
    // placeholder has no final content to continue from. A provisional node is
    // always a LEAF, so scanning the path for one is a complete test.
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

    // The viewed leaf must resolve to a startable U: the childless U itself, a
    // chat-flow notice (run_id NULL) whose parent is such a U, or the user-run
    // N (a run member, run_id = 'r_' || U.id, a synthetic child of U) whose
    // parent is such a U with no assistant-run children yet. `start_leaf` is
    // the node the new head hangs off: the U in the first case, the notice in
    // the other two (the chat-flow shape `U -> N -> head` and the user-run
    // shape `U -> N -> head`).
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
                // A run_id-less synthetic is a chat-flow notice (a run-boundary
                // node, NOT a run member). Its parent must be a user node U with
                // no run-head children yet (the run has not started).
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
                // The U must have no run-head children — otherwise a run has
                // already started off it.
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
                // The user-run N (a run MEMBER, run_id = 'r_' || U.id, a
                // synthetic child of U): the user run's first resumable row.
                // The run has not started yet iff N has no assistant-run
                // children (plan 0102 task 3).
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
                // The user run has already started iff N carries an assistant-run
                // child. Count N's children holding a run_id other than the user
                // run's own — the user-run N is excluded from this "already
                // started" count.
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
    // A start has no head, so no pending and no answers.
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

/// Walk DOWN the run chain from the head to the run's leaf (D4): the last
/// run-internal node before a childless point or the terminal A's child (the
/// next turn's U). A run chain is `head, [C, R, …], A` with each node a single
/// (variant 0) child of its parent, so the walk is unambiguous; a node with >1
/// children is corruption. Returns the leaf's id.
async fn derive_run_leaf(state: &Arc<AppState>, conversation_id: &str, head_id: &str) -> AppResult<String> {
    // A run chain is short (bounded by MAX_ROUNDS per advance); this is a
    // safety net against a corrupted cycle, not an expected bound.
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
                // The unique child: descend into a run-internal node; stop when
                // it is the next turn's U (the run's terminal A's child).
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

/// The pending tool_uses for a run leaf: the parent C's tool_uses (in the C's
/// order) minus the R's results, by tool_use_id. `c_id` is the C (the leaf
/// itself when the leaf is a C, the R's parent when the leaf is an R); `r_id`
/// is the R (`None` when the leaf is a C — the R doesn't exist yet). Reads the
/// C's (and R's, if any) content from the DB.
async fn compute_pending(
    state: &Arc<AppState>,
    c_id: &str,
    r_id: Option<&str>,
) -> AppResult<Vec<(String, String, serde_json::Value)>> {
    let c_row = sqlx::query!("SELECT content FROM conversation_messages WHERE id = ?", c_id)
        .fetch_one(&state.db)
        .await
        .map_err(AppError::DatabaseError)?;
    let c_uses: Vec<(String, String, serde_json::Value)> = decode_content(&c_row.content)?
        .into_iter()
        .filter_map(|b| match b {
            ContentBlock::ToolUse { id, name, input } => Some((id, name, input)),
            _ => None,
        })
        .collect();
    let Some(r_id) = r_id else {
        return Ok(c_uses);
    };
    let r_row = sqlx::query!("SELECT content FROM conversation_messages WHERE id = ?", r_id)
        .fetch_one(&state.db)
        .await
        .map_err(AppError::DatabaseError)?;
    let r_ids: HashSet<String> = decode_content(&r_row.content)?
        .into_iter()
        .filter_map(|b| match b {
            ContentBlock::ToolResult { tool_use_id, .. } => Some(tool_use_id),
            _ => None,
        })
        .collect();
    Ok(c_uses.into_iter().filter(|(id, _, _)| !r_ids.contains(id)).collect())
}

/// Validate the request's `answers` against the leaf's pending set and, when
/// the leaf is a PURE continuation pause (the pending set is one or more
/// continuation tool_uses and nothing else), build the answers' `tool_result`
/// blocks (one per entry). Returns `None` when no answers are expected (the
/// leaf is not a pure continuation pause). Rejections name the actual leaf
/// state (no silent fallbacks).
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
        // A pure continuation pause: at least one answer is REQUIRED — each
        // entry answers a DISTINCT pending continuation tool_use (a partial
        // batch leaves the rest pending: the run re-pauses after the merge).
        if payload.answers.is_empty() {
            return Err(AppError::ValidationError(format!(
                "the leaf is a continuation pause awaiting answers (the pending continuation tool_use id(s): {}); provide `answers[].tool_use_id`",
                cont_ids.join(", ")
            )));
        }
        // Each entry's tool_use_id must match one of the pending
        // continuation tool_uses, and no two entries may answer the same
        // tool_use.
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
                content: answer.content.clone(),
                is_error: false,
            });
        }
        Ok(Some(blocks))
    } else {
        // Not a pure continuation pause: answers are REJECTED (naming the
        // actual leaf state).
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
