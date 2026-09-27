use axum::{Json, extract::{Path, State}};
use std::collections::HashMap;
use std::sync::Arc;
use tracing::debug;
use crate::content::ContentBlock;
use crate::db::AppState;
use crate::error::AppResult;
use crate::handlers::bvcv::{validate_dense_bvcv, PathCheck};
use crate::handlers::chat::fetch_history;
use crate::handlers::tool_loop::run_tool_loop;
use crate::llm::{build_messages, insert_insight_kind_notice};
use crate::models::{BranchRequest, BranchResponse, MessageNode};
use crate::tools::{specs_for, ToolSpec};
use crate::tree;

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
) -> AppResult<Json<BranchResponse>> {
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
    .ok_or_else(|| crate::error::AppError::NotFound(format!(
        "run head not found for run_id {} (head id {})",
        payload.run_id, head_id
    )))?;

    // 3. Consistency (corruption check): the head row's stored run_id must
    // equal the requested run_id exactly. A mismatch means the id was not this
    // row's run id — fail loudly, no fallback.
    if head.run_id.as_deref() != Some(payload.run_id.as_str()) {
        return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
            "run head {} has stored run_id {:?}, but the request named {} — id/run_id mismatch (corruption)",
            head.id, head.run_id, payload.run_id
        )));
    }

    // 4. The branch point is the run's U node: the nearest user ancestor of
    // the head within distance 1 (plan 0078 B). A head's direct parent is
    // either a U node (role='user') or a synthetic staleness notice (the
    // branch-flow shape U → N → head); in the latter case the notice's
    // parent MUST be the U node. Anything deeper, missing, or of any other
    // role is corruption — fail loudly, no fallbacks.
    let head_parent_id = head.parent_message_id.as_ref().ok_or_else(|| {
        crate::error::AppError::InternalError(anyhow::anyhow!(
            "run head {} (run_id {}) has no parent_message_id (expected a U node or a staleness notice)",
            head.id, payload.run_id
        ))
    })?;
    let head_parent = sqlx::query!(
        "SELECT id, role, parent_message_id FROM conversation_messages WHERE id = ?",
        head_parent_id
    )
    .fetch_optional(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?
    .ok_or_else(|| crate::error::AppError::InternalError(anyhow::anyhow!(
        "run head {}'s parent {} not found",
        head.id, head_parent_id
    )))?;
    let u_id: String = if head_parent.role == "user" {
        head_parent.id.clone()
    } else if head_parent.role == "synthetic" {
        // Branch-flow notice: the notice's parent is the U node.
        let notice_parent_id = head_parent.parent_message_id.as_ref().ok_or_else(|| {
            crate::error::AppError::InternalError(anyhow::anyhow!(
                "run head {}'s parent is staleness notice {} but the notice has no parent_message_id (expected the run's U node)",
                head.id, head_parent.id
            ))
        })?;
        let notice_parent = sqlx::query!(
            "SELECT id, role FROM conversation_messages WHERE id = ?",
            notice_parent_id
        )
        .fetch_optional(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?
        .ok_or_else(|| crate::error::AppError::InternalError(anyhow::anyhow!(
            "staleness notice {}'s parent (U node) {} not found",
            head_parent.id, notice_parent_id
        )))?;
        if notice_parent.role != "user" {
            return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
                "run head {}'s parent is staleness notice {} whose parent {} has role '{}' — the notice's parent must be a U node (role 'user')",
                head.id, head_parent.id, notice_parent.id, notice_parent.role
            )));
        }
        notice_parent.id.clone()
    } else {
        return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
            "run head {}'s parent {} has role '{}' — a head's parent must be a U node (role 'user') or a synthetic staleness notice",
            head.id, head_parent.id, head_parent.role
        )));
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
    let notice: Option<Vec<ContentBlock>> =
        crate::staleness::compute_notice(&state, &history).await?;

    // 8. Resolve the enabled tool set for the new run (mirrors chat.rs). None
    // or empty → a single text A run. An unknown name is a validation error
    // (specs_for names it) — never a silent drop.
    let model_id = crate::db::get_conversation_model_id(&state.db, &conversation_id).await?;
    // Plan 0089 D1: the conversation's kind — a branch requires a head row in
    // THIS conversation (steps 2 and 5 above), so the conversation must exist;
    // a failed fetch is a real DB error, not a default. It selects whether
    // insert_insight_kind_notice splices the ephemeral kind notice after the
    // first user message of the outgoing request (shaped-level, never
    // persisted; the system prompt is unchanged for every kind).
    let kind = sqlx::query_scalar!(
        "SELECT kind FROM conversations WHERE id = ?",
        &conversation_id
    )
    .fetch_one(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;
    let resolved_specs: Vec<ToolSpec> = match &payload.tools {
        Some(names) if !names.is_empty() => specs_for(names)?,
        _ => Vec::new(),
    };

    // 9. Build messages array with system prompt + user background + history.
    // Empty offered set -> prior-turn tool nodes are excluded from LLM input
    // (request shaping only — the DB tree is untouched).
    let mut shaped: Vec<(String, String, Vec<ContentBlock>)> = if resolved_specs.is_empty() {
        history
            .iter()
            .filter(|(role, _, _)| !matches!(role.as_str(), "tool_use" | "tool_result"))
            .cloned()
            .collect()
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
    // Plan 0089 D1: the ephemeral kind notice (insight only) is spliced right
    // after the FIRST user message — shaped-level, never persisted. The
    // branch history ends at the viewed U node, so the anchor exists.
    insert_insight_kind_notice(&mut shaped, &kind)?;
    let messages = build_messages(&state, &shaped, None).await?;

    // 10. Run the shared tool loop: the full new run (head → … → final text).
    // The documented default (plan 0052): an absent toggle means "on".
    let generate_reasoning = payload.generate_reasoning.unwrap_or(true);
    let (final_text, run_tail) =
        run_tool_loop(&state, &model_id, messages, resolved_specs, generate_reasoning, &conversation_id).await?;

    // 11. Transaction: max_variant SELECT (inside the tx — it must see
    // uncommitted state for max+1 consistency; the UNIQUE
    // (parent_message_id, variant) constraint is the concurrency backstop),
    // the run-tail INSERTs, and the bvcv persist loop. A mid-sequence failure
    // rolls back via `Transaction: Drop` (no explicit rollback).
    let mut tx = state.db.begin().await?;

    // The new head is a sibling of the old head under the U node: its variant
    // is one past the U node's current max child variant.
    let max_variant = sqlx::query_scalar!(
        "SELECT COALESCE(MAX(variant), 0) FROM conversation_messages WHERE parent_message_id = ?",
        u_id
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;
    let next_variant = max_variant + 1;

    // The new run's id ('r_' || new head id) — computed before the notice
    // INSERT because the branch-flow notice is a MEMBER of the new run (plan
    // 0078 F4): it carries the run's run_id, so the id must exist first.
    let new_run_id = format!("r_{}", run_tail[0].id);

    // 0078 B: the staleness notice (if any) is persisted STRICTLY after the
    // LLM call succeeded (divergence E): it hangs off the U node at the next
    // dense variant (role 'synthetic', bvcv 0), and the new run head then
    // hangs off the notice at variant 1. A quiet branch keeps today's shape
    // exactly: the head directly under the U node at next_variant.
    //
    // 0078 F4: the branch-flow notice is INSIDE the new run's span (U → N →
    // head → …), so it is a run member: run_id = the new run's id. This is
    // the deliberate difference from the chat-flow notice (P → N → U → head),
    // which sits BETWEEN two turns and correctly carries run_id NULL.
    let notice_id: Option<String> = if let Some(nb) = &notice {
        let nid = uuid::Uuid::new_v4().to_string();
        let content = crate::content::encode_content(nb)?;
        sqlx::query!(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, branch_viewed_child_variant)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, 0)",
            nid,
            &conversation_id,
            "synthetic",
            content,
            "text",
            u_id.to_string(),
            next_variant,
            new_run_id.as_str(),
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        Some(nid)
    } else {
        None
    };
    let head_parent: String = notice_id.clone().unwrap_or_else(|| u_id.to_string());
    let head_variant: i64 = if notice_id.is_some() { 1 } else { next_variant };

    // Persist the full new run as a linear tail: the head (run_tail[0]) hangs
    // off the notice (0078 B) or the U node (quiet) with head_variant; each
    // subsequent node hangs off the previous with variant 0 (run-internal
    // linearity). Every node carries the new run's run_id ('r_' || new head
    // id). The bvcv column is written explicitly on every node (it defaults
    // to 1) — every run member stores 0.
    let mut prev_id: Option<String> = None;
    for (i, node) in run_tail.iter().enumerate() {
        let parent = if i == 0 {
            Some(head_parent.clone())
        } else {
            prev_id.clone()
        };
        let content = crate::content::encode_content(&node.blocks)?;
        let variant = if i == 0 { head_variant } else { 0 };
        sqlx::query!(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, branch_viewed_child_variant)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            node.id,
            &conversation_id,
            node.role,
            content,
            node.content_type,
            parent,
            variant,
            new_run_id.as_str(),
            0,
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        prev_id = Some(node.id.clone());
    }

    debug!(
        "branch_message conversation_id={} run_id={} new_head={} next_variant={} notice={} reply_len={}",
        &conversation_id, payload.run_id, run_tail[0].id, next_variant,
        notice_id.is_some(), final_text.len()
    );

    // Build the COMPLETE post-op dense bvcv map in memory — this is the
    // response map: the payload with the U node repointed to the new branch's
    // topmost child (max+1) — the run head on a quiet branch, the staleness
    // notice on a stale one (0078 B) — the view now follows the new branch.
    // The U node already had a key (it had ≥1 child — the old head), so the
    // insert overwrites it. No interior keys: run-internal rows and the
    // notice are non-U and never keyed.
    let mut branch_viewed_child_variant: HashMap<String, i64> =
        payload.branch_viewed_child_variant.clone();
    branch_viewed_child_variant.insert(u_id.to_string(), next_variant);

    // Persist the complete post-op map (== the response map), scoped to the
    // conversation.
    for (id, variant) in &branch_viewed_child_variant {
        sqlx::query!(
            "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ? AND conversation_id = ?",
            *variant, id, &conversation_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    tx.commit()
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    // Build selected_path_variants by walking the tree from root using the
    // freshly persisted bvcv (on the pool, after commit).
    let selected_path_variants = tree::walk_selected_path(&state.db, &conversation_id).await?;

    // The run's final text node (= new_messages.last().id). run_tool_loop
    // always appends a final text node, so run_tail is non-empty; a missing
    // last node is a loud invariant violation, not a default.
    let assistant_message_id = match run_tail.last() {
        Some(n) => n.id.clone(),
        None => {
            return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
                "branch_message: run_tool_loop returned an empty run_tail for run_id {}",
                payload.run_id
            )))
        }
    };

    // The full new run chain, decoded, for the client (head first, final text
    // last) — same mapping chat.rs uses for its new_messages. The staleness
    // notice (0078 B) PREPENDS the chain when present: it is the new parent
    // of the head, so it is the first new node in tree order (N → head → …).
    let mut new_messages: Vec<MessageNode> = Vec::new();
    if let (Some(nid), Some(nb)) = (&notice_id, &notice) {
        new_messages.push(MessageNode {
            id: nid.clone(),
            role: "synthetic".to_string(),
            content_type: "text".to_string(),
            content: nb.clone(),
        });
    }
    new_messages.extend(run_tail.iter().map(|node| MessageNode {
        id: node.id.clone(),
        role: node.role.clone(),
        content_type: node.content_type.clone(),
        content: node.blocks.clone(),
    }));

    Ok(Json(BranchResponse {
        conversation_id,
        run_id: new_run_id,
        assistant_message_id,
        parent_message_id: Some(u_id.to_string()),
        variant: next_variant,
        reply: final_text,
        selected_path_variants,
        branch_viewed_child_variant,
        new_messages,
    }))
}
