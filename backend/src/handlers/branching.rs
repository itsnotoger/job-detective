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
use crate::llm::build_messages;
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

    // 4. The branch point is the run's U node: the head's parent, which must
    // exist and be a role=user node (a head is the first non-U node whose
    // parent is a U node). A missing or non-user parent is corruption.
    let u_id = head.parent_message_id.as_ref().ok_or_else(|| {
        crate::error::AppError::InternalError(anyhow::anyhow!(
            "run head {} (run_id {}) has no parent_message_id (expected the run's U node)",
            head.id, payload.run_id
        ))
    })?;
    let u_row = sqlx::query!(
        "SELECT id, role FROM conversation_messages WHERE id = ?",
        u_id
    )
    .fetch_optional(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?
    .ok_or_else(|| crate::error::AppError::InternalError(anyhow::anyhow!(
        "run head {}'s parent (U node) {} not found",
        head.id, u_id
    )))?;
    if u_row.role != "user" {
        return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
            "run head {}'s parent {} has role '{}' — a head's parent must be a U node (role 'user')",
            head.id, u_id, u_row.role
        )));
    }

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
    let path = tree::walk_up_to_root(&state.db, u_id).await?;
    let history = fetch_history(&state, &path).await?;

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
    let shaped: Vec<(String, String, Vec<ContentBlock>)> = if resolved_specs.is_empty() {
        history
            .iter()
            .filter(|(role, _, _)| !matches!(role.as_str(), "tool_use" | "tool_result"))
            .cloned()
            .collect()
    } else {
        history.clone()
    };
    let messages = build_messages(&state, &shaped, None).await?;

    // 10. Run the shared tool loop: the full new run (head → … → final text).
    // The documented default (plan 0052): an absent toggle means "on".
    let preserve_reasoning = payload.preserve_reasoning.unwrap_or(true);
    let (final_text, run_tail) =
        run_tool_loop(&state, &model_id, messages, resolved_specs, preserve_reasoning).await?;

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
    let new_variant = max_variant + 1;

    // Persist the full new run as a linear tail: the head (run_tail[0]) hangs
    // off the U node with the new dense variant; each subsequent node hangs
    // off the previous with variant 0 (run-internal linearity). Every node
    // carries the new run's run_id ('r_' || new head id). The bvcv column is
    // written explicitly on every node (it defaults to 1) — every run member
    // stores 0.
    let new_run_id = format!("r_{}", run_tail[0].id);
    let mut prev_id: Option<String> = None;
    for (i, node) in run_tail.iter().enumerate() {
        let parent = if i == 0 {
            Some(u_id.to_string())
        } else {
            prev_id.clone()
        };
        let content = crate::content::encode_content(&node.blocks)?;
        let variant = if i == 0 { new_variant } else { 0 };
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
        "branch_message conversation_id={} run_id={} new_head={} new_variant={} reply_len={}",
        &conversation_id, payload.run_id, run_tail[0].id, new_variant, final_text.len()
    );

    // Build the COMPLETE post-op dense bvcv map in memory — this is the
    // response map: the payload with the U node repointed to the new head
    // (max+1) — the view now follows the new branch. The U node already had a
    // key (it had ≥1 child — the old head), so the insert overwrites it. No
    // interior keys: run-internal rows are non-U and never keyed.
    let mut branch_viewed_child_variant: HashMap<String, i64> =
        payload.branch_viewed_child_variant.clone();
    branch_viewed_child_variant.insert(u_id.to_string(), new_variant);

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
    // last) — same mapping chat.rs uses for its new_messages.
    let new_messages: Vec<MessageNode> = run_tail
        .iter()
        .map(|node| MessageNode {
            id: node.id.clone(),
            role: node.role.clone(),
            content_type: node.content_type.clone(),
            content: node.blocks.clone(),
        })
        .collect();

    Ok(Json(BranchResponse {
        conversation_id,
        run_id: new_run_id,
        assistant_message_id,
        parent_message_id: Some(u_id.to_string()),
        variant: new_variant,
        reply: final_text,
        selected_path_variants,
        branch_viewed_child_variant,
        new_messages,
    }))
}
