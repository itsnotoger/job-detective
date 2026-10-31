//! The continue advance driver (plan 0099 inc 2, D4 / D5 / D6 / D8 / O6):
//! `continue_advance` advances an EXISTING run at its leaf — persist a
//! continuation answer, or execute the pending non-continuation tools (D8
//! unit 2) — then the advance loop (LLM rounds) until a terminal A or a
//! continuation pause. Lived in `tool_loop.rs`; extracted in plan 0077 pass
//! 10. The shared persistence + LLM-input plumbing it builds on lives in
//! `super::persist`.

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
use crate::llm::{call_llm, LlmCallParams, StopReason};
use crate::models::{ApiConversationMessage, ChainNode};
use crate::tools::ToolSpec;
use crate::tree;
use std::collections::HashSet;
use std::sync::Arc;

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
    /// The continuation answers (a `tool_result` block per answered pending
    /// continuation `tool_use`) when the leaf is a pure continuation pause
    /// (the caller validated each entry: a distinct tool_use_id matching a
    /// pending continuation tool_use). Empty otherwise.
    pub answers: Vec<ContentBlock>,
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
/// new continuation point (chained, still resumable), or it was stopped
/// mid-advance (plan 0111 Inc 4, D5 — the committed units survive, D3).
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
    /// The advance was stopped mid-flight (plan 0111 Inc 4, D5): the in-flight
    /// LLM round was aborted (nothing of it committed) and the run ends at its
    /// current leaf (a resumable state).
    Stopped,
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
    relay: &GenRelay,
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
    // Content commit: bump the conversation's markers in this transaction
    // (plan 0111 Inc 3, D4) — the continue start's head is a content commit.
    crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
    // Node-level pair (plan 0124 Inc 1): the head is a freshly created node
    // committing in this transaction, so bump it alongside the conversation.
    crate::db::bump_node_revision(&mut tx, &head.id).await?;
    tx.commit().await.map_err(AppError::DatabaseError)?;
    let row = fetch_relay_row(state, &head.id).await?;
    relay.send_message(&row);
    Ok((row, run_id))
}

/// The continue advance driver (plan 0099 D4 / D5 / D6 / D8 / O6). Advances an
/// EXISTING run at its leaf (the run's phase, D4): it does the leaf's next step
/// — persist a continuation answer, or execute the pending non-continuation
/// tools (D8 unit 2) — then the advance loop (LLM rounds) until the run reaches
/// a terminal A or a continuation pause. Each unit is committed before its
/// relay (D8), so a stop (plan 0111 Inc 4, D5) aborts the in-flight LLM round
/// (mid-unit, via `select`) and halts the advance at the next unit boundary
/// with all prior units intact (D3), and a mid-advance death just leaves a new
/// resumable leaf (D4).
pub async fn continue_advance(
    state: &Arc<AppState>,
    relay: &GenRelay,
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
            if relay.is_stopped() {
                return Ok(ContinueOutcome::Stopped);
            }
            nodes.push(n_row);
            (n_id, new_in)
        } else {
            (resume.leaf_id.clone(), build_llm_input(state, &resume.leaf_id, &resolved_specs).await?)
        }
    } else if !resume.answers.is_empty() {
        // Pure continuation pause: the pending set is exactly the
        // continuation tool_use(s), and the caller validated the answers
        // (one per answered pending continuation tool_use — a partial batch
        // leaves the rest pending). Persist them to the R (CREATE if the leaf
        // is a C, UPDATE if an R), then advance — or pause again if the
        // answers left other continuation tool_uses still pending (a chained
        // pause).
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
        let r_blocks = merge_r_blocks(&c_uses, existing, &resume.answers);
        // The answered tool_use(s) and their answer contents (the
        // tool_results that resume the pause). A non-tool_result answer here
        // is corruption — a loud error, never a silent default.
        let mut answered: Vec<(String, String)> = Vec::with_capacity(resume.answers.len());
        for answer in &resume.answers {
            let (answered_tu_id, answered_content) = match answer {
                ContentBlock::ToolResult { tool_use_id, content, .. } => (tool_use_id.clone(), content.clone()),
                other => {
                    return Err(AppError::InternalError(anyhow::anyhow!(
                        "continue: a continuation answer must be a tool_result block, got {other:?} (corruption)"
                    )))
                }
            };
            answered.push((answered_tu_id, answered_content));
        }
        // D4 (plan 0109 inc 3): if an answered tool is a
        // calibration-recording continuation tool, the recorded row's id is
        // stamped into that answered tool_result's content — a metadata line
        // on a NEW LINE, `{content}\n(question_id: {q_id})` — so the
        // persisted R carries the exact id the model later queries
        // `get_question` by (D3). The stamps are computed BEFORE the
        // transaction so the stamped R and the row INSERTs below land in the
        // SAME transaction (atomic: a failure rolls both back, so the
        // transcript and the library never diverge; the N rows of one batched
        // continue are all-or-nothing, plan 0115 Inc 0). Invariants: the
        // library row's `answer` column stays the VERBATIM answer (D10 — the
        // stamp never enters the library; a skip stores the skip signal
        // `[skipped]` exactly as sent), and wire = DB (the stamp lives only
        // in the R's tool_result, which is what the model sees). One row per
        // answered tool_use: `compute_pending` excludes already-answered
        // ids, so a re-`continue` of the same id 400s before reaching here —
        // no duplicate rows on re-processing.
        let mut stamped = r_blocks.clone();
        // One record per calibration tool_use answered in this batch:
        // (row id, question, the VERBATIM answer content — the stamp never
        // enters the library, D10).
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
                    // The answered result is always in `stamped`
                    // (`merge_r_blocks` merged it in from `answers`) — a
                    // miss is corruption, loud not silent.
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
                    *content = format!("{content}\n(question_id: {q_id})");
                    recorded.push((q_id, question.to_string(), answered_content.clone()));
                }
            }
        }
        let mut tx = state.db.begin().await?;
        let r_id =
            persist_r_in_tx(&mut tx, conversation_id, &c_id, resume.r_id.as_deref(), &stamped, run_id_str).await?;
        // Record-on-answer (plan 0048 D3): the row INSERTs land in the SAME
        // transaction as the stamped R persist (atomic — a failure here rolls
        // the R back too; the batch's N rows are all-or-nothing, plan 0115
        // Inc 0). The question comes from each answered tool_use's `question`
        // input; the answer is the tool_result content verbatim (the D4 stamp
        // lives only in the R — never in the library). `created_by` (plan
        // 0122 Inc 1) is stamped with the run's model id — server-side,
        // authoritative provenance (the model that generated the answer).
        for (q_id, question, answer) in recorded {
            sqlx::query!(
                "INSERT INTO calibration_questions (id, question, answer, created_by) VALUES (?, ?, ?, ?)",
                q_id,
                question,
                answer,
                &model_id
            )
            .execute(&mut *tx)
            .await
            .map_err(AppError::DatabaseError)?;
        }
        // Content commit: bump the conversation's markers in this transaction
        // (plan 0111 Inc 3, D4) — the continuation answer is a content commit.
        crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
        // Node-level pair (plan 0124 Inc 1): the R node's content changed in
        // this transaction (insert or in-place merge), so bump it alongside
        // the conversation.
        crate::db::bump_node_revision(&mut tx, &r_id).await?;
        tx.commit().await.map_err(AppError::DatabaseError)?;
        let r_row = fetch_relay_row(state, &r_id).await?;
        relay.send_message(&r_row);
        if relay.is_stopped() {
            return Ok(ContinueOutcome::Stopped);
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
            // The pending set is continuation-only, but no answers were supplied —
            // the caller's answers-required check should have rejected this. A
            // loud invariant violation, not a silent pause.
            return Err(AppError::InternalError(anyhow::anyhow!(
                "continue: leaf {} is a pure continuation pause but the request carried no answers (corruption)",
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
        // Content commit: bump the conversation's markers in this transaction
        // (plan 0111 Inc 3, D4) — the non-continuation tool round is a content
        // commit.
        crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
        // Node-level pair (plan 0124 Inc 1): the R node's content changed in
        // this transaction (insert or in-place merge), so bump it alongside
        // the conversation.
        crate::db::bump_node_revision(&mut tx, &r_id).await?;
        tx.commit().await.map_err(AppError::DatabaseError)?;
        let r_row = fetch_relay_row(state, &r_id).await?;
        relay.send_message(&r_row);
        if relay.is_stopped() {
            return Ok(ContinueOutcome::Stopped);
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
            // Content commit: bump the conversation's markers in this
            // transaction (plan 0111 Inc 3, D4) — the staleness notice is a
            // run-member content commit.
            crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
            // Node-level pair (plan 0124 Inc 1): the notice is a freshly
            // created node committing in this transaction, so bump it
            // alongside the conversation.
            crate::db::bump_node_revision(&mut tx, &n_id).await?;
            tx.commit().await.map_err(AppError::DatabaseError)?;
            let n_row = fetch_relay_row(state, &n_id).await?;
            relay.send_message(&n_row);
            if relay.is_stopped() {
                return Ok(ContinueOutcome::Stopped);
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
        // Stopped at a prior unit boundary (D5): the committed units survive;
        // the caller sends the terminal stopped line.
        if relay.is_stopped() {
            return Ok(ContinueOutcome::Stopped);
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
                    model: &model_id,
                    messages: &in_messages,
                    tools: &resolved_specs,
                    generate_reasoning,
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
            if relay.is_stopped() {
                return Ok(ContinueOutcome::Stopped);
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
                if relay.is_stopped() {
                    return Ok(ContinueOutcome::Stopped);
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
        if relay.is_stopped() {
            return Ok(ContinueOutcome::Stopped);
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
        // Content commit: bump the conversation's markers in this transaction
        // (plan 0111 Inc 3, D4) — the advance-loop tool round is a content
        // commit.
        crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
        // Node-level pair (plan 0124 Inc 1): the R node's content changed in
        // this transaction (insert or in-place merge), so bump it alongside
        // the conversation.
        crate::db::bump_node_revision(&mut tx, &r_id).await?;
        tx.commit().await.map_err(AppError::DatabaseError)?;
        let r_row = fetch_relay_row(state, &r_id).await?;
        relay.send_message(&r_row);
        if relay.is_stopped() {
            return Ok(ContinueOutcome::Stopped);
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
