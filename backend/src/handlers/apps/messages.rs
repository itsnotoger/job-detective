//! The /conversations message + run handlers: `update_message` (edit content),
//! `delete_message` (subtree delete), `delete_run` (delete a whole run), and
//! their shared delete body `execute_delete`. These lived in `apps.rs`; the
//! /applications CRUD lives on in `mod.rs`. The `apps/` name is a misnomer
//! for this family, kept because the split follows the original file.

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

/// Plan 0123 Inc 1 — read-only safety net: reject an edit/delete while a
/// generation is active in the conversation. The in-memory registry is
/// authoritative — this catches the stale-frontend case (e.g. after a reload,
/// before the `/generations` poll repopulates the client's state). Mirrors
/// the spawn-site conflict (`GenerationRegistry::insert`): a 409 naming the
/// conversation. The fork route is intentionally NOT guarded (plan 0123 item
/// 7: fork creates a new conversation; the incomplete-clone race is accepted).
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
        "SELECT id, conversation_id, parent_message_id, variant, content, provisional FROM conversation_messages WHERE id = ?",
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

    // 1b. Plan 0123 Inc 6 (edit guard): a provisional node is an in-flight
    //     branch run's run-start placeholder — it has no final content yet.
    //     Editing it would corrupt the run's promotion (which overwrites the
    //     row in place). A 400 naming the node, mirroring the branch guard.
    //     This fires BEFORE the generation-active 409 below so a mid-flight
    //     provisional node returns 400 (its specific reason), consistent
    //     with the branch/fork/continue op-guards.
    if target.provisional {
        return Err(crate::error::AppError::ValidationError(format!(
            "cannot edit: node {} is a provisional node of an in-flight branch generation (it has no final content yet) — wait for it to complete or stop it (POST /conversations/{}/stop)",
            msg_id, conv_id
        )));
    }

    // 1c. Read-only during generation (plan 0123 Inc 1): an in-flight
    //     generation owns the conversation; mutating the tree under it is a
    //     409. Placed after the provisional guard so a provisional node
    //     returns its specific 400, not the generic 409.
    assert_no_active_generation(&state.generations, conv_id)?;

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

    // An edit rebuilds the Text block from the new text, but must carry any
    // persisted Reasoning blocks over verbatim (including the Anthropic
    // signature, which is non-recoverable once dropped — plan 0071 F1).
    let current_blocks = crate::content::decode_content(&target.content)?;
    let mut new_blocks: Vec<crate::content::ContentBlock> =
        current_blocks.into_iter().filter(|b| matches!(b, crate::content::ContentBlock::Reasoning { .. })).collect();
    new_blocks.push(crate::content::ContentBlock::Text { text: payload.content });
    let new_content = crate::content::encode_content(&new_blocks)?;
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

    // Content commit: an edit changes conversation content, so bump the
    // conversation's markers in this transaction (plan 0111 Inc 3, D4).
    crate::db::bump_conversation_content(&mut tx, conv_id).await?;
    // Node-level pair (plan 0124 Inc 1): the edited node's content changed in
    // this same transaction, so bump it alongside the conversation.
    crate::db::bump_node_revision(&mut tx, msg_id).await?;
    tx.commit().await.map_err(crate::error::AppError::DatabaseError)?;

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
/// The body (everything after the target fetch + scope check) is shared
/// with `delete_run` (DELETE /conversations/:id/runs/:run_id — the run head
/// as target, the run's U node as the repack anchor) via `execute_delete`;
/// the semantics below apply to both, with P the anchor.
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

    // 0. Read-only during generation (plan 0123 Inc 1).
    assert_no_active_generation(&state.generations, conv_id)?;

    // 1. Fetch + scope target: it must exist and belong to this conversation.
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

    // 2-8. The delete body (dense bvcv validation with PathCheck::None,
    // children map, top set, S, edge rejection, post-op response map,
    // deepest-first tx) is shared with `delete_run` via `execute_delete` —
    // anchor is the target's parent (None only for a root target).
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

/// Shared delete body for `delete_message` and `delete_run`: everything
/// after the target fetch + scope check — steps 2-8 of `delete_message`'s
/// doc (dense bvcv validation with `PathCheck::None`, the children map, the
/// top set, S, the edge rejection, the post-op response map, the
/// deepest-first transaction). `anchor` is the node whose children get
/// repacked (= the target's parent; `None` only for a root target). A run
/// head always has a U parent, so on the run route the root edge rejection
/// can never fire.
async fn execute_delete(
    state: &Arc<AppState>,
    conversation_id: &str,
    target_id: &str,
    anchor: Option<&str>,
    sibling_set: bool,
    bvcv: &HashMap<String, i64>,
) -> AppResult<Json<serde_json::Value>> {
    // 2. Dense bvcv validation (pre-write): checks 1-3 only (unknown keys,
    //    missing keys, dangling variants) — no path check. A delete may
    //    target a node that is NOT on the viewed path (that is what
    //    "navigate to a different sibling" exists for). Captured: `rows` is
    //    every node of the conversation (id, variant, parent) — the source
    //    for the children map, S, the survivors, and the clamp, so no extra
    //    SELECT is needed.
    let validated = crate::handlers::bvcv::validate_dense_bvcv(
        state,
        conversation_id,
        bvcv,
        crate::handlers::bvcv::PathCheck::None,
    )
    .await?;

    // parent id -> [(child id, child variant)], variant-ascending.
    let mut children_of: HashMap<String, Vec<(String, i64)>> = HashMap::new();
    for r in &validated.rows {
        if let Some(p) = &r.parent_message_id {
            children_of.entry(p.clone()).or_default().push((r.id.clone(), r.variant));
        }
    }
    for children in children_of.values_mut() {
        children.sort_by_key(|(_, variant)| *variant);
    }

    // 3. Top-level delete set: single mode -> [T]; sibling-set mode -> every
    //    child of P (T is one of them); root target -> [T] (degenerate).
    let top_set: Vec<String> = match (sibling_set, anchor) {
        (true, Some(p)) => children_of.get(p).cloned().unwrap_or_default().into_iter().map(|(id, _)| id).collect(),
        _ => vec![target_id.to_string()],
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
    if anchor.is_none() && s_vec.len() > 1 {
        return Err(crate::error::AppError::ValidationError(format!(
            "cannot delete root message {}: deleting it would remove the whole conversation",
            target_id
        )));
    }

    // 6. P's survivors (P's children not in S, variant order) + clamp; build
    //    the post-op dense response map (== the persisted map: dense in,
    //    dense out).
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
            // P became a leaf: a leaf carries no entry.
            response.remove(p);
        } else {
            // v_old — direct index: P has ≥1 child pre-op, so the validator's
            // missing-keys check guarantees the key.
            let v_old = bvcv[p];
            // C = P's child at v_old (the client's viewed child; the
            // validator's child-exists check guarantees C exists).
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
                // The viewed child was deleted: clamp to the last survivor
                // at/before the deleted slot.
                v_old.min(m)
            } else {
                // C survives: its 1-based index within the survivors. C is
                // P's child at v_old and C ∉ S, so C ∈ survivors — the
                // position is always found (loud guard, mirroring the
                // child-exists guard above; no silent fallback).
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

    // Content commit: a delete changes conversation content, so bump the
    // conversation's markers in this transaction (plan 0111 Inc 3, D4).
    crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
    tx.commit().await.map_err(crate::error::AppError::DatabaseError)?;

    // 8. Response: the post-op dense map (== the persisted map).
    Ok(Json(serde_json::json!({
        "status": "deleted",
        "branch_viewed_child_variant": response,
    })))
}

/// DELETE /conversations/:id/runs/:run_id
///
/// Delete a whole RUN (plan 0050 increment 3: the run as unit of operation).
/// The target is the run's TOPMOST node — the run member (run_id = the
/// run's id) whose parent is not a member of the same run: the head on a
/// plain run, the staleness notice N on a branch-noticed run (plan 0078 F4 —
/// N is a run member, so the whole noticed run, notice included, is one
/// subtree). The body is the same shared subtree delete as `delete_message`
/// (`execute_delete`), with the run's U node (the topmost node's parent) as
/// the repack anchor: `delete_sibling_set` deletes every child of the U node
/// (all sibling runs), single mode deletes just this run. No path check:
/// deleting a run does not require the run to be viewed (`PathCheck::None`,
/// as in `delete_message`).
///
/// Guards before the delete body: the run id must be `'r_'`-prefixed, must
/// resolve to a head with a consistent stored run_id, must belong to the
/// URL's conversation, must have exactly ONE topmost node by run_id
/// membership (0 or >1 → loud corruption error), and that topmost node's
/// parent must be a role='user' node (the U node) or a run-boundary notice
/// (role 'synthetic', run_id NULL — the 0089 insight kind notice, a
/// creation-only conversation-kind marker, not a run member); any other
/// parent shape is corruption (no fallbacks).
pub async fn delete_run(
    State(state): State<Arc<AppState>>,
    Path((conversation_id, run_id)): Path<(String, String)>,
    Json(payload): Json<DeleteMessageRequest>,
) -> AppResult<Json<serde_json::Value>> {
    // 0. Read-only during generation (plan 0123 Inc 1).
    assert_no_active_generation(&state.generations, &conversation_id)?;

    // 1. run_id contract: must be `'r_'`-prefixed (a run id, not a bare node
    // id). A bare node id is a 400 naming the offending value.
    let head_id = match run_id.strip_prefix("r_") {
        Some(h) => h,
        None => {
            return Err(crate::error::AppError::ValidationError(format!(
                "run_id must start with 'r_' (got {})",
                run_id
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
        crate::error::AppError::NotFound(format!("run head not found for run_id {} (head id {})", run_id, head_id))
    })?;

    // 3. Consistency (corruption check): the head row's stored run_id must
    // equal the requested run_id exactly. A mismatch means the id was not this
    // row's run id — fail loudly, no fallback. EXCEPTION (plan 0102 DD1): a
    // USER run's head is the U node ITSELF (role 'user', `run_id` NULL — the
    // head is the branch point, not a run member); its run is addressed by
    // `'r_' || U.id`. Recognize that shape before the strict equality check.
    let is_user_run_head = head.role == "user" && head.run_id.is_none() && run_id == format!("r_{}", head.id);
    if !is_user_run_head && head.run_id.as_deref() != Some(run_id.as_str()) {
        return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
            "run head {} has stored run_id {:?}, but the request named {} — id/run_id mismatch (corruption)",
            head.id,
            head.run_id,
            run_id
        )));
    }

    // 4. Conversation guard: the head must belong to the URL's conversation —
    // a cross-conversation id must not silently operate on the other
    // conversation. Checked before the topmost resolution so a
    // cross-conversation head is a 404 (not a 500 from the wrong
    // conversation's tree).
    if head.conversation_id != conversation_id {
        return Err(crate::error::AppError::NotFound(format!(
            "run {} (run_id {}) is in conversation {}, not conversation {}",
            head.id, run_id, head.conversation_id, conversation_id
        )));
    }

    // 5. The delete target is the run's TOPMOST node: the run member (run_id
    // = the run's id) whose parent is NULL or NOT a member of the same run
    // (run_id membership — run ids are a first-class citizen; membership is
    // `run_id` equality, not structural inference). A plain run's topmost is
    // its head (parent = the U node, run_id NULL); a branch-noticed run's
    // (plan 0078 F4) topmost is the staleness notice N, a run member
    // (run_id = the run's id) hanging off the U node. Exactly one such row
    // must exist — zero or several means corruption, fail loudly, no
    // fallbacks. (A run-boundary notice — the 0089 insight kind notice, role
    // 'synthetic' with run_id NULL — is not a run member, so it leaves the
    // first run's head as topmost with the synthetic notice as its parent; the
    // anchor check below accepts that notice as a valid repack anchor.)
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

    // 6. The repack anchor is the topmost node's parent, which must exist and
    // be either a role=user node (the run's U node) or a run-boundary notice
    // (role 'synthetic' with run_id NULL — the 0089 insight kind notice, a
    // creation-only conversation-kind marker, not a run member). A plain
    // run's anchor is its U node; an insight conversation's FIRST run hangs
    // off the kind notice, so its anchor is that notice. A missing parent, or
    // a parent of any other shape, is corruption.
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
    // A USER run's kind notice (plan 0102 DD1): the insight kind notice N is a
    // run MEMBER of the user run — it carries `run_id = 'r_' || <its parent U
    // id>`. When a run hangs off that notice (an insight conversation's first
    // assistant run, shape U → N → head), the anchor is N — NOT a run-boundary
    // notice (run_id NULL). Recognize it: role 'synthetic' whose run_id equals
    // 'r_' || its own parent id (run ids are node-unique, so this cannot
    // false-match a branch-flow notice, whose run_id is 'r_' || its head id).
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

    // 7. The delete body: target = the run's topmost node (the head on a
    // plain run, the staleness notice on a branch-noticed run — plan 0078
    // F4), anchor = the topmost node's parent (guard 6 proved it is the U
    // node or a run-boundary notice, so the root edge rejection can never
    // fire here — a run always hangs under one of those).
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
