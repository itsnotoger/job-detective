use crate::content::ContentBlock;
use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::generation::{streaming_response, GenRelay, GenerationGuard};
use crate::handlers::bvcv::{validate_dense_bvcv, PathCheck};
use crate::handlers::chat::fetch_history;
use crate::handlers::provisional;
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
use tracing::{debug, error};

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
/// synthetic notice node N is placed under the U node at the next dense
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
///
/// Provisional node (plan 0123 Inc 4, Option B): at RUN START (before the
/// generation is registered) the run persists its not-yet-answered node
/// flagged `provisional` — quiet: the head slot itself (a pre-generated head
/// id, empty content, a known stop reason); stale: the notice slot (final
/// content, a pre-generated notice id) — and repoints the branch point's
/// stored bvcv, all in one transaction. The run's `persist_head` PROMOTES
/// the row (clears the flag, fills the final fields); a failed or stopped
/// run that never promoted it rolls it back (delete + branch-point re-pack),
/// and a backend restart sweeps leftovers. While provisional the row is a
/// leaf: branch/fork/continue reject a target (or viewed/selected path) that
/// touches it (400), and the frontend renders it with chrome hidden and
/// adopts it by id from the status line (the client-side placeholder mint is
/// retired).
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

    // 4. The branch point: the nearest user ancestor of the head within
    // distance 1 (plan 0078 B). A head's direct parent is either a U node
    // (role='user') or a synthetic notice (the staleness notice, or the 0089
    // D1 insight kind notice — the shape U → N → head); in the latter case the
    // notice's parent MUST be a U node (chat-kind / staleness-under-U, pre-DD3)
    // or a verified synthetic user-run-member N (the DD5 shape U → N_user →
    // N_stal → head, plan 0103 DD-B — N_user's run_id is the user run's id,
    // 'r_'||<U>.id, and its parent is the U). Anything deeper, missing, or of
    // any other role is corruption — fail loudly, no fallbacks.
    let branch_point_id: String = if head.role == "user" {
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
            // Chat-kind: the head hangs directly off the U. The branch point is
            // the U (byte-identical to pre-DD3 — no N exists).
            head_parent.id.clone()
        } else if head_parent.role == "synthetic" {
            // Synthetic notice (kind or staleness): the notice's parent is the
            // U node — or, in the DD5 shape (plan 0103 DD-B), a synthetic
            // user-run-member N (the kind notice N_user under the U).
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
            // The DD5 gate (plan 0103 DD-B): the notice's parent is accepted iff
            // it is a U node (chat-kind / staleness-under-U, pre-DD3), OR a
            // VERIFIED synthetic user-run-member N (the DD5 shape U → N_user →
            // N_stal → head): a synthetic whose run_id is the user run's id
            // ('r_' || <grandparent>.id) whose parent (the grandparent) is a U
            // node. The grandparent lookup is lazy — performed only in the
            // synthetic case — and is the same verified run_id discriminator
            // used elsewhere (bvcv.rs / tool_loop.rs), not an id/position
            // whitelist. Any other role, or a synthetic that fails the check,
            // is corruption — fail loudly, no fallbacks.
            match notice_parent.role.as_str() {
                "user" => {
                    // Chat-kind / staleness-under-U (pre-DD3): the branch point
                    // is the U (resolved below via is_user_run_n).
                }
                "synthetic" => {
                    // DD5: verify the notice's parent is a user-run-member N.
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
            // Plan 0102 DD3: a user-run-member N (insight kind notice,
            // run_id = 'r_'||U.id, parent a U node) IS the branch point — the
            // new head hangs off the N (a sibling of the old head), so the
            // post-branch shape is U → N → {A1, A2}. A staleness / branch-flow
            // notice (run_id = 'r_'||<head>.id, NOT 'r_'||U.id) is not a branch
            // point — the branch point stays the U (the new head hangs off a
            // fresh notice under the U), byte-identical to pre-DD3. For the
            // DD5 re-branch (plan 0103 DD-B) the head's notice is a staleness
            // notice (run_id = 'r_'||<head>.id) under the kind notice N_user:
            // is_user_run_n is false (the staleness notice is NOT a member of
            // N_user's user run), so the branch point is N_user itself, and the
            // re-generated run hangs off a fresh N_stal2 under N_user (the
            // re-fire, plan 0103 DD-F).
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
    // is a 400, never a default. The validated rows are kept for the
    // provisional-node guard below (plan 0123 Inc 4).
    let validated = validate_dense_bvcv(
        &state,
        &conversation_id,
        &payload.branch_viewed_child_variant,
        PathCheck::TargetViewed(head.id.as_str()),
    )
    .await?;

    // 7. Build the history path: walk UP from the BRANCH POINT along the parent
    // chain — pure topology. The current run's chain lives BELOW the branch
    // point, so walking from the branch point (not the head) keeps the entire
    // run being re-generated out of the history. For a chat-kind / staleness
    // branch the branch point is the U node; for an insight branch (plan 0102
    // DD3) it is the user-run-member kind notice N — so the history includes
    // the notice (the common ancestor of every run under the user turn) and
    // the new head is parented under it. The DB's stored bvcv lags client-only
    // navigation and must not select the path; the payload just validated in
    // step 6 proved this path is the viewed one.
    let path = tree::walk_up_to_root(&state.db, &branch_point_id).await?;
    let history = fetch_history(&state, &path).await?;

    // 7c. Plan 0123 Inc 4 (Option B): a provisional node (an in-flight branch
    // run's run-start placeholder) is ALWAYS a leaf until promoted — it
    // cannot sit ON the viewed path (nothing hangs below it), but the TARGET
    // can be one (a client addressing the provisional node's run_id —
    // self-referencing during the window, plan 0123 Inc 5, S7 — resolves to
    // the provisional row). Check both against the validated rows; a hit is a
    // 400 naming the node.
    let mut guard_ids: Vec<&str> = path.iter().map(|id| id.as_str()).collect();
    guard_ids.push(head.id.as_str());
    if let Some(prov_id) = provisional::find_provisional(&validated.rows, &guard_ids) {
        return Err(AppError::ValidationError(format!(
            "cannot branch: node {prov_id} is a provisional node of an in-flight branch generation (it has no final content yet) — wait for it to complete or stop it (POST /conversations/{conversation_id}/stop)"
        )));
    }

    // 7b. 0078 B staleness scan: the branch re-generates the run from the same
    // viewed path, so this history (root→U inclusive) IS the scan input —
    // sibling runs' markers below U are correctly excluded. A stale app
    // produces a notice that is spliced after U in the model input (below)
    // and persisted at RUN START as the provisional node's slot (plan 0123
    // Inc 4, Option B — the pre-0123 "after the LLM call succeeds" divergence
    // E is retired: the row is live, flagged provisional, from run start).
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
    // Plan 0089 D1 v3 + 0102 DD3: the insight kind notice is a DB row (rendered
    // from the tree via build_messages when it is on the walked path). For an
    // insight branch (step 7) the branch point is the kind notice N, so the
    // walk INCLUDES it — the notice is the common ancestor of every run under
    // the user turn, and the new head is parented UNDER it (sibling of the old
    // head), keeping the notice on the visible path of every branch. For a
    // chat-kind branch the branch point is the U (no N exists), so the notice
    // never lands in the history. No re-insertion here in either case.
    let messages = build_messages(&state, &shaped, None).await?;

    // 10. Plan 0099 inc 1 (D8 per-unit persistence + O2 relay): the run is
    // driven by a spawned task that persists and relays each atomicity unit as
    // it lands. For a branch there is NO unit 0 — the run's U node pre-exists.
    // The first head unit (inside run_tool_loop) PROMOTES the run's
    // provisional node (below) in ONE transaction; each subsequent tool round
    // is its own C unit and (tools + R) unit. Pre-stream validation above
    // keeps its HTTP status codes; mid-run failures and the completion are
    // relayed as NDJSON lines.
    //
    // Plan 0123 Inc 4 (Option B): at RUN START the run persists its
    // not-yet-answered node flagged `provisional` and repoints the branch
    // point's stored bvcv, in ONE transaction:
    // - quiet: the provisional row IS the head slot (a pre-generated head id,
    //   empty content, a known stop reason — the role-based CHECK requires it);
    // - stale: the provisional row is the branch-flow NOTICE slot (final
    //   content, a pre-generated notice id). Its run_id is SELF-REFERENCING
    //   (r_<own id>) during the provisional window — the uniform invariant
    //   (plan 0123 Inc 5, S7): a provisional node's run_id always names an
    //   existing row, itself — and `persist_head`'s promotion re-points it to
    //   the new run's id (r_<head id>) in the same transaction.
    // The generation is registered FIRST (a 409 can never leave an unowned
    // provisional row — a persist failure below removes the just-registered
    // entry, and no guard has been created yet to roll the row back); the
    // committed row (the load shape) is then fetched for the status line: the
    // frontend adopts the node by id from it (the client-side mint is retired).
    // `persist_head` promotes the row; a failed/stopped run rolls it back
    // (delete + branch-point re-pack) — explicitly before its terminal line
    // is relayed, with the drop guard as the backstop for other exits.
    let head_id = uuid::Uuid::new_v4().to_string();
    let provisional_node_id: String = match &notice {
        Some(_) => uuid::Uuid::new_v4().to_string(),
        None => head_id.clone(),
    };
    // Plan 0123 Inc 5 (S7): SELF-REFERENCING during the provisional window —
    // it names the provisional node itself (an existing row), never a
    // not-yet-born head. Quiet: `provisional_node_id == head_id`, so the
    // value is byte-identical to the old `r_{head_id}`; stale: the notice
    // carries `r_<own id>` and is re-pointed to `r_{head_id}` by
    // `persist_head`'s promotion in the same transaction.
    let run_id = format!("r_{provisional_node_id}");
    // Plan 0111 Inc 4 (D6): the generation is registered BEFORE the
    // provisional persist — `rx` is the FIRST (pre-spawn) broadcast receiver
    // serving the original request's body; a second generation for the same
    // conversation is a 409 Conflict. Registering first means a 409 can never
    // leave an unowned provisional row: if the persist below fails, the
    // just-registered entry is removed (no guard was created, so nothing can
    // roll a row back — and none was written). The drop guard removes the
    // registry entry on every task exit path and rolls the node back if it
    // was never promoted (the backstop for exits the run task does not go
    // through, e.g. panics).
    let (gen, rx) = state.generations.insert(&conversation_id).map_err(AppError::Conflict)?;
    // Persist the provisional node (and repoint the branch point's stored
    // bvcv) in one transaction; on failure remove the just-registered
    // generation so no unowned row / entry is left (no guard exists to roll
    // anything back yet — the failed INSERT committed nothing).
    //
    // Plan 0123 Inc 6 (X7): the SOURCE sibling variant — the child the user was
    // viewing under the branch point BEFORE this branch. The payload's bvcv
    // (validated in step 6) is authoritative: the DB's stored bvcv lags
    // client-only navigation. A leaf branch point (no viewed child before the
    // branch) has no key → 0 (the re-pack drops the key).
    let source_variant: i64 = payload.branch_viewed_child_variant.get(&branch_point_id).copied().unwrap_or(0);
    let (provisional_variant, provisional_row) = match provisional::persist_branch_provisional_node(
        &state,
        &branch_point_id,
        &conversation_id,
        &provisional_node_id,
        &run_id,
        notice.as_ref(),
        source_variant,
    )
    .await
    {
        Ok(v) => v,
        Err(e) => {
            state.generations.remove(&conversation_id);
            return Err(e);
        }
    };
    let relay = GenRelay::with_provisional_node(gen, provisional_row);
    let guard = GenerationGuard::with_provisional_node(
        state.generations.clone(),
        conversation_id.clone(),
        state.db.clone(),
        provisional_node_id.clone(),
    );
    // The documented default (plan 0052): an absent toggle means "on".
    let generate_reasoning = payload.generate_reasoning.unwrap_or(true);

    debug!("branch_message streaming conversation_id={} run_id={}", conversation_id, payload.run_id);
    tokio::spawn(async move {
        // Held to the task's end: its drop removes the generation from the
        // registry unconditionally (every exit path).
        let _guard = guard;

        match run_tool_loop(
            &state,
            &relay,
            RunInput { model_id, messages, tools: resolved_specs, generate_reasoning },
            &conversation_id,
            FirstNodePlacement::Branch {
                branch_point_id: branch_point_id.clone(),
                notice: notice.clone(),
                bvcv: payload.branch_viewed_child_variant.clone(),
                // Plan 0123 Inc 4 (Option B): the run-start provisional node —
                // persist_head PROMOTES it (same id in the quiet case, same
                // variant in both). `provisional_node_id` is cloned so the
                // original survives for the Stopped/Err-arm rollbacks below.
                provisional_node_id: provisional_node_id.clone(),
                provisional_variant,
                head_id,
            },
        )
        .await
        {
            Ok(RunOutcome::Completed(result)) => {
                // The branch point's post-op variant (the repointed value
                // persist_head computed and persisted to the DB). A branch run
                // always returns Some; a missing value is a loud invariant
                // violation, not a default.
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
                // The response's post-op dense bvcv map: the payload with the
                // branch point repointed to the new branch's topmost child (==
                // the map persist_head persisted to the DB — the view now follows
                // the new branch). The branch point already had a key (it had ≥1
                // child — the old head), so the insert overwrites it. No interior
                // keys: run-internal rows and a non-branch-point notice never
                // carry a key.
                let mut branch_viewed_child_variant: HashMap<String, i64> = payload.branch_viewed_child_variant.clone();
                branch_viewed_child_variant.insert(branch_point_id.clone(), next_variant);
                let response = BranchResponse {
                    conversation_id,
                    run_id: result.run_id,
                    assistant_message_id: result.final_node_id,
                    parent_message_id: Some(branch_point_id.clone()),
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
            Ok(RunOutcome::Paused { run_id, branch_viewed_variant, nodes }) => {
                // The branch run paused at a continuation C-leaf (D6): a
                // resumable leaf, not a completion — the reply is null (no final
                // text yet) and the assistant node is the pause leaf (the C, or
                // the R after a mixed round). The branch point's post-op variant
                // is set (persist_head repointed it); a missing value is a loud
                // invariant violation, not a default.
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
                // The response's post-op dense bvcv map: the payload with the
                // branch point repointed to the new branch's topmost child (==
                // the map persist_head persisted to the DB — the view now follows
                // the new branch).
                let mut branch_viewed_child_variant: HashMap<String, i64> = payload.branch_viewed_child_variant.clone();
                branch_viewed_child_variant.insert(branch_point_id.clone(), next_variant);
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
                // Stopped mid-run (D5): the aborted round committed nothing;
                // the run ends at its current leaf (a resumable state).
                // Plan 0123 Inc 4 (Option B): the run never promoted its
                // provisional node — roll it back (delete + branch-point
                // re-pack) BEFORE the terminal line is relayed, so a
                // post-stop sync sees the pre-branch state (the drop guard's
                // spawned rollback is the backstop for other exits; here it
                // is an idempotent no-op).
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
                // Plan 0123 Inc 4 (Option B): a mid-run failure never promoted
                // the provisional node — roll it back BEFORE the error line is
                // relayed (same contract as the Stopped arm; idempotent if the
                // node was already promoted or rolled back).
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
