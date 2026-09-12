use axum::{extract::State, Json, extract::Path};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use crate::models::{Application, ApplicationInput, ApplicationListItem, ApplicationUpdate, QueryToolRequest, QueryToolResponse, UpdateMessageRequest, DeleteMessageRequest};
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

/// `GET /applications`
///
/// Lean list projection (id, company, job_title, source, score, created_at),
/// newest first (`ORDER BY created_at DESC`) — the order the frontend list
/// view wants (recent jobs at the top).
pub async fn list_applications(
    State(state): State<Arc<AppState>>,
) -> AppResult<Json<Vec<ApplicationListItem>>> {
    let rows = sqlx::query_as!(
        ApplicationListItem,
        r#"SELECT id, company, job_title, source, score, created_at
           FROM applications ORDER BY created_at DESC"#
    )
    .fetch_all(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    Ok(Json(rows))
}

/// `GET /applications/:id`
///
/// The full row (id + every `ApplicationInput` field). 404 with the raw id in
/// the detail when no application has that id (no-obfuscation).
pub async fn get_application(
    State(state): State<Arc<AppState>>,
    Path(app_id): Path<String>,
) -> AppResult<Json<Application>> {
    let row = sqlx::query_as!(
        Application,
        r#"SELECT id, company, company_score, llm_score, source,
                  resume_version, job_title, job_description, applicants,
                  cover_letter, response_delay, initial_response, interview_invite,
                  code_challenge, first_interview, tech_interview, declined_referred,
                  score, reasons, job_type, extra_stats
           FROM applications WHERE id = ?"#,
        app_id
    )
    .fetch_optional(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let row = row.ok_or_else(|| {
        crate::error::AppError::NotFound(format!("application {app_id} not found"))
    })?;

    Ok(Json(row))
}

/// `PUT /applications/:id`
///
/// Partial update over a FIXED in-code column whitelist (`company` + the 19
/// optional `ApplicationInput` fields). Semantics:
/// - a field **present** in the JSON (including an empty string) sets that
///   column — `Some(v)` → the column becomes `v`;
/// - a field **absent or `null`** leaves the column unchanged (no column is
///   touched for it).
///
/// The UPDATE is built with `sqlx::QueryBuilder`: only literal, whitelisted
/// column names are ever pushed into the statement; all *values* are bound.
/// `fields_updated` reports how many columns the body actually set (0 when the
/// body sets none — still a success, a no-op). 404 when no application has
/// that id.
pub async fn update_application(
    State(state): State<Arc<AppState>>,
    Path(app_id): Path<String>,
    Json(payload): Json<ApplicationUpdate>,
) -> AppResult<Json<serde_json::Value>> {
    // Existence pre-check: a missing id is a 404, not a silent no-op.
    let exists = sqlx::query!("SELECT id FROM applications WHERE id = ?", app_id)
        .fetch_optional(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    if exists.is_none() {
        return Err(crate::error::AppError::NotFound(format!(
            "application {app_id} not found"
        )));
    }

    // Build the SET clause from a fixed column whitelist; bind every value.
    let mut qb = sqlx::QueryBuilder::<sqlx::Sqlite>::new("UPDATE applications SET ");
    // Counts the columns the body sets; it doubles as the "not the first
    // field" marker for comma placement (0 means nothing pushed yet).
    let mut fields_updated = 0usize;

    // Expand each whitelisted column only when the body provides it: literal
    // column names are pushed, all values are bound. `fields_updated` counts
    // the columns actually set.
    macro_rules! push_opt {
        ($qb:expr, $col:expr, $val:expr) => {
            if let Some(v) = $val.clone() {
                if fields_updated > 0 {
                    $qb.push(", ");
                }
                $qb.push($col);
                $qb.push(" = ");
                $qb.push_bind(v);
                fields_updated += 1;
            }
        };
    }

    push_opt!(qb, "company", &payload.company);
    push_opt!(qb, "company_score", &payload.company_score);
    push_opt!(qb, "llm_score", &payload.llm_score);
    push_opt!(qb, "source", &payload.source);
    push_opt!(qb, "resume_version", &payload.resume_version);
    push_opt!(qb, "job_title", &payload.job_title);
    push_opt!(qb, "job_description", &payload.job_description);
    push_opt!(qb, "applicants", &payload.applicants);
    push_opt!(qb, "cover_letter", &payload.cover_letter);
    push_opt!(qb, "response_delay", &payload.response_delay);
    push_opt!(qb, "initial_response", &payload.initial_response);
    push_opt!(qb, "interview_invite", &payload.interview_invite);
    push_opt!(qb, "code_challenge", &payload.code_challenge);
    push_opt!(qb, "first_interview", &payload.first_interview);
    push_opt!(qb, "tech_interview", &payload.tech_interview);
    push_opt!(qb, "declined_referred", &payload.declined_referred);
    push_opt!(qb, "score", &payload.score);
    push_opt!(qb, "reasons", &payload.reasons);
    push_opt!(qb, "job_type", &payload.job_type);
    push_opt!(qb, "extra_stats", &payload.extra_stats);

    // No fields provided: a no-op success (the row is untouched).
    if fields_updated == 0 {
        return Ok(Json(serde_json::json!({
            "status": "updated",
            "application_id": app_id,
            "fields_updated": 0,
        })));
    }

    qb.push(" WHERE id = ");
    qb.push_bind(&app_id);

    qb.build()
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    Ok(Json(serde_json::json!({
        "status": "updated",
        "application_id": app_id,
        "fields_updated": fields_updated,
    })))
}

/// `DELETE /applications/:id`
///
/// Deletes the job. `conversations.application_id` is `ON DELETE CASCADE` (and
/// `conversation_messages.conversation_id` cascades off it), so every linked
/// conversation and its messages are removed with it. The count of cascade-
/// removed conversations is read with a SELECT in the SAME transaction, before
/// the DELETE, and reported in the response. 404 when no application has that
/// id.
pub async fn delete_application(
    State(state): State<Arc<AppState>>,
    Path(app_id): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    let mut tx = state
        .db
        .begin()
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    // Existence + cascade count, read before the DELETE (same transaction).
    let exists = sqlx::query!("SELECT id FROM applications WHERE id = ?", app_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    if exists.is_none() {
        // Drop rolls back (a no-op here — nothing was written).
        return Err(crate::error::AppError::NotFound(format!(
            "application {app_id} not found"
        )));
    }

    let conv_count = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM conversations WHERE application_id = ?",
        app_id
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    sqlx::query!("DELETE FROM applications WHERE id = ?", app_id)
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    tx.commit()
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    Ok(Json(serde_json::json!({
        "status": "deleted",
        "application_id": app_id,
        "conversations_removed": conv_count,
    })))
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

    // An edit writes the new text as a canonical content-block array (Phase 1:
    // a single Text block) with the "text" discriminator.
    let new_content = crate::content::encode_content(&[crate::content::ContentBlock::Text {
        text: payload.content,
    }])?;
    sqlx::query!(
        "UPDATE conversation_messages SET content = ?, content_type = ? WHERE id = ? AND conversation_id = ?",
        new_content,
        "text",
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
/// Subtree delete with an optional sibling-set modifier. No reparenting:
/// the target's whole descendant subtree is removed, and the parent's
/// SURVIVING children are repacked to dense 1..M.
///
/// T = target, P = T's parent, S = the delete set (a descendant closure):
/// - single mode (default): S = {T} ∪ descendants(T)
/// - sibling-set mode (`delete_sibling_set = true`): S = every child of P
///   ∪ their descendants (all of P's children and everything below them)
/// - root target: S = {T} ∪ descendants(T) (a root has no parent, hence no
///   sibling set)
///
/// Dense contract: the request carries the COMPLETE pre-op dense map —
/// every node with ≥1 child → the viewed child's variant (including `=1`
/// entries); leaf rows carry no entry. The shared validator
/// (`bvcv::validate_dense_bvcv`) runs pre-write (before the edge rejection
/// and any transaction) and rejects unknown keys, missing keys, and
/// dangling variants — with `PathCheck::None`, no path check: a delete may
/// target a node that is NOT on the viewed path (that is what "navigate to
/// a different sibling" exists for); the path rules are this handler's own
/// (the edge rejection below). The missing-keys check guarantees every node
/// with ≥1 child is a payload key — what makes the direct payload indexings
/// below safe. The validator also returns `rows` = every node of the
/// conversation (id, variant, parent) — this handler derives the children
/// map, S, the survivors, and the clamp from `rows`, with no extra SELECT.
///
/// Repack + clamp (only when P exists): survivors = P's children not in S,
/// in variant order; M = survivors.len. The survivors are repacked to dense
/// 1..M. P's post-op bvcv, from the pre-op value v_old = payload[P] (the
/// variant P was viewing) and the viewed child C = P's child at v_old (the
/// validator's child-exists check guarantees C exists):
/// - M == 0 (P became a leaf): drop P's entry (a leaf carries no entry —
///   the dense contract's key set is exactly the nodes with ≥1 child).
/// - C ∈ S (the viewed child was deleted): new_p = v_old.min(M) — the view
///   clamps to the last survivor at/before the deleted slot.
/// - C survives: new_p = C's 1-based index within the survivors.
///
/// Edge rejection (pre-write, 400): root with children — S would be the
/// whole conversation, and there is no parent to repack ("cannot delete
/// root message …"). The old viewed-leaf rejection is REMOVED: under
/// subtree delete, deleting a leaf (including the viewed leaf) is allowed —
/// the view just clamps. Root leaf is allowed (the conversation becomes
/// empty).
///
/// The response carries the post-op dense map: payload minus every S
/// member's key (deleted rows can no longer be keys), with P set to new_p /
/// dropped per the clamp rule. It is ALSO the persisted map — dense in,
/// dense out — so the testkit can sync its navigation state.
///
/// Self-FK `parent_message_id` has no `ON DELETE` (SQLite default NO ACTION)
/// and that is deliberate: the handler deletes S deepest-first (children
/// before parents) inside the transaction, so the FK never fires for a
/// correct handler. An orphan would mean a handler bug, and NO ACTION
/// surfaces it as a constraint error instead of silently cascading.
/// Precedent: "Document, don't constrain"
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

    // 2. Dense bvcv validation (pre-write): checks 1-3 only (unknown keys,
    //    missing keys, dangling variants) — no path check. A delete may
    //    target a node that is NOT on the viewed path (that is what
    //    "navigate to a different sibling" exists for). Captured: `rows` is
    //    every node of the conversation (id, variant, parent) — the source
    //    for the children map, S, the survivors, and the clamp, so no extra
    //    SELECT is needed.
    let validated = crate::handlers::bvcv::validate_dense_bvcv(
        &state,
        conv_id,
        &payload.branch_viewed_child_variant,
        crate::handlers::bvcv::PathCheck::None,
    )
    .await?;

    // parent id -> [(child id, child variant)], variant-ascending.
    let mut children_of: HashMap<String, Vec<(String, i64)>> = HashMap::new();
    for r in &validated.rows {
        if let Some(p) = &r.parent_message_id {
            children_of
                .entry(p.clone())
                .or_default()
                .push((r.id.clone(), r.variant));
        }
    }
    for children in children_of.values_mut() {
        children.sort_by_key(|(_, variant)| *variant);
    }

    // 3. Top-level delete set: single mode -> [T]; sibling-set mode -> every
    //    child of P (T is one of them); root target -> [T] (degenerate).
    let top_set: Vec<String> = match (&parent_id, payload.delete_sibling_set) {
        (Some(p), true) => children_of
            .get(p)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|(id, _)| id)
            .collect(),
        _ => vec![target.id.clone()],
    };

    // 4. S = the descendant closure of top_set; depth = distance from the
    //    top set (top members: 0). BFS following children_of: because S is a
    //    closure, every child of a node in S is in S, so this reaches
    //    exactly S.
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

    // 5. Edge rejection (pre-write, 400): root with children — S would be
    //    the whole conversation, and there is no parent to repack. (The old
    //    viewed-leaf rejection is gone: under subtree delete, deleting a
    //    leaf — including the viewed leaf — is allowed; the view clamps.)
    if parent_id.is_none() && s_vec.len() > 1 {
        return Err(crate::error::AppError::ValidationError(format!(
            "cannot delete root message {}: deleting it would remove the whole conversation",
            msg_id
        )));
    }

    // 6. P's survivors (P's children not in S, variant order) + clamp; build
    //    the post-op dense response map (== the persisted map: dense in,
    //    dense out).
    let survivors: Vec<(String, i64)> = match &parent_id {
        Some(p) => children_of
            .get(p)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|(id, _)| !s_set.contains(id))
            .collect(),
        None => Vec::new(),
    };

    let mut response = payload.branch_viewed_child_variant.clone();
    for id in &s_vec {
        response.remove(id);
    }
    if let Some(ref p) = parent_id {
        let m = survivors.len() as i64;
        if m == 0 {
            // P became a leaf: a leaf carries no entry.
            response.remove(p);
        } else {
            // v_old — direct index: P has ≥1 child pre-op, so the validator's
            // missing-keys check guarantees the key.
            let v_old = payload.branch_viewed_child_variant[p];
            // C = P's child at v_old (the client's viewed child; the
            // validator's child-exists check guarantees C exists).
            let c_id = children_of
                .get(p)
                .and_then(|children| {
                    children
                        .iter()
                        .find(|(_, variant)| *variant == v_old)
                        .map(|(id, _)| id.clone())
                })
                .ok_or_else(|| {
                    crate::error::AppError::InternalError(anyhow::anyhow!(
                        "subtree delete: no child of {} with variant {} (validated pre-write)",
                        p, v_old
                    ))
                })?;
            let new_p = if s_set.contains(&c_id) {
                // The viewed child was deleted: clamp to the last survivor
                // at/before the deleted slot.
                v_old.min(m)
            } else {
                // C survives: its 1-based index within the survivors. C is
                // P's child at v_old and C ∉ S, so C ∈ survivors — the
                // position is always found (loud guard, mirroring the
                // child-exists guard above; no silent fallback).
                let pos = survivors
                    .iter()
                    .position(|(id, _)| id == &c_id)
                    .ok_or_else(|| {
                        crate::error::AppError::InternalError(anyhow::anyhow!(
                            "subtree delete: surviving viewed child {} not among P's survivors (validated pre-write)",
                            c_id
                        ))
                    })?;
                (pos as i64) + 1
            };
            response.insert(p.clone(), new_p);
        }
    }

    // 7. Transaction, FK-safe + collision-free:
    // (a) delete S deepest-first — a child's depth is always its parent's
    //     depth + 1, so children go before parents and the NO-ACTION
    //     self-FK never fires;
    // (b) repack P's survivors to dense 1..M ascending — survivors' old
    //     variants are a strictly-increasing sequence s_i with s_i >= i, and
    //     the deleted slots are already free after (a), so no
    //     (parent, variant) collision;
    // (c) persist the post-op bvcv map (stored == response).
    let mut tx = state.db.begin().await?;

    let mut ordered = s_vec.clone();
    ordered.sort_by(|a, b| {
        let da = depth.get(a.as_str()).copied().unwrap_or(0);
        let db = depth.get(b.as_str()).copied().unwrap_or(0);
        db.cmp(&da)
    });
    for id in &ordered {
        sqlx::query!(
            "DELETE FROM conversation_messages WHERE id = ? AND conversation_id = ?",
            id,
            conv_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }
    for (k, (id, _)) in survivors.iter().enumerate() {
        sqlx::query!(
            "UPDATE conversation_messages SET variant = ? WHERE id = ? AND conversation_id = ?",
            (k as i64) + 1,
            id,
            conv_id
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
            conv_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    tx.commit()
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    // 8. Response: the post-op dense map (== the persisted map).
    Ok(Json(serde_json::json!({
        "status": "deleted",
        "branch_viewed_child_variant": response,
    })))
}
