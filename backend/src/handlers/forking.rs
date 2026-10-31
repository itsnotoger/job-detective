//! Fork a conversation: clone the currently-viewed path into a new sibling conversation.
//!
//! The forked conversation is a **copy** of the source conversation's selected
//! path (root→down, following the dense bvcv payload — validated by the shared
//! validator, `crate::handlers::bvcv`) **truncated at the forking point**: the
//! forking point must be a node of the selected path (else 400), and the clone
//! is the root→forking-point prefix. All message IDs are regenerated (pre-
//! generated as a whole before the copy loop, so each clone can reference
//! its successor's id); the clone is a linear chain preserving the run
//! structure (plan 0050) on the three axes: U nodes at variant 0 / run_id NULL
//! / bvcv 1; run heads at variant 1 / run_id `'r_'||head` / bvcv 0; run-internal
//! members at variant 0 / the head's run_id / bvcv 0; and — a user-run member N
//! (plan 0102 DD3, the insight kind notice, `run_id = 'r_'||U.id`) at variant 1
//! / bvcv 1. Staleness notices preserve their flow (plan 0078 F4): a branch-flow
//! notice (U → N → head) is a MEMBER of the run it opens — the clone carries the
//! cloned run's run_id (`'r_'||cloned head`); a chat-flow notice (P → N → U →
//! head, or the fork point at the notice itself) is a boundary marker between
//! runs — run_id NULL. The clone's bvcv map keys every BRANCHING-POINT node with
//! a clone child (plan 0102 DD3): each U clone AND each user-run-member N clone,
//! each keyed 1 — the SAME run_id-based discriminator as bvcv.rs / conversations.rs
//! / tree.rs / tool_loop.rs (a synthetic under a U is keyed only when it is a
//! user-run member, i.e. `run_id == 'r_'||parent.id`; a branch-flow / staleness
//! notice under a U is NOT keyed).

use crate::db::AppState;
use crate::error::AppResult;
use crate::handlers::bvcv::{validate_dense_bvcv, PathCheck};
use crate::handlers::provisional;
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

    // Plan 0123 Inc 4 op-guard: the selected path is the clone's source, so it
    // must not contain a provisional node — an in-flight branch generation's
    // placeholder has no final content, and cloning it would fork a half-run
    // into the new conversation. A provisional node is always a LEAF (nothing
    // is persisted under it until it is promoted), so scanning the path for one
    // is a complete test. 400 with the escape hatch (wait or stop the run).
    {
        let path_ids: Vec<&str> = selected_path.iter().map(|(id, _)| id.as_str()).collect();
        if let Some(prov_id) = provisional::find_provisional(&validated.rows, &path_ids) {
            return Err(crate::error::AppError::ValidationError(format!(
                "cannot fork: node {prov_id} on the selected path is a provisional node of an in-flight branch generation — wait for it to complete or stop it (POST /conversations/{parent_conv_id}/stop)"
            )));
        }
    }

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

    // The fork's conversation-creating INSERT sets `updated_at` explicitly
    // (plan 0111 Inc 3): the ADD COLUMN default is a constant placeholder, not
    // `datetime('now')`. Fork does NOT bump `revision` — the new row keeps its
    // DEFAULT 0 (a fork is not a content commit; the source conversation only
    // gets navigation-only bvcv persist above), and no unseen dot is expected.
    sqlx::query!(
        "INSERT INTO conversations (id, title, model_id, updated_at) VALUES (?, ?, ?, datetime('now'))",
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
    // root), so the clone is a connected linear chain. The clone preserves the
    // two-axis run structure (plan 0050).
    // All clone ids are pre-generated BEFORE the copy loop: a run member's
    // cloned `run_id` names the CLONED head's id, which only exists once every
    // id is known.
    let new_ids: Vec<String> = (0..messages.len()).map(|_| Uuid::new_v4().to_string()).collect();

    // Run membership (the `run_id` axis) is keyed on each SOURCE node's stored
    // `run_id`, NOT on role or tree position (plan 0099 increment 7, N6): a
    // run-boundary node (source `run_id` NULL — the root U, or a chat-flow
    // staleness notice) clones with `run_id` NULL; a run member (source
    // `run_id` SET = `'r_' || <source node id>`) clones into the corresponding
    // run of the CLONED node its run_id names, recomputed as `'r_' || <cloned
    // node id>`. A branch-flow notice names its head; the insight kind notice
    // names its parent U (plan 0102 DD1: the kind notice is a member of the
    // user run, run_id `'r_' || <U id>`). A source-node-id → cloned-node-id map
    // is built over the cloned prefix; a node that is NOT in the prefix (the
    // fork point is the branch-flow notice itself, so its head is truncated out)
    // leaves no entry, and that member maps to `run_id` NULL (a boundary marker
    // with no following run) — not a panic.
    let mut head_clone: HashMap<String, String> = HashMap::new();
    for msg in messages.iter() {
        let Some(run_id) = &msg.run_id else { continue };
        // A `run_id` without the `r_` prefix is corruption, not a client
        // error: name the offending id and fail loudly.
        let head_src = run_id.strip_prefix("r_").ok_or_else(|| {
            crate::error::AppError::InternalError(anyhow::anyhow!(
                "fork clone: run_id '{}' on message {} lacks the 'r_' prefix (data corruption)",
                run_id,
                msg.id
            ))
        })?;
        if let Some(h) = messages.iter().position(|m| m.id == head_src) {
            head_clone.insert(head_src.to_string(), new_ids[h].clone());
        }
    }
    let clone_run_ids: Vec<Option<String>> = messages
        .iter()
        .map(|msg| -> AppResult<Option<String>> {
            match &msg.run_id {
                // Run-boundary node (the root U, or a chat-flow staleness
                // notice): stays a boundary in the clone.
                None => Ok(None),
                Some(run_id) => {
                    let head_src = run_id.strip_prefix("r_").ok_or_else(|| {
                        crate::error::AppError::InternalError(anyhow::anyhow!(
                            "fork clone: run_id '{}' on message {} lacks the 'r_' prefix (data corruption)",
                            run_id,
                            msg.id
                        ))
                    })?;
                    // Run member: the recomputed cloned run's id. A head not in
                    // the cloned prefix (fork point at the notice) has no entry
                    // → NULL.
                    Ok(head_clone.get(head_src).map(|cloned_head| format!("r_{cloned_head}")))
                }
            }
        })
        .collect::<AppResult<Vec<_>>>()?;
    let mut current_run_head: Option<String> = None;
    for (i, msg) in messages.iter().enumerate() {
        let new_id = new_ids[i].clone();
        // Parent = the previous copy's new id; None for the first (root).
        let parent_id_ref: Option<&str> = if i > 0 { Some(new_ids[i - 1].as_str()) } else { None };

        // Per node (three-axis model). The `run_id` axis is keyed on the
        // SOURCE node's stored `run_id` (`clone_run_ids[i]`, precomputed above):
        // a boundary node clones NULL, a run member clones the recomputed
        // `'r_' || <cloned head id>`. The `variant` axis is the tree decision
        // (which child is viewed), derived from the node's position in the
        // chain — independent of `run_id` and still positional. The `bvcv`
        // axis is the run_id-based BRANCHING-POINT discriminator (plan 0102
        // DD3), identical to bvcv.rs / conversations.rs / tree.rs /
        // tool_loop.rs: a synthetic is a branching point iff it is a user-run
        // member (run_id = 'r_' || parent.id, parent a U node).
        //   U node (role=user):              variant 0, bvcv 1 (viewed head).
        //   synthetic under a U:             variant 1; bvcv 1 only when it is a
        //                                    user-run member (a chat-kind
        //                                    staleness / branch-flow notice,
        //                                    plan 0078 B: U → N → head, has a U
        //                                    parent but an assistant-run run_id,
        //                                    so bvcv 0 — never a branch point).
        //   synthetic under a non-U:         variant 0, bvcv 0 (linear) — EXCEPT
        //                                    the DD5 staleness notice under a
        //                                    user-run-member N (U → N_user →
        //                                    N_stal → A, plan 0103 DD-C):
        //                                    variant 1, bvcv 0 (it hangs at the
        //                                    branch point's selected bvcv-1
        //                                    variant).
        //   head (first non-U after a boundary): variant 1, bvcv 0.
        //   internal (non-U after head):          variant 0, bvcv 0.
        let run_id = clone_run_ids[i].clone();
        let (variant, bvcv): (i64, i64) = if msg.role == "user" {
            current_run_head = None;
            (0, 1)
        } else if msg.role == "synthetic" {
            // Resets the run context so the NEXT non-U (the head) starts a
            // fresh run.
            current_run_head = None;
            // VARIANT axis — positional, with the DD5 exception (plan 0103
            // DD-C): a synthetic under a U is viewed at variant 1 by the U'
            // (its head hangs at variant 1); the DD5 staleness notice under a
            // user-run-member N is also variant 1 (it hangs at the branch
            // point's selected bvcv-1 variant); any other synthetic is linear
            // at variant 0.
            let variant = if i > 0
                && (messages[i - 1].role == "user"
                    || (i >= 2
                        && messages[i - 1].role == "synthetic"
                        && messages[i - 2].role == "user"
                        && messages[i - 1].run_id.as_deref() == Some(&format!("r_{}", messages[i - 2].id))))
            {
                1
            } else {
                0
            };
            // BVCV axis — the run_id-based BRANCHING-POINT discriminator
            // (plan 0102 DD3), IDENTICAL to bvcv.rs / conversations.rs /
            // tree.rs / tool_loop.rs: a synthetic is a branching point iff it
            // is a user-run member — its stored run_id is the user run's id
            // ('r_' || parent.id) AND its tree-parent (the previous copy on the
            // linear clone path) is a U node. A chat-kind staleness /
            // branch-flow notice (plan 0078 B: U → N → head) sits under a U but
            // carries the ASSISTANT run's run_id (or NULL), so it is NOT a
            // branching point — a positional prev-role check would mis-key it.
            let is_branch_point = i > 0
                && messages[i - 1].role == "user"
                && msg.run_id.as_deref() == Some(&format!("r_{}", messages[i - 1].id));
            (variant, if is_branch_point { 1 } else { 0 })
        } else {
            match current_run_head.take() {
                None => {
                    // Head: the first non-U node after a boundary.
                    current_run_head = Some(new_id.clone());
                    (1, 0)
                }
                Some(head) => {
                    // Run-internal member: the head is still `head`.
                    current_run_head = Some(head);
                    (0, 0)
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

    // 7. The clone's dense bvcv map (plan 0050, generalized to branching-point
    // keys by plan 0102 DD3). The key set is EXACTLY the BRANCHING-POINT clones
    // with ≥1 clone child — a U clone OR a user-run-member N clone (a synthetic
    // whose previous copy is a U) at index i (i < len-1) has one child (variant
    // 1), so it is keyed 1. Non-branching-point clones (run members, a chat-flow
    // staleness notice) store 0 and carry no key; the last clone has no child,
    // so it is not keyed. messages[i] and new_ids[i] are paired in order by the
    // pre-generated id vector.
    let mut branch_viewed_child_variant: HashMap<String, i64> = HashMap::new();
    for (i, message) in messages.iter().enumerate().take(clone_path.len().saturating_sub(1)) {
        // A clone is a branching point (plan 0102 DD3) iff it is a U node OR a
        // user-run-member N — a synthetic whose stored run_id is the user
        // run's id ('r_' || parent.id) AND whose parent (the previous copy on
        // the linear clone path) is a U node. This mirrors the run_id-based
        // discriminator in bvcv.rs / conversations.rs / tree.rs / tool_loop.rs
        // EXACTLY (a positional prev-role check would mis-key a chat-kind
        // staleness / branch-flow notice, plan 0078 B: U → N → head, whose N
        // sits under a U but carries the assistant run's run_id).
        let is_branch_point = message.role == "user"
            || (message.role == "synthetic"
                && i > 0
                && messages[i - 1].role == "user"
                && message.run_id.as_deref() == Some(&format!("r_{}", messages[i - 1].id)));
        if !is_branch_point {
            continue; // Run member / staleness / branch-flow notice: never keyed.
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
            "SELECT id, conversation_id, role, content, content_type, created_at, parent_message_id, variant, branch_viewed_child_variant, run_id, stop_reason, provisional, revision, last_seen_revision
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
