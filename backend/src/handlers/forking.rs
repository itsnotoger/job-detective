//! Fork a conversation: clone the currently-viewed path into a new sibling conversation.
//!
//! The forked conversation is a **copy** of the source conversation's selected
//! path (root→down, following the dense bvcv payload — validated by the shared
//! validator, `crate::handlers::bvcv`) **truncated at the forking point**: the
//! forking point must be a node of the selected path (else 400), and the clone
//! is the root→forking-point prefix. All message IDs are regenerated; the clone
//! is a linear chain, every node at variant 1, and its bvcv map is all-1s for
//! every clone node except the last.

use axum::{Json, extract::{Path, State}};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;
use uuid::Uuid;
use crate::db::AppState;
use crate::error::AppResult;
use crate::handlers::bvcv::{validate_dense_bvcv, PathCheck};
use crate::models::{ForkRequest, ForkResponse};
use crate::tree;

/// Fork a new conversation by cloning the selected path up to the forking point.
///
/// Conversion boundary: the shared validator (in `PathCheck::SelectedPath`
/// mode) walks root→down following the dense bvcv payload to yield the
/// selected path; the forking point must be a node of it (up-walk over the
/// validator's rows, 400 on the first divergence); the new conversation gets
/// a COPY of the root→forking-point prefix's messages with fresh IDs and
/// linear tree links.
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
    .ok_or_else(|| crate::error::AppError::ValidationError(format!(
        "forking point {forking_point_id} not found"
    )))?;

    let forking_conv_id = forking_msg.conversation_id;
    if forking_conv_id != *parent_conv_id {
        return Err(crate::error::AppError::ValidationError(
            format!(
                "forking point {} is not in conversation {}",
                forking_point_id, parent_conv_id
            ),
        ));
    }

    // 2. Validate the dense bvcv payload against the source conversation's
    // current tree. The shared validator runs all four checks (unknown keys,
    // missing keys, child exists, path consistency) and — in
    // `PathCheck::SelectedPath` mode — walks root→down following the payload
    // to yield the selected path. That walk is total (checks 2-3 make it
    // unable to dangle) and is the path the clone is built from (truncated at
    // the forking point, 2b).
    let validated = validate_dense_bvcv(
        &state,
        parent_conv_id,
        &payload.branch_viewed_child_variant,
        PathCheck::SelectedPath,
    )
    .await?;
    let selected_path = validated.selected_path.ok_or_else(|| {
        crate::error::AppError::InternalError(anyhow::anyhow!(
            "fork: validator returned no selected path despite PathCheck::SelectedPath"
        ))
    })?;

    // 2b. The forking point must be ON the selected path: up-walk from it over
    // the validator's rows. At each step the chain parent has ≥1 child (the
    // chain child), so check 2 guarantees its payload entry — direct index.
    // The first divergence from the viewed child is a 400 (the canonical
    // path-consistency string); a clean walk to the root means the forking
    // point is a node of the selected path, and the clone is the
    // root→forking-point prefix below.
    let rows = &validated.rows;
    let mut current = rows
        .iter()
        .find(|r| r.id == *forking_point_id)
        .ok_or_else(|| crate::error::AppError::ValidationError(format!(
            "forking point {} not found in conversation {}",
            forking_point_id, parent_conv_id)))?;
    loop {
        let parent_id = match &current.parent_message_id {
            Some(p) => p,
            None => break, // Reached root: the forking point is on the path.
        };
        let viewed = payload.branch_viewed_child_variant[parent_id];
        if viewed != current.variant {
            return Err(crate::error::AppError::ValidationError(format!(
                "branch_viewed_child_variant[{}] = {} does not match child's variant {}",
                parent_id, viewed, current.variant)));
        }
        current = rows.iter().find(|r| r.id == *parent_id).ok_or_else(|| {
            crate::error::AppError::ValidationError(format!(
                "node {} references parent {} which does not exist in conversation {}",
                current.id, parent_id, parent_conv_id))
        })?;
    }

    // The forking point is on the selected path (2b): the clone is the
    // root→forking-point prefix.
    let fp_idx = selected_path
        .iter()
        .position(|(id, _)| id == forking_point_id)
        .ok_or_else(|| crate::error::AppError::InternalError(anyhow::anyhow!(
            "fork: forking point {} not found on the validated selected path",
            forking_point_id)))?;
    let clone_path = &selected_path[..=fp_idx];

    // 3. Fetch the clone's messages along the root→forking-point prefix
    // (root→down order). The reads feeding the INSERTs (message copy, title,
    // model) run BEFORE the transaction — they have no dependency on the tx
    // writes (the copy uses only role/content).
    let path_ids: Vec<String> =
        clone_path.iter().map(|(id, _)| id.clone()).collect();
    let messages = fetch_messages_by_ids(&state.db, &path_ids).await?;

    if messages.is_empty() {
        return Err(crate::error::AppError::InternalError(
            anyhow::anyhow!("No messages found along the fork path"),
        ));
    }

    // 4. Create a new standalone conversation (no parent link). It inherits
    //    the parent's model_id and application_id (the job link): a forked
    //    conversation stays job-linked, consistent with the link-at-birth model.
    let new_conv_id = Uuid::new_v4().to_string();
    let parent_title = get_conversation_title(&state.db, parent_conv_id).await?;
    let new_title = format!("{} (fork)", parent_title);

    // Use the same model_id as the parent conversation.
    let model_id = crate::db::get_conversation_model_id(&state.db, parent_conv_id).await?;

    // Inherit the parent's job link (NULL when the parent is not job-linked).
    let application_id = crate::db::get_conversation_application_id(&state.db, parent_conv_id).await?;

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
            *variant, id, parent_conv_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    sqlx::query!(
        "INSERT INTO conversations (id, application_id, title, model_id) VALUES (?, ?, ?, ?)",
        new_conv_id,
        application_id.as_deref(),
        &new_title,
        &model_id,
    )
    .execute(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // Copy messages into the new conversation with new UUIDs. Each copied
    // message's parent is the PREVIOUS COPIED message's new id (None for the
    // root), so the clone is a connected linear chain.
    let mut new_ids: Vec<String> = Vec::with_capacity(messages.len());
    for msg in &messages {
        let new_id = Uuid::new_v4().to_string();
        // Parent = the previous copy's new id; None for the first (root).
        let parent_id_ref: Option<&str> = new_ids.last().map(|s| s.as_str());

        // Each clone is the SOLE child of its new parent (the linear clone
        // chain), so it is always variant 1. The source's variant (sibling
        // position in the original tree) has no meaning in a linear clone;
        // the response bvcv is the clone's dense all-1s map (step 7).
        sqlx::query!(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
            new_id,
            &new_conv_id,
            &msg.role,
            // Copy the canonical block array verbatim (the clone preserves the
            // node's content shape, whatever it is) along with its discriminator.
            &msg.content,
            &msg.content_type,
            parent_id_ref,
            1,
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        new_ids.push(new_id);
    }

    tx.commit()
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    // 6. Build selected_path_variants for the forked conversation by walking
    // the tree (on the pool, after commit). The clone is a single linear
    // path, so this is the cloned chain.
    let selected_path_variants = tree::walk_selected_path(&state.db, &new_conv_id).await?;

    // 7. The clone's dense bvcv map: the clone is the prefix renumbered to
    // variant 1 — a linear chain, so every clone node except the last has
    // exactly one child (variant 1). new_ids[i] is the clone of
    // clone_path[i] (the INSERT loop above pairs them in order).
    let mut branch_viewed_child_variant: HashMap<String, i64> = HashMap::new();
    for i in 0..clone_path.len().saturating_sub(1) {
        let clone_id = new_ids.get(i).ok_or_else(|| {
            crate::error::AppError::InternalError(anyhow::anyhow!(
                "fork: clone id missing at index {} of the selected path",
                i
            ))
        })?;
        branch_viewed_child_variant.insert(clone_id.clone(), 1);
    }

    Ok(Json(ForkResponse {
        id: new_conv_id,
        selected_path_variants,
        branch_viewed_child_variant,
    }))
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
            "SELECT id, conversation_id, role, content, content_type, created_at, parent_message_id, variant, branch_viewed_child_variant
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
            ids.len(), messages.len(), missing.join(", ")
        )));
    }
    Ok(messages)
}

/// Get the title of a conversation (used for naming forks).
async fn get_conversation_title(pool: &sqlx::SqlitePool, conv_id: &str) -> AppResult<String> {
    let row = sqlx::query!(
        "SELECT title FROM conversations WHERE id = ?",
        conv_id
    )
    .fetch_one(pool)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    Ok(row.title)
}

#[derive(Deserialize)]
pub struct ForkParams {
    pub parent_id: String,
}
