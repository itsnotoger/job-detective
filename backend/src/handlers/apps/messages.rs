//! The /conversations message + run handlers. The `apps/` name is a misnomer — /applications CRUD lives in mod.rs.

use crate::db::AppState;
use crate::error::AppResult;
use crate::generation::GenerationRegistry;
use crate::models::{DeleteMessageRequest, UpdateMessageRequest};
use axum::{extract::Path, extract::State, Json};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Deserialize)]
pub struct UpdateMessageParams {
    pub id: String,
    pub msg_id: String,
}

/// Read-only safety net: the in-memory registry is authoritative — catches the stale-frontend case (reload, before the /generations poll). Mirrors the spawn-site 409 (GenerationRegistry::insert). Fork is intentionally NOT guarded: it creates a new conversation; the incomplete-clone race is accepted.
fn assert_no_active_generation(registry: &GenerationRegistry, conversation_id: &str) -> AppResult<()> {
    if registry.get(conversation_id).is_some() {
        return Err(crate::error::AppError::Conflict(format!(
            "conversation {conversation_id}: a generation is already active"
        )));
    }
    Ok(())
}

/// PUT /conversations/:id/messages/:msg_id
///
/// Edit a message's content and sync the client's navigation state (bvcv).
/// The shared validator (`bvcv::validate_dense_bvcv`) runs pre-write; an
/// edit changes only content, never tree structure, so the response is the
/// request map verbatim.
pub async fn update_message(
    State(state): State<Arc<AppState>>,
    Path(params): Path<UpdateMessageParams>,
    Json(payload): Json<UpdateMessageRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let conv_id = &params.id;
    let msg_id = &params.msg_id;

    let target = sqlx::query!(
        "SELECT id, conversation_id, parent_message_id, variant, provisional FROM conversation_messages WHERE id = ?",
        msg_id
    )
    .fetch_optional(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let target =
        target.ok_or_else(|| crate::error::AppError::ValidationError(format!("message {} not found", msg_id)))?;

    if target.conversation_id != *conv_id {
        return Err(crate::error::AppError::ValidationError(format!(
            "message {} does not belong to conversation {}",
            msg_id, conv_id
        )));
    }

    if target.provisional {
        return Err(crate::error::AppError::ValidationError(format!(
            "cannot edit: node {} is a provisional node of an in-flight branch generation (it has no final content yet) — wait for it to complete or stop it (POST /conversations/{}/stop)",
            msg_id, conv_id
        )));
    }

    assert_no_active_generation(&state.generations, conv_id)?;

    crate::handlers::bvcv::validate_dense_bvcv(
        &state,
        conv_id,
        &payload.branch_viewed_child_variant,
        crate::handlers::bvcv::PathCheck::TargetViewed(msg_id),
    )
    .await?;

    let mut tx = state.db.begin().await?;

    // Carry persisted Reasoning blocks over verbatim: the Anthropic signature is non-recoverable once dropped — editing the text invalidates it and the provider rejects the node.
    let current_blocks = crate::content::regroup_blocks(&state.db, msg_id).await?;
    let mut new_blocks: Vec<crate::content::ContentBlock> =
        current_blocks.into_iter().filter(|b| matches!(b, crate::content::ContentBlock::Reasoning { .. })).collect();
    new_blocks.push(crate::content::ContentBlock::Text { text: payload.content });
    // Replace this node's content_blocks rows in the same transaction: drop the
    // old block rows, then insert the regrouped set (no tool_result here, so no
    // pairing FK to resolve). msg_id is already verified to belong to conv_id.
    sqlx::query!("DELETE FROM content_blocks WHERE message_id = ?", msg_id)
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    crate::content::insert_content_blocks(&mut tx, msg_id, &new_blocks, None).await?;

    for (id, variant) in &payload.branch_viewed_child_variant {
        sqlx::query!(
            "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ? AND conversation_id = ?",
            *variant,
            id,
            conv_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    crate::db::bump_conversation_content(&mut tx, conv_id).await?;
    crate::db::bump_node_revision(&mut tx, msg_id).await?;
    tx.commit().await.map_err(crate::error::AppError::DatabaseError)?;

    let branch_viewed_child_variant = payload.branch_viewed_child_variant;

    Ok(Json(serde_json::json!({
        "status": "success",
        "branch_viewed_child_variant": branch_viewed_child_variant,
    })))
}

/// DELETE /conversations/:id/messages/:msg_id
///
/// Subtree delete (no reparenting): T = target, P = T's parent, S = the
/// delete set — single mode {T} ∪ descendants(T); sibling-set mode every
/// child of P ∪ their descendants; root target: single mode. P's surviving
/// children repack to dense 1..M. Shared with `delete_run` via
/// `execute_delete`. Self-FK `parent_message_id` is NO ACTION by design: S
/// is deleted deepest-first, so the FK never fires; an orphan would be a
/// handler bug, surfaced as a constraint error (precedent:
/// 0011_unique_parent_variant.sql, "Document, don't constrain").
pub async fn delete_message(
    State(state): State<Arc<AppState>>,
    Path(params): Path<UpdateMessageParams>,
    Json(payload): Json<DeleteMessageRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let conv_id = &params.id;
    let msg_id = &params.msg_id;

    assert_no_active_generation(&state.generations, conv_id)?;

    let target = sqlx::query!(
        "SELECT id, conversation_id, parent_message_id, variant FROM conversation_messages WHERE id = ?",
        msg_id
    )
    .fetch_optional(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let target =
        target.ok_or_else(|| crate::error::AppError::ValidationError(format!("message {} not found", msg_id)))?;

    if target.conversation_id != *conv_id {
        return Err(crate::error::AppError::ValidationError(format!(
            "message {} does not belong to conversation {}",
            msg_id, conv_id
        )));
    }

    execute_delete(
        &state,
        conv_id,
        &target.id,
        target.parent_message_id.as_deref(),
        payload.delete_sibling_set,
        &payload.branch_viewed_child_variant,
    )
    .await
}

async fn execute_delete(
    state: &Arc<AppState>,
    conversation_id: &str,
    target_id: &str,
    anchor: Option<&str>,
    sibling_set: bool,
    bvcv: &HashMap<String, i64>,
) -> AppResult<Json<serde_json::Value>> {
    let validated = crate::handlers::bvcv::validate_dense_bvcv(
        state,
        conversation_id,
        bvcv,
        crate::handlers::bvcv::PathCheck::None,
    )
    .await?;

    let mut children_of: HashMap<String, Vec<(String, i64)>> = HashMap::new();
    for r in &validated.rows {
        if let Some(p) = &r.parent_message_id {
            children_of.entry(p.clone()).or_default().push((r.id.clone(), r.variant));
        }
    }
    for children in children_of.values_mut() {
        children.sort_by_key(|(_, variant)| *variant);
    }

    let top_set: Vec<String> = match (sibling_set, anchor) {
        (true, Some(p)) => children_of.get(p).cloned().unwrap_or_default().into_iter().map(|(id, _)| id).collect(),
        _ => vec![target_id.to_string()],
    };

    let mut s_vec: Vec<String> = top_set.clone();
    let mut depth: HashMap<String, i64> = top_set.iter().map(|t| (t.clone(), 0i64)).collect();
    let mut i = 0;
    while i < s_vec.len() {
        let node = s_vec[i].clone();
        let d = depth[&node];
        if let Some(children) = children_of.get(&node) {
            for (child, _) in children {
                if !depth.contains_key(child) {
                    depth.insert(child.clone(), d + 1);
                    s_vec.push(child.clone());
                }
            }
        }
        i += 1;
    }
    let s_set: HashSet<String> = s_vec.iter().cloned().collect();

    if anchor.is_none() && s_vec.len() > 1 {
        return Err(crate::error::AppError::ValidationError(format!(
            "cannot delete root message {}: deleting it would remove the whole conversation",
            target_id
        )));
    }

    let survivors: Vec<(String, i64)> = match anchor {
        Some(p) => {
            children_of.get(p).cloned().unwrap_or_default().into_iter().filter(|(id, _)| !s_set.contains(id)).collect()
        }
        None => Vec::new(),
    };

    let mut response = bvcv.clone();
    for id in &s_vec {
        response.remove(id);
    }
    if let Some(p) = anchor {
        let m = survivors.len() as i64;
        if m == 0 {
            response.remove(p);
        } else {
            let v_old = bvcv[p];
            let c_id = children_of
                .get(p)
                .and_then(|children| children.iter().find(|(_, variant)| *variant == v_old).map(|(id, _)| id.clone()))
                .ok_or_else(|| {
                    crate::error::AppError::InternalError(anyhow::anyhow!(
                        "subtree delete: no child of {} with variant {} (validated pre-write)",
                        p,
                        v_old
                    ))
                })?;
            let new_p = if s_set.contains(&c_id) {
                v_old.min(m)
            } else {
                let pos = survivors.iter().position(|(id, _)| id == &c_id).ok_or_else(|| {
                    crate::error::AppError::InternalError(anyhow::anyhow!(
                        "subtree delete: surviving viewed child {} not among P's survivors (validated pre-write)",
                        c_id
                    ))
                })?;
                (pos as i64) + 1
            };
            response.insert(p.to_string(), new_p);
        }
    }

    let mut tx = state.db.begin().await?;

    let mut ordered = s_vec.clone();
    ordered.sort_by(|a, b| {
        let da = depth.get(a.as_str()).copied().unwrap_or(0);
        let db = depth.get(b.as_str()).copied().unwrap_or(0);
        db.cmp(&da)
    });
    for id in &ordered {
        sqlx::query!("DELETE FROM conversation_messages WHERE id = ? AND conversation_id = ?", id, conversation_id)
            .execute(&mut *tx)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;
    }
    for (k, (id, _)) in survivors.iter().enumerate() {
        sqlx::query!(
            "UPDATE conversation_messages SET variant = ? WHERE id = ? AND conversation_id = ?",
            (k as i64) + 1,
            id,
            conversation_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }
    for (id, variant) in &response {
        sqlx::query!(
            "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ? AND conversation_id = ?",
            *variant,
            id,
            conversation_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
    tx.commit().await.map_err(crate::error::AppError::DatabaseError)?;

    Ok(Json(serde_json::json!({
        "status": "deleted",
        "branch_viewed_child_variant": response,
    })))
}

pub async fn delete_run(
    State(state): State<Arc<AppState>>,
    Path((conversation_id, run_id)): Path<(String, String)>,
    Json(payload): Json<DeleteMessageRequest>,
) -> AppResult<Json<serde_json::Value>> {
    assert_no_active_generation(&state.generations, &conversation_id)?;

    let head_id = match run_id.strip_prefix("r_") {
        Some(h) => h,
        None => {
            return Err(crate::error::AppError::ValidationError(format!(
                "run_id must start with 'r_' (got {})",
                run_id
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
        crate::error::AppError::NotFound(format!("run head not found for run_id {} (head id {})", run_id, head_id))
    })?;

    // U-node heads are addressed by `'r_' || U.id` (run-as-unit convention:
    // 0016_run_as_unit_of_operation.sql).
    let is_user_run_head = head.role == "user" && head.run_id.is_none() && run_id == format!("r_{}", head.id);
    if !is_user_run_head && head.run_id.as_deref() != Some(run_id.as_str()) {
        return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
            "run head {} has stored run_id {:?}, but the request named {} — id/run_id mismatch (corruption)",
            head.id,
            head.run_id,
            run_id
        )));
    }

    if head.conversation_id != conversation_id {
        return Err(crate::error::AppError::NotFound(format!(
            "run {} (run_id {}) is in conversation {}, not conversation {}",
            head.id, run_id, head.conversation_id, conversation_id
        )));
    }

    let topmost_rows = sqlx::query!(
        r#"SELECT m.id AS id, m.parent_message_id AS parent_message_id
           FROM conversation_messages AS m
           LEFT JOIN conversation_messages AS p ON p.id = m.parent_message_id
           WHERE m.conversation_id = ? AND m.run_id = ?
             AND (m.parent_message_id IS NULL OR p.run_id IS NULL OR p.run_id != ?)"#,
        conversation_id,
        run_id,
        run_id
    )
    .fetch_all(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;
    if topmost_rows.len() != 1 {
        return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
            "run {} (head {}) has {} topmost node(s) by run_id membership (expected exactly 1) — run structure corruption",
            run_id, head_id, topmost_rows.len()
        )));
    }
    let topmost = &topmost_rows[0];

    let anchor_id = topmost.parent_message_id.as_ref().ok_or_else(|| {
        crate::error::AppError::InternalError(anyhow::anyhow!(
            "run {} (run_id {}) topmost node {} has no parent_message_id (expected the run's U node or run-boundary notice)",
            head.id, run_id, topmost.id
        ))
    })?;
    let anchor_row =
        sqlx::query!("SELECT id, role, run_id, parent_message_id FROM conversation_messages WHERE id = ?", anchor_id)
            .fetch_optional(&state.db)
            .await
            .map_err(crate::error::AppError::DatabaseError)?
            .ok_or_else(|| {
                crate::error::AppError::InternalError(anyhow::anyhow!(
                    "run {} (run_id {}) topmost node {}'s parent (U node or notice) {} not found",
                    head.id,
                    run_id,
                    topmost.id,
                    anchor_id
                ))
            })?;
    let is_user = anchor_row.role == "user";
    let is_run_boundary_notice = anchor_row.role == "synthetic" && anchor_row.run_id.is_none();
    let is_user_run_notice = anchor_row.role == "synthetic"
        && anchor_row
            .parent_message_id
            .as_ref()
            .map(|pid| anchor_row.run_id.as_deref() == Some(format!("r_{pid}").as_str()))
            .unwrap_or(false);
    if !is_user && !is_run_boundary_notice && !is_user_run_notice {
        return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
            "run {} (run_id {}) topmost node {}'s parent {} has role '{}' (run_id {:?}) — the topmost node's parent must be a U node (role 'user'), a run-boundary notice (role 'synthetic', run_id NULL), or a user-run kind notice (role 'synthetic', run_id = 'r_' || parent id)",
            head.id, run_id, topmost.id, anchor_id, anchor_row.role, anchor_row.run_id
        )));
    }

    execute_delete(
        &state,
        &conversation_id,
        &topmost.id,
        Some(anchor_id.as_str()),
        payload.delete_sibling_set,
        &payload.branch_viewed_child_variant,
    )
    .await
}
