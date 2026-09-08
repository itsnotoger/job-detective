use axum::{extract::State, Json, extract::Path};
use serde::Deserialize;
use std::sync::Arc;
use crate::models::{ApplicationInput, QueryToolRequest, QueryToolResponse, UpdateMessageRequest, DeleteMessageRequest};
use crate::db::{AppState, validate_query};
use crate::error::AppResult;

#[derive(Deserialize)]
pub struct UpdateMessageParams {
    pub id: String,
    pub msg_id: String,
}

pub async fn create_application(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<ApplicationInput>,
) -> AppResult<Json<serde_json::Value>> {
    let app_id = uuid::Uuid::new_v4().to_string();

    sqlx::query!(
        r#"
        INSERT INTO applications (
            id, company, company_score, llm_score, source,
            resume_version, job_title, job_description, applicants,
            cover_letter, response_delay, initial_response, interview_invite,
            code_challenge, first_interview, tech_interview, declined_referred,
            score, reasons, job_type, extra_stats
        )
        VALUES (
            ?, -- id
            ?, -- company
            ?, -- company_score
            ?, -- llm_score
            ?, -- source
            ?, -- resume_version
            ?, -- job_title
            ?, -- job_description
            ?, -- applicants
            ?, -- cover_letter
            ?, -- response_delay
            ?, -- initial_response
            ?, -- interview_invite
            ?, -- code_challenge
            ?, -- first_interview
            ?, -- tech_interview
            ?, -- declined_referred
            ?, -- score
            ?, -- reasons
            ?, -- job_type
            ?  -- extra_stats
        )
        "#,
        app_id,
        payload.company,
        payload.company_score,
        payload.llm_score,
        payload.source,
        payload.resume_version,
        payload.job_title,
        payload.job_description,
        payload.applicants,
        payload.cover_letter,
        payload.response_delay,
        payload.initial_response,
        payload.interview_invite,
        payload.code_challenge,
        payload.first_interview,
        payload.tech_interview,
        payload.declined_referred,
        payload.score,
        payload.reasons,
        payload.job_type,
        payload.extra_stats.unwrap_or_default()
    )
    .execute(&state.db)
    .await?;

    Ok(Json(serde_json::json!({ "id": app_id })))
}

pub async fn execute_query(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<QueryToolRequest>,
) -> AppResult<Json<QueryToolResponse>> {
    validate_query(&payload.query)?;

    let mut builder = sqlx::QueryBuilder::new(payload.query);
    let rows = builder
        .build()
        .fetch_all(&state.db_ro)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    let results: Vec<serde_json::Value> = rows.into_iter().map(|row| {
        crate::db::row_to_json_value(&row)
    }).collect();

    // Cap the response at 1000 rows: one query must not dump the whole DB
    // into a single response. `truncated` is always present (false under cap).
    const ROW_CAP: usize = 1000;
    let truncated = results.len() > ROW_CAP;
    let data: Vec<serde_json::Value> = if truncated {
        results.into_iter().take(ROW_CAP).collect()
    } else {
        results
    };

    Ok(Json(crate::models::QueryToolResponse { data, truncated }))
}

/// PUT /conversations/:id/messages/:msg_id
///
/// Edit a message's content and sync the client's navigation state (bvcv).
///
/// Dense contract: the request carries the COMPLETE pre-op dense map —
/// every node with ≥1 child → the viewed child's variant (including `=1`
/// entries); leaf rows carry no entry. The shared validator
/// (`bvcv::validate_dense_bvcv`) runs pre-write and rejects unknown keys,
/// missing keys, dangling variants, and path inconsistency (the target must
/// be on the viewed path — edit ops require the target to be visible,
/// mirroring chat/branch/fork). The target must exist and belong to this
/// conversation (the `:id` param is enforced, not ignored).
///
/// An edit changes only content, never tree structure, so the post-op dense
/// map equals the pre-op one: the response returns the request map verbatim,
/// and a transaction persists the content and the complete map with
/// conversation-scoped UPDATEs.
pub async fn update_message(
    State(state): State<Arc<AppState>>,
    Path(params): Path<UpdateMessageParams>,
    Json(payload): Json<UpdateMessageRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let conv_id = &params.id;
    let msg_id = &params.msg_id;

    // 1. Fetch + scope target: it must exist and belong to this conversation.
    let target = sqlx::query!(
        "SELECT id, conversation_id, parent_message_id, variant FROM conversation_messages WHERE id = ?",
        msg_id
    )
    .fetch_optional(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let target = target.ok_or_else(|| {
        crate::error::AppError::ValidationError(format!("message {} not found", msg_id))
    })?;

    if target.conversation_id != *conv_id {
        return Err(crate::error::AppError::ValidationError(format!(
            "message {} does not belong to conversation {}",
            msg_id, conv_id
        )));
    }

    // 2. Dense bvcv validation (pre-write): unknown keys, missing keys,
    //    dangling variants, and path consistency (target on the viewed path).
    crate::handlers::bvcv::validate_dense_bvcv(
        &state,
        conv_id,
        &payload.branch_viewed_child_variant,
        crate::handlers::bvcv::PathCheck::TargetViewed(msg_id),
    )
    .await?;

    // 3. Transaction: scoped content UPDATE + per-entry scoped bvcv UPDATEs.
    let mut tx = state.db.begin().await?;

    sqlx::query!(
        "UPDATE conversation_messages SET content = ? WHERE id = ? AND conversation_id = ?",
        payload.content,
        msg_id,
        conv_id
    )
    .execute(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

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

    tx.commit()
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    // 4. Response: the request map verbatim — an edit changes only content,
    //    never tree structure, so the post-op dense map equals the pre-op one.
    let branch_viewed_child_variant = payload.branch_viewed_child_variant;

    Ok(Json(serde_json::json!({
        "status": "success",
        "branch_viewed_child_variant": branch_viewed_child_variant,
    })))
}

/// DELETE /conversations/:id/messages/:msg_id
///
/// Reparenting delete with an optional sibling-set modifier.
///
/// T = target, P = T's parent, S = the sibling set to delete:
/// - single mode (default): S = {T}
/// - sibling-set mode (`delete_sibling_set = true`): S = all children of P
/// - root target: S = {T} (a root has no parent, hence no sibling set)
///
/// Dense contract: the request carries the COMPLETE pre-op dense map —
/// every node with ≥1 child → the viewed child's variant (including `=1`
/// entries); leaf rows carry no entry. The shared validator
/// (`bvcv::validate_dense_bvcv`) runs pre-write (before the edge rejections
/// and any transaction) and rejects unknown keys, missing keys, and dangling
/// variants — with `PathCheck::None`, no path check: a delete may target a
/// node that is NOT on the viewed path (that is what "navigate to a
/// different sibling" exists for); the path rules are this handler's own
/// (the edge rejections below). The missing-keys check guarantees every node
/// with ≥1 child is a payload key — what makes the direct payload indexings
/// below safe.
///
/// Shared algorithm for both modes (single mode is the m = 1 case):
///
/// - Each Sj in S is deleted; each of Sj's children C (variant order) is
///   re-attached to P with variant = max_other + k, where k is a single
///   running counter over (Sj in variant order, then Sj's children in
///   variant order) and max_other = max variant of P's children not in S
///   (sibling-set mode: none → 0). Append-only: deterministic, no
///   collisions, no slot inheritance (slot-preserving re-targeting would
///   silently re-point existing views).
/// - Repoint rule: S* = the sibling at variant `payload[P]` (the client's
///   viewed child of P; the validator's child-exists check guarantees it
///   exists). If the view runs through S* (S* has children — a leaf S* is
///   rejected pre-write), the client's viewed child of P becomes
///   C* = S*'s child at variant `payload[S*]`; persist P → C*'s new
///   variant. If the client views a sibling outside S (single mode), P's
///   entry is persisted unchanged.
/// - Edge rejections (pre-write, 400): root with children (no parent to
///   attach them to), viewed sibling is a leaf (deleting the only thing the
///   client is looking at with nothing to fall back to is a client bug).
///   Root leaf is allowed (the conversation becomes empty).
///
/// The response carries the post-op dense map: payload minus every S
/// member's key (deleted rows can no longer have children; S members that
/// were leaves were never keys), plus P → C*'s new variant when the repoint
/// fired — so the testkit can sync its navigation state.
///
/// Self-FK `parent_message_id` has no `ON DELETE` (SQLite default NO ACTION)
/// and that is deliberate: the handler reparents every child of each S
/// member BEFORE the row is deleted (phases 1–3 below), so the FK never
/// fires for a correct handler. An orphan would mean a handler bug, and
/// NO ACTION surfaces it as a constraint error instead of silently
/// cascading. Precedent: "Document, don't constrain"
/// (`data/migrations/0011_unique_parent_variant.sql`, the comment near its
/// self-FK).
pub async fn delete_message(
    State(state): State<Arc<AppState>>,
    Path(params): Path<UpdateMessageParams>,
    Json(payload): Json<DeleteMessageRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let conv_id = &params.id;
    let msg_id = &params.msg_id;

    // 1. Fetch + scope target: it must exist and belong to this conversation.
    let target = sqlx::query!(
        "SELECT id, conversation_id, parent_message_id, variant FROM conversation_messages WHERE id = ?",
        msg_id
    )
    .fetch_optional(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let target = target.ok_or_else(|| {
        crate::error::AppError::ValidationError(format!("message {} not found", msg_id))
    })?;

    if target.conversation_id != *conv_id {
        return Err(crate::error::AppError::ValidationError(format!(
            "message {} does not belong to conversation {}",
            msg_id, conv_id
        )));
    }

    let parent_id: Option<String> = target.parent_message_id;

    // 2. Compute S — the sibling set to delete — and each member's children
    //    in variant order. Single mode: S = [T]. Sibling-set mode: S = all
    //    children of P (T is one of them). Root target: S = [T] (degenerate).
    let siblings: Vec<(String, i64)> = match (&parent_id, payload.delete_sibling_set) {
        (Some(p), true) => {
            let rows = sqlx::query!(
                "SELECT id, variant FROM conversation_messages WHERE parent_message_id = ? AND conversation_id = ? ORDER BY variant ASC",
                p,
                conv_id
            )
            .fetch_all(&state.db)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;
            rows.iter().map(|r| (r.id.clone(), r.variant)).collect()
        }
        _ => vec!((target.id.clone(), target.variant)),
    };

    // Children of each S member in variant order.
    let mut sibling_children: Vec<Vec<(String, i64)>> = Vec::with_capacity(siblings.len());
    for (sibling_id, _) in &siblings {
        let rows = sqlx::query!(
            "SELECT id, variant FROM conversation_messages WHERE parent_message_id = ? AND conversation_id = ? ORDER BY variant ASC",
            sibling_id,
            conv_id
        )
        .fetch_all(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        sibling_children.push(rows.iter().map(|r| (r.id.clone(), r.variant)).collect());
    }

    // 3. Dense bvcv validation (pre-write): checks 1-3 only (unknown keys,
    //    missing keys, dangling variants) — no path check. A delete may
    //    target a node that is NOT on the viewed path (that is what
    //    "navigate to a different sibling" exists for); the path rules are
    //    the edge rejections below. The direct payload indexings are only
    //    safe because check 2 (missing keys) guarantees every node with ≥1
    //    child is a key.
    crate::handlers::bvcv::validate_dense_bvcv(
        &state,
        conv_id,
        &payload.branch_viewed_child_variant,
        crate::handlers::bvcv::PathCheck::None,
    )
    .await?;

    // 4. Edge rejections (pre-write, 400).
    match &parent_id {
        None => {
            // Root message: S = {T}; if T has children there is no parent to
            // attach them to.
            if !sibling_children[0].is_empty() {
                return Err(crate::error::AppError::ValidationError(format!(
                    "cannot delete root message {}: it has children and no parent to attach them to",
                    msg_id
                )));
            }
            // Root leaf: allowed (the conversation becomes empty).
        }
        Some(p) => {
            // S* = the client's viewed child of P (payload[P] — direct index:
            // P has ≥1 child, so the validator's missing-keys check
            // guarantees the key). Deleting a leaf S* leaves the client
            // looking at nothing with no sibling to fall back to (a client
            // bug).
            let viewed = payload.branch_viewed_child_variant[p];
            if let Some(idx) = siblings.iter().position(|(_, v)| *v == viewed) {
                if sibling_children[idx].is_empty() {
                    let message = if payload.delete_sibling_set {
                        format!(
                            "cannot delete sibling set: viewed sibling {} is a leaf; navigate to a different sibling before deleting",
                            siblings[idx].0
                        )
                    } else {
                        format!(
                            "cannot delete viewed leaf {}: navigate to a different sibling before deleting",
                            siblings[idx].0
                        )
                    };
                    return Err(crate::error::AppError::ValidationError(message));
                }
            }
        }
    }

    // 5. Transaction: reparent phase 1 (temps) → repoint UPDATE (if any)
    //    → bvcv persists (skip every node in S; P gets the repoint value
    //    when the rule fired) → scoped DELETE per S node → reparent phase 3
    //    (finals).
    let mut tx = state.db.begin().await?;

    // (P, new dense variant of P's viewed child) when the repack fired.
    let mut repoint: Option<(String, i64)> = None;
    // Dense repack plan — (child_id, new dense variant) for every repacked
    // child of P — consumed by phase 3 (finals) after the scoped DELETEs.
    let mut repack_plan: Option<Vec<(String, i64)>> = None;

    if let Some(ref p) = parent_id {
        if sibling_children.iter().any(|children| !children.is_empty()) {
            // Max variant of ALL of P's children — the floor for phase 1's
            // temp slots (a temp is max_all + N + k, strictly above every
            // existing row of P, ≤ max_all, so phase 1 is collision-free).
            let max_all: i64 = sqlx::query_scalar!(
                "SELECT COALESCE(MAX(variant), 0) FROM conversation_messages WHERE parent_message_id = ? AND conversation_id = ?",
                p,
                conv_id
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;

            // Repack order (id, original variant): P's SURVIVING children
            // (not in S) first, in variant order, then the reparented
            // children (each S member in variant order, then its children in
            // variant order). Repacking this whole set to dense 1..N fills
            // T's vacated slot — the old "reparent at max_other + k" left a
            // permanent hole at the deleted variant.
            let survivor_rows = sqlx::query!(
                "SELECT id, variant FROM conversation_messages WHERE parent_message_id = ? AND conversation_id = ? ORDER BY variant ASC",
                p,
                conv_id
            )
            .fetch_all(&mut *tx)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;

            let mut repack_order: Vec<(String, i64)> = Vec::new();
            for row in &survivor_rows {
                if !siblings.iter().any(|(sibling_id, _)| sibling_id == &row.id) {
                    repack_order.push((row.id.clone(), row.variant));
                }
            }
            for children in &sibling_children {
                for (child_id, variant) in children {
                    repack_order.push((child_id.clone(), *variant));
                }
            }

            let n_total = repack_order.len() as i64;

            // Phase 1 (temps): park every repacked child under P at a temp
            // slot strictly above every existing row of P (≤ max_all).
            for (k, (child_id, _)) in repack_order.iter().enumerate() {
                let slot = max_all + n_total + (k as i64 + 1);
                sqlx::query!(
                    "UPDATE conversation_messages SET parent_message_id = ?, variant = ? WHERE id = ? AND conversation_id = ?",
                    p,
                    slot,
                    child_id,
                    conv_id
                )
                .execute(&mut *tx)
                .await
                .map_err(crate::error::AppError::DatabaseError)?;
            }

            // Finals: dense 1..N over the repack order (survivors first).
            let repack_finals: Vec<(String, i64)> = repack_order
                .iter()
                .enumerate()
                .map(|(i, (id, _))| (id.clone(), (i as i64) + 1))
                .collect();

            // Remap P's post-op bvcv entry to the viewed child's NEW dense
            // variant (subsumes the old repoint rule). The viewed child of P
            // is payload[P] (the validator's child-exists check guarantees it
            // points at an existing child of P). If it is a member of S (the
            // view runs through the deleted sibling S*), the new child is
            // C* = S*'s child at variant payload[S*] (S* is non-leaf by the
            // rejection above). Otherwise it is a surviving child that keeps
            // its relative position.
            let viewed = payload.branch_viewed_child_variant[p];
            let new_bvcv_p: i64 = match siblings.iter().position(|(_, v)| *v == viewed) {
                Some(star) => {
                    let viewed_child_variant =
                        payload.branch_viewed_child_variant[&siblings[star].0];
                    let c_star = sibling_children[star]
                        .iter()
                        .find(|(_, c)| *c == viewed_child_variant)
                        .map(|(c, _)| c.clone())
                        .ok_or_else(|| {
                            crate::error::AppError::InternalError(anyhow::anyhow!(
                                "repack bvcv: no child of {} with variant {} (validated pre-write)",
                                siblings[star].0, viewed_child_variant
                            ))
                        })?;
                    repack_finals
                        .iter()
                        .find(|(id, _)| id == &c_star)
                        .map(|(_, v)| *v)
                        .ok_or_else(|| {
                            crate::error::AppError::InternalError(anyhow::anyhow!(
                                "repack bvcv: child {} was not reparented",
                                c_star
                            ))
                        })?
                }
                None => {
                    // The viewed child is a survivor at variant `viewed`; its
                    // dense slot is its index in repack_order (survivors come
                    // first, in variant order).
                    repack_order
                        .iter()
                        .enumerate()
                        .find(|(_, (id, orig_v))| {
                            !siblings.iter().any(|(s, _)| s == id) && *orig_v == viewed
                        })
                        .map(|(i, _)| (i as i64) + 1)
                        .ok_or_else(|| {
                            crate::error::AppError::InternalError(anyhow::anyhow!(
                                "repack bvcv: viewed variant {} of {} is neither deleted nor a survivor",
                                viewed, p
                            ))
                        })?
                }
            };

            repoint = Some((p.clone(), new_bvcv_p));
            repack_plan = Some(repack_finals);
        }
    }

    // Repoint UPDATE (if the rule fired): P → C*'s new variant.
    if let Some((ref p, new_variant)) = repoint {
        sqlx::query!(
            "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ? AND conversation_id = ?",
            new_variant,
            p,
            conv_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    // bvcv persists: the complete post-op map — skip every node in S (the
    // rows are gone) and skip P when the repoint rule fired (P already got
    // C*'s new variant).
    for (id, variant) in &payload.branch_viewed_child_variant {
        if siblings.iter().any(|(sibling_id, _)| sibling_id == id) {
            continue;
        }
        if let Some((ref p, _)) = repoint {
            if p == id {
                continue;
            }
        }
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

    // Scoped DELETE of every node in S.
    for (sibling_id, _) in &siblings {
        sqlx::query!(
            "DELETE FROM conversation_messages WHERE id = ? AND conversation_id = ?",
            sibling_id,
            conv_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    // Phase 3 (finals): the S rows are gone, so move every repacked child
    // from its temp slot to its dense 1..N final (survivors first). Finals
    // are distinct among themselves and below every temp (≥ max_all + N +
    // 1), and the deleted slot is free, so this pass is collision-free.
    if let Some(plan) = repack_plan {
        for (child_id, dense) in &plan {
            sqlx::query!(
                "UPDATE conversation_messages SET variant = ? WHERE id = ? AND conversation_id = ?",
                dense,
                child_id,
                conv_id
            )
            .execute(&mut *tx)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;
        }
    }

    tx.commit()
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    // 6. Response: the post-op dense map — clone the payload, remove every S
    //    member's key (deleted rows can no longer have children; S members
    //    that were leaves were never keys), and insert P → C*'s new variant
    //    when the repoint fired.
    let mut branch_viewed_child_variant =
        payload.branch_viewed_child_variant.clone();
    for (sibling_id, _) in &siblings {
        branch_viewed_child_variant.remove(sibling_id);
    }
    if let Some((p, new_variant)) = repoint {
        branch_viewed_child_variant.insert(p, new_variant);
    }

    Ok(Json(serde_json::json!({
        "status": "deleted",
        "branch_viewed_child_variant": branch_viewed_child_variant,
    })))
}
