//! Fork a conversation: clone the currently-viewed path into a new sibling conversation.
//!
//! The forked conversation is a **copy** of the source conversation's selected
//! path (root→down, following the dense bvcv payload — validated by the shared
//! validator, `crate::handlers::bvcv`) **truncated at the forking point**: the
//! forking point must be a node of the selected path (else 400), and the clone
//! is the root→forking-point prefix. All message IDs are regenerated (pre-
//! generated as a whole before the copy loop, so each clone can reference
//! its successor's id); the clone is a linear chain preserving the two-axis
//! run structure (plan 0050): U nodes at variant 0 / run_id NULL / bvcv 1,
//! run heads at variant 1 / run_id `'r_'||head`, run-internal members at
//! variant 0 / the head's run_id / bvcv 0. Staleness notices preserve their
//! flow (plan 0078 F4): a branch-flow notice (U → N → head) is a MEMBER of
//! the run it opens — the clone carries the cloned run's run_id
//! (`'r_'||cloned head`); a chat-flow notice (P → N → U → head, or the fork
//! point at the notice itself) is a boundary marker between runs — run_id
//! NULL. The clone's bvcv map is U-keys-only: each U clone with a clone
//! child is keyed 1.

use crate::db::AppState;
use crate::error::AppResult;
use crate::handlers::bvcv::{validate_dense_bvcv, PathCheck};
use crate::models::{ForkRequest, ForkResponse};
use crate::tree;
use axum::{
    extract::{Path, State},
    Json,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;
use uuid::Uuid;

/// Fork a new conversation by cloning the selected path up to the forking point.
///
/// Conversion boundary: the shared validator (in `PathCheck::SelectedPath`
/// mode) walks root→down following the dense bvcv payload to yield the
/// selected path; the forking point must be a node of it (400 when the
/// membership test fails); the new conversation gets a COPY of the
/// root→forking-point prefix's messages with fresh IDs and linear tree
/// links.
pub async fn fork_conversation(
    State(state): State<Arc<AppState>>,
    Path(params): Path<ForkParams>,
    Json(payload): Json<ForkRequest>,
) -> AppResult<Json<ForkResponse>> {
    let parent_conv_id = &params.parent_id;
    let forking_point_id = &payload.forking_point_id;

    // 1. Verify the forking point exists and belongs to the parent conversation.
    let forking_msg = sqlx::query!(
        "SELECT id, conversation_id, role, content, parent_message_id, variant
         FROM conversation_messages WHERE id = ?",
        forking_point_id
    )
    .fetch_optional(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?
    .ok_or_else(|| crate::error::AppError::ValidationError(format!("forking point {forking_point_id} not found")))?;

    let forking_conv_id = forking_msg.conversation_id;
    if forking_conv_id != *parent_conv_id {
        return Err(crate::error::AppError::ValidationError(format!(
            "forking point {} is not in conversation {}",
            forking_point_id, parent_conv_id
        )));
    }

    // 2. Validate the dense bvcv payload against the source conversation's
    // current tree. The shared validator runs all four checks (unknown keys,
    // missing keys, child exists, path consistency) and — in
    // `PathCheck::SelectedPath` mode — walks root→down following the payload
    // to yield the selected path. That walk is total (checks 2-3 make it
    // unable to dangle) and is the path the clone is built from (truncated at
    // the forking point).
    let validated =
        validate_dense_bvcv(&state, parent_conv_id, &payload.branch_viewed_child_variant, PathCheck::SelectedPath)
            .await?;
    let selected_path = validated.selected_path.ok_or_else(|| {
        crate::error::AppError::InternalError(anyhow::anyhow!(
            "fork: validator returned no selected path despite PathCheck::SelectedPath"
        ))
    })?;

    // The forking point must be ON the selected path: the root→down walk
    // above is total, so membership in it is a complete on-path test — an
    // off-path node (e.g. a sibling head that is not the viewed one) is
    // simply not in the path. Failure is a 400 (the navigation state does
    // not select the forking point's chain); the clone is the
    // root→forking-point prefix.
    let fp_idx = selected_path.iter().position(|(id, _)| id == forking_point_id).ok_or_else(|| {
        crate::error::AppError::ValidationError(format!(
            "forking point {} is not on the selected path: branch_viewed_child_variant does not match child's variant",
            forking_point_id
        ))
    })?;

    // D7 op-legality: a CHILDLESS U (a run that never started) is not a legal
    // forking point. Forking at it would clone the root→U prefix, producing a
    // conversation ending at a childless U — a duplicate of the source's
    // pre-run state. A childless U is NOT a divergence point (there is no run
    // to diverge on): the only op it offers is `continue` (start the run),
    // which the source already offers, so the fork adds no new branching value
    // and only creates a redundant dead-end conversation. Reject, naming the
    // actual leaf state and the escape hatch (continue to start it, or delete
    // the U and chat a new question). A U WITH a run (an internal node on the
    // selected path, e.g. forking the question while a sibling run is viewed)
    // is still legal — forking at it clones the prefix and drops the run, so
    // the question can be re-run divergently.
    if forking_msg.role == "user" {
        let child_count: i64 = sqlx::query_scalar!(
            "SELECT COUNT(*) FROM conversation_messages WHERE parent_message_id = ?",
            forking_point_id
        )
        .fetch_one(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        if child_count == 0 {
            return Err(crate::error::AppError::ValidationError(format!(
                "forking point {forking_point_id} is a childless U (the run has not started): it is not a divergence point, so fork is not legal here — the clone would be a duplicate of the source's pre-run state (a conversation ending at a childless U, which is not chat-able; only `continue` can start it, which the source already offers). To start this question, use `continue`; to abandon it and ask a different question, delete the U (DELETE /conversations/:id/messages/:msg_id) and chat a new one"
            )));
        }
    }
    let clone_path = &selected_path[..=fp_idx];

    // 3. Fetch the clone's messages along the root→forking-point prefix
    // (root→down order). The reads feeding the INSERTs (message copy, title,
    // model) run BEFORE the transaction — they have no dependency on the tx
    // writes (the copy uses only role/content).
    let path_ids: Vec<String> = clone_path.iter().map(|(id, _)| id.clone()).collect();
    let messages = fetch_messages_by_ids(&state.db, &path_ids).await?;

    if messages.is_empty() {
        return Err(crate::error::AppError::InternalError(anyhow::anyhow!("No messages found along the fork path")));
    }

    // Plan 0045 D: derive the fork's membership from the cloned path's
    // `write` markers (pure decode + staleness scan, no DB) — before the tx,
    // alongside the other pre-tx reads.
    let fork_links = derive_fork_links(&messages)?;

    // 4. Create a new standalone conversation (no parent link). It inherits
    //    the parent's model_id. Membership is PATH-DERIVED (plan 0045 D): the
    //    fork links exactly the applications whose markers the cloned path
    //    carries a `write` for (create / update / take_ownership) — derived
    //    from the cloned messages' tool_result text, not copied from the
    //    parent's m2m rows (a sibling branch's app is not this path's app).
    let new_conv_id = Uuid::new_v4().to_string();
    let parent_title = get_conversation_title(&state.db, parent_conv_id).await?;
    let new_title = format!("{} (fork)", parent_title);

    // Use the same model_id as the parent conversation.
    let model_id = crate::db::get_conversation_model_id(&state.db, parent_conv_id).await?;

    // 5. Transaction: the full write set — source bvcv persist, conversation
    // INSERT, and the N message-copy INSERTs. A mid-sequence failure rolls
    // back via `Transaction: Drop` (no explicit rollback).
    let mut tx = state.db.begin().await?;

    // Persist the complete pre-op payload verbatim to the source
    // conversation. Forking switches the user to the new conversation, but
    // returning to the source must restore the path they were viewing. Every
    // key is a node of this conversation (the validator rejected unknown
    // keys); the UPDATE is scoped to the conversation.
    for (id, variant) in &payload.branch_viewed_child_variant {
        sqlx::query!(
            "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ? AND conversation_id = ?",
            *variant,
            id,
            parent_conv_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    sqlx::query!(
        "INSERT INTO conversations (id, title, model_id) VALUES (?, ?, ?)",
        new_conv_id,
        &new_title,
        &model_id,
    )
    .execute(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // Plan 0045 D: link exactly the applications whose `write` markers the
    // cloned path carries (path-derived membership) — `INSERT OR IGNORE` on
    // the m2m's unique pair, so a re-fork of the same path is a no-op.
    // (Replaces the old copy-ALL of the parent's m2m rows: a sibling branch's
    // application is not this path's application.)
    for app_id in &fork_links {
        sqlx::query!(
            "INSERT OR IGNORE INTO conversation_applications (conversation_id, application_id) VALUES (?, ?)",
            new_conv_id,
            app_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    // Copy messages into the new conversation with new UUIDs. Each copied
    // message's parent is the PREVIOUS COPIED message's new id (None for the
    // root), so the clone is a connected linear chain. The clone preserves
    // the two-axis run structure (plan 0050): `current_run_head` tracks the
    // head id of the run being cloned so run-internal members can carry the
    // right `run_id` ('r_' || head id).
    // All clone ids are pre-generated BEFORE the copy loop: the branch-flow
    // notice clone (U → N → head, plan 0078 F4) must carry the CLONED run's
    // run_id ('r_' || the cloned head's id), and the cloned head's id only
    // exists once every id is known.
    let new_ids: Vec<String> = (0..messages.len()).map(|_| Uuid::new_v4().to_string()).collect();
    let mut current_run_head: Option<String> = None;
    for (i, msg) in messages.iter().enumerate() {
        let new_id = new_ids[i].clone();
        // Parent = the previous copy's new id; None for the first (root).
        let parent_id_ref: Option<&str> = if i > 0 { Some(new_ids[i - 1].as_str()) } else { None };

        // Per node (two-axis model):
        //   U node (role=user):        variant 0, run_id NULL,            bvcv 1 (viewed head).
        //   synthetic (0043 notice):   bvcv 0; variant 1 when the previous
        //                              copy is a U node (the 0078 B
        //                              branch-flow shape U → N → head — the
        //                              clone's U' carries bvcv 1, so its
        //                              viewed child is the notice at variant
        //                              1), else variant 0 (the chat-flow
        //                              between-turns shape P → N → U → head,
        //                              where the previous copy P' is non-U
        //                              and carries no key). run_id: the
        //                              branch-flow notice is a MEMBER of the
        //                              cloned run (plan 0078 F4) — 'r_' ||
        //                              the CLONED head's id (the next clone);
        //                              the chat-flow notice sits BETWEEN two
        //                              runs (or the fork point is the notice
        //                              itself, so no head follows) — NULL.
        //   head (first non-U after U): variant 1, run_id 'r_'||new_id,   bvcv 0.
        //   internal (non-U after head): variant 0, run_id 'r_'||head,    bvcv 0.
        let (variant, run_id, bvcv): (i64, Option<String>, i64) = if msg.role == "user" {
            current_run_head = None;
            (0, None, 1)
        } else if msg.role == "synthetic" {
            // The notice is either a member of the run it opens (branch-flow
            // U → N → head, plan 0078 F4: run_id = the cloned run's id, the
            // next clone is the head) or a boundary marker BETWEEN two runs
            // (chat-flow P → N → U → head: run_id NULL — as is the
            // fork-point-at-notice edge, where no head follows). It resets
            // the run context so the NEXT non-U (the head) starts a fresh
            // run.
            current_run_head = None;
            let prev_is_user = i > 0 && messages[i - 1].role == "user";
            let notice_run_id = if prev_is_user { new_ids.get(i + 1).map(|h| format!("r_{h}")) } else { None };
            (if prev_is_user { 1 } else { 0 }, notice_run_id, 0)
        } else {
            match current_run_head.take() {
                None => {
                    // Head: the first non-U node after a U node.
                    let head_run_id = format!("r_{}", new_id);
                    current_run_head = Some(new_id.clone());
                    (1, Some(head_run_id), 0)
                }
                Some(head) => {
                    // Run-internal member: the head is still `head`.
                    let member_run_id = format!("r_{}", head);
                    current_run_head = Some(head);
                    (0, Some(member_run_id), 0)
                }
            }
        };

        // The clone preserves the node's content shape (whatever it is) along
        // with its discriminator — and its `stop_reason` verbatim (plan 0099
        // D13: a forked assistant turn keeps its raw provider reason; every
        // other role's NULL is preserved too).
        sqlx::query!(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            new_id,
            &new_conv_id,
            &msg.role,
            &msg.content,
            &msg.content_type,
            parent_id_ref,
            variant,
            run_id,
            bvcv,
            &msg.stop_reason,
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    tx.commit().await.map_err(crate::error::AppError::DatabaseError)?;

    // 6. Build selected_path_variants for the forked conversation by walking
    // the tree (on the pool, after commit). The clone is a single linear
    // path, so this is the cloned chain.
    let selected_path_variants = tree::walk_selected_path(&state.db, &new_conv_id).await?;

    // 7. The clone's dense bvcv map (plan 0050: U keys only). The key set is
    // EXACTLY the U clones with ≥1 clone child — a U clone at index i (i <
    // len-1) has one child (its head, variant 1), so it is keyed 1. Non-U
    // clones (run members) store 0 and carry no key; the last clone has no
    // child, so it is not keyed. messages[i] and new_ids[i] are paired in
    // order by the pre-generated id vector.
    let mut branch_viewed_child_variant: HashMap<String, i64> = HashMap::new();
    for (i, message) in messages.iter().enumerate().take(clone_path.len().saturating_sub(1)) {
        if message.role != "user" {
            continue; // Run member: never keyed.
        }
        let clone_id = new_ids.get(i).ok_or_else(|| {
            crate::error::AppError::InternalError(anyhow::anyhow!(
                "fork: clone id missing at index {} of the selected path",
                i
            ))
        })?;
        branch_viewed_child_variant.insert(clone_id.clone(), 1);
    }

    Ok(Json(ForkResponse { id: new_conv_id, selected_path_variants, branch_viewed_child_variant }))
}

/// Fetch messages by their IDs, preserving the order in `ids`.
async fn fetch_messages_by_ids(
    pool: &sqlx::SqlitePool,
    ids: &[String],
) -> AppResult<Vec<crate::models::ConversationMessage>> {
    let mut messages = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    for id in ids {
        let row = sqlx::query_as!(
            crate::models::ConversationMessage,
            "SELECT id, conversation_id, role, content, content_type, created_at, parent_message_id, variant, branch_viewed_child_variant, run_id, stop_reason
             FROM conversation_messages WHERE id = ?",
            id
        )
        .fetch_optional(pool)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        match row {
            Some(msg) => messages.push(msg),
            // A missing row means the validated path dangles — corruption,
            // not a client error: name the ids and fail loudly.
            None => missing.push(id.clone()),
        }
    }
    if !missing.is_empty() {
        return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
            "fork clone: expected {} path message(s), found {} — missing ids: {}",
            ids.len(),
            messages.len(),
            missing.join(", ")
        )));
    }
    Ok(messages)
}

/// Plan 0045 D: derive a fork's application membership from the cloned
/// path's markers. Decodes each message's content blocks, reuses the
/// staleness scan (`scan_block_lists`) to accumulate per-app state, and keeps
/// exactly the apps whose path carried a `write` marker (create / update /
/// take_ownership all stamp one). Returns a sorted, deduped id list.
///
/// Isolated on purpose: the derivation strategy (markers today) can be
/// swapped for another (e.g. tool-call based) later without touching the fork
/// flow. Pure — no DB, no I/O.
fn derive_fork_links(messages: &[crate::models::ConversationMessage]) -> AppResult<Vec<String>> {
    // Decode every message up front (owned), then hand the scan a set of
    // borrows into that storage — the same shape `staleness::scan_markers`
    // uses (a per-iteration local cannot outlive the loop).
    let decoded: Vec<Vec<crate::content::ContentBlock>> =
        messages.iter().map(|m| crate::content::decode_content(&m.content)).collect::<AppResult<Vec<_>>>()?;
    let block_lists: Vec<&[crate::content::ContentBlock]> = decoded.iter().map(|blocks| blocks.as_slice()).collect();
    let records = crate::staleness::scan_block_lists(&block_lists);
    let mut ids: Vec<String> = records.into_iter().filter(|(_, rec)| rec.write_seen).map(|(id, _)| id).collect();
    ids.sort();
    ids.dedup();
    Ok(ids)
}

/// Get the title of a conversation (used for naming forks).
async fn get_conversation_title(pool: &sqlx::SqlitePool, conv_id: &str) -> AppResult<String> {
    let row = sqlx::query!("SELECT title FROM conversations WHERE id = ?", conv_id)
        .fetch_one(pool)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    Ok(row.title)
}

#[derive(Deserialize)]
pub struct ForkParams {
    pub parent_id: String,
}
