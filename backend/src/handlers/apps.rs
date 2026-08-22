use axum::{extract::State, Json, extract::Path};
use serde::Deserialize;
use std::collections::HashMap;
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
        .fetch_all(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    let results: Vec<serde_json::Value> = rows.into_iter().map(|row| {
        crate::db::row_to_json_value(&row).unwrap_or(serde_json::json!({ "data": {} }))
    }).collect();

    Ok(Json(crate::models::QueryToolResponse { results }))
}

/// PUT /conversations/:id/messages/:msg_id
///
/// Edit a message's content and sync the client's navigation state (bvcv).
///
/// All validation is pre-write (fork ordering, 0014 pattern):
/// - the target must exist and belong to this conversation (the `:id` param is
///   enforced, not ignored),
/// - every bvcv payload entry must reference an existing node in this
///   conversation with an existing child variant (W6),
/// - the target must be on the viewed path (up-walk — edit ops require the
///   target to be visible, mirroring chat/branch/fork).
///
/// Then a transaction persists the content and bvcv with conversation-scoped
/// UPDATEs, and the response carries the conversation's sparse stored bvcv
/// (non-defaults only) so the testkit can sync its navigation state.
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

    // 2. W6 — every payload entry is valid (pre-write).
    validate_bvcv_payload(&state, conv_id, &payload.branch_viewed_child_variant).await?;

    // 3. Up-walk (edit only): the target must be on the viewed path.
    validate_viewed_path(&state, msg_id, &payload.branch_viewed_child_variant).await?;

    // 4. Transaction: scoped content UPDATE + per-entry scoped bvcv UPDATEs.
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

    // 5. Response: sparse stored non-defaults (same serialization as
    //    GET /conversations/:id) so the testkit can sync its navigation state.
    let branch_viewed_child_variant = sparse_stored_bvcv(&state.db, conv_id).await?;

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
/// Shared algorithm for both modes (single mode is the m = 1 case):
///
/// - Each Sj in S is deleted; each of Sj's children C (variant order) is
///   re-attached to P with variant = max_other + k, where k is a single
///   running counter over (Sj in variant order, then Sj's children in
///   variant order) and max_other = max variant of P's children not in S
///   (sibling-set mode: none → 0). Append-only: deterministic, no
///   collisions, no slot inheritance (slot-preserving re-targeting would
///   silently re-point existing views).
/// - Repoint rule: S* = the sibling with `payload[P] or 1 == S*.variant`
///   (the client's viewed child of P; W6 guarantees it exists when present).
///   If the view runs through S* (S* has children — a leaf S* is rejected
///   pre-write), the client's viewed child of P becomes
///   C* = S*'s child at variant `payload[S*]` (default 1); persist P → C*'s
///   new variant. If the client views a sibling outside S (single mode), P's
///   entry is persisted unchanged (or skipped if absent). Every S member's
///   payload entry is skipped (the rows are gone).
/// - Edge rejections (pre-write, 400): root with children (no parent to
///   attach them to), viewed sibling is a leaf (deleting the only thing the
///   client is looking at with nothing to fall back to is a client bug).
///   Root leaf is allowed (the conversation becomes empty).
/// - W6 on every payload entry, including S*'s own — the child-exists check
///   on `payload[S*]` is what validates the repoint's C*.
///
/// The response carries the conversation's sparse stored bvcv (non-defaults
/// only) so the testkit can sync its navigation state.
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

    // 3. Edge rejections (pre-write, 400).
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
            // S* = the client's viewed child of P (payload[P] or 1). Deleting
            // a leaf S* leaves the client looking at nothing with no sibling
            // to fall back to (a client bug). An unmatched variant (invalid
            // payload[P]) falls through to W6 below.
            let viewed = payload
                .branch_viewed_child_variant
                .get(p)
                .copied()
                .unwrap_or(1);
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

    // 4. W6 — every payload entry is valid (pre-write), including S*'s own
    //    entry (its child-exists check validates the repoint's C*).
    validate_bvcv_payload(&state, conv_id, &payload.branch_viewed_child_variant).await?;

    // 5. Transaction: reparent UPDATEs → repoint UPDATE (if any) → bvcv
    //    persists (skip every node in S; P gets the repoint value when the
    //    rule fired) → scoped DELETE per S node.
    let mut tx = state.db.begin().await?;

    // (P, C*'s new variant) when the repoint rule fired.
    let mut repoint: Option<(String, i64)> = None;

    if let Some(ref p) = parent_id {
        if sibling_children.iter().any(|children| !children.is_empty()) {
            // Max variant of P's children not in S. Sibling-set mode: S is
            // all of P's children → 0. Single mode: P's other children.
            let max_other: i64 = if payload.delete_sibling_set {
                0
            } else {
                sqlx::query_scalar!(
                    "SELECT COALESCE(MAX(variant), 0) FROM conversation_messages WHERE parent_message_id = ? AND conversation_id = ? AND id != ?",
                    p,
                    conv_id,
                    msg_id
                )
                .fetch_one(&mut *tx)
                .await
                .map_err(crate::error::AppError::DatabaseError)?
            };

            // Reparent each S member's children to P: new variant =
            // max_other + k (k running over S in variant order, then each
            // member's children in variant order).
            let mut k: i64 = 0;
            let mut new_variants: HashMap<String, i64> = HashMap::new();
            for children in &sibling_children {
                for (child_id, _) in children {
                    k += 1;
                    let new_variant = max_other + k;
                    new_variants.insert(child_id.clone(), new_variant);
                    sqlx::query!(
                        "UPDATE conversation_messages SET parent_message_id = ?, variant = ? WHERE id = ? AND conversation_id = ?",
                        p,
                        new_variant,
                        child_id,
                        conv_id
                    )
                    .execute(&mut *tx)
                    .await
                    .map_err(crate::error::AppError::DatabaseError)?;
                }
            }

            // Repoint rule: the view runs through S* = the viewed sibling
            // (payload[P] or 1 — W6 guarantees it points at an existing child
            // of P, i.e. a member of S). S* is guaranteed non-leaf by the
            // rejection above. C* = S*'s child at variant payload[S*]
            // (default 1); W6 guarantees that child exists.
            let viewed = payload
                .branch_viewed_child_variant
                .get(p)
                .copied()
                .unwrap_or(1);
            if let Some(star) = siblings.iter().position(|(_, v)| *v == viewed) {
                let viewed_child_variant = payload
                    .branch_viewed_child_variant
                    .get(&siblings[star].0)
                    .copied()
                    .unwrap_or(1);
                let c_star = sibling_children[star]
                    .iter()
                    .find(|(_, c)| *c == viewed_child_variant)
                    .map(|(c, _)| c.clone())
                    .ok_or_else(|| {
                        crate::error::AppError::InternalError(anyhow::anyhow!(
                            "repoint target: no child of {} with variant {} (validated pre-write)",
                            siblings[star].0, viewed_child_variant
                        ))
                    })?;
                let c_star_new_variant = new_variants
                    .get(&c_star)
                    .copied()
                    .ok_or_else(|| {
                        crate::error::AppError::InternalError(anyhow::anyhow!(
                            "repoint target: child {} was not reparented",
                            c_star
                        ))
                    })?;
                repoint = Some((p.clone(), c_star_new_variant));
            }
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

    // bvcv persists: skip every node in S (the rows are gone) and skip P when
    // the repoint rule fired (P already got C*'s new variant).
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

    tx.commit()
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    // 6. Response: sparse stored non-defaults (same serialization as
    //    GET /conversations/:id) so the testkit can sync its navigation state.
    let branch_viewed_child_variant = sparse_stored_bvcv(&state.db, conv_id).await?;

    Ok(Json(serde_json::json!({
        "status": "deleted",
        "branch_viewed_child_variant": branch_viewed_child_variant,
    })))
}

/// W6: validate every bvcv payload entry BEFORE any write.
///
/// - Unknown-key check (chat shape): every key must reference an existing
///   node in this conversation. All offending keys are collected and reported
///   together.
/// - Child-exists check (fork shape): every entry must point at a child
///   variant that actually exists under that node in this conversation.
async fn validate_bvcv_payload(
    state: &Arc<AppState>,
    conv_id: &str,
    bvcv: &HashMap<String, i64>,
) -> AppResult<()> {
    let mut unknown_keys: Vec<String> = Vec::new();
    for key in bvcv.keys() {
        let exists: Option<String> = sqlx::query_scalar!(
            "SELECT id FROM conversation_messages WHERE id = ? AND conversation_id = ?",
            key,
            conv_id
        )
        .fetch_optional(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        if exists.is_none() {
            unknown_keys.push(key.clone());
        }
    }
    if !unknown_keys.is_empty() {
        return Err(crate::error::AppError::ValidationError(format!(
            "branch_viewed_child_variant references unknown node(s) in conversation {}: {}",
            conv_id,
            unknown_keys.join(", ")
        )));
    }

    for (key, variant) in bvcv {
        let exists: Option<String> = sqlx::query_scalar!(
            "SELECT id FROM conversation_messages WHERE parent_message_id = ? AND conversation_id = ? AND variant = ?",
            key,
            conv_id,
            *variant
        )
        .fetch_optional(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        if exists.is_none() {
            return Err(crate::error::AppError::ValidationError(format!(
                "branch_viewed_child_variant[{}] = {} but no child with that variant exists in conversation {}",
                key, variant, conv_id
            )));
        }
    }

    Ok(())
}

/// Up-walk reachability (edit ops only): walk target → root; at each ancestor
/// on the chain, the client's declared viewed child variant (default 1 when
/// absent) must match the chain child's actual variant. A mismatch means the
/// target is not on the currently-viewed path — reject it.
///
/// Message shape is exact for chat/branch/fork.
async fn validate_viewed_path(
    state: &Arc<AppState>,
    msg_id: &str,
    bvcv: &HashMap<String, i64>,
) -> AppResult<()> {
    let mut current_id = msg_id.to_string();
    loop {
        let parent_opt = sqlx::query_scalar!(
            "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
            current_id
        )
        .fetch_optional(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        let parent_id = match parent_opt {
            Some(Some(pid)) => pid,
            _ => break, // Reached root (no parent).
        };

        let actual_variant: i64 = sqlx::query_scalar!(
            "SELECT variant FROM conversation_messages WHERE id = ?",
            current_id
        )
        .fetch_one(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        let viewed = bvcv.get(&parent_id).copied().unwrap_or(1);

        if viewed != actual_variant {
            return Err(crate::error::AppError::ValidationError(format!(
                "branch_viewed_child_variant[{}] = {} does not match child's variant {}",
                parent_id, viewed, actual_variant
            )));
        }

        current_id = parent_id;
    }

    Ok(())
}

/// Sparse stored bvcv for a conversation: message ID → viewed child variant,
/// non-default (≠1) values only — the same serialization as
/// GET /conversations/:id.
async fn sparse_stored_bvcv(
    pool: &sqlx::SqlitePool,
    conv_id: &str,
) -> AppResult<HashMap<String, i64>> {
    let rows = sqlx::query!(
        "SELECT id, branch_viewed_child_variant FROM conversation_messages WHERE conversation_id = ? ORDER BY created_at ASC",
        conv_id
    )
    .fetch_all(pool)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    Ok(rows
        .iter()
        .filter_map(|r| {
            if r.branch_viewed_child_variant != 1 {
                Some((r.id.clone(), r.branch_viewed_child_variant))
            } else {
                None
            }
        })
        .collect())
}
