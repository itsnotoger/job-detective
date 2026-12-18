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

pub async fn fork_conversation(
    State(state): State<Arc<AppState>>,
    Path(params): Path<ForkParams>,
    Json(payload): Json<ForkRequest>,
) -> AppResult<Json<ForkResponse>> {
    let parent_conv_id = &params.parent_id;
    let forking_point_id = &payload.forking_point_id;

    let forking_msg = sqlx::query!(
        "SELECT id, conversation_id, role, parent_message_id, variant, run_id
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

    let validated =
        validate_dense_bvcv(&state, parent_conv_id, &payload.branch_viewed_child_variant, PathCheck::SelectedPath)
            .await?;
    let selected_path = validated.selected_path.ok_or_else(|| {
        crate::error::AppError::InternalError(anyhow::anyhow!(
            "fork: validator returned no selected path despite PathCheck::SelectedPath"
        ))
    })?;

    {
        let path_ids: Vec<&str> = selected_path.iter().map(|(id, _)| id.as_str()).collect();
        if let Some(prov_id) = provisional::find_provisional(&validated.rows, &path_ids) {
            return Err(crate::error::AppError::ValidationError(format!(
                "cannot fork: node {prov_id} on the selected path is a provisional node of an in-flight branch generation — wait for it to complete or stop it (POST /conversations/{parent_conv_id}/stop)"
            )));
        }
    }

    let fp_idx = selected_path.iter().position(|(id, _)| id == forking_point_id).ok_or_else(|| {
        crate::error::AppError::ValidationError(format!(
            "forking point {} is not on the selected path: branch_viewed_child_variant does not match child's variant",
            forking_point_id
        ))
    })?;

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

    let fp_group = run_group_key(forking_msg.run_id.as_deref(), &forking_msg.role, forking_point_id);
    if let Some(group) = fp_group {
        let witness = selected_path[fp_idx + 1..]
            .iter()
            .filter_map(|(id, _)| validated.rows.iter().find(|row| &row.id == id))
            .find(|row| run_group_key(row.run_id.as_deref(), &row.role, &row.id).as_deref() == Some(group.as_str()));
        if let Some(witness) = witness {
            let witness_id = witness.id.as_str();
            return Err(crate::error::AppError::ValidationError(format!(
                "forking point {forking_point_id} is not a run tail: its run ({group}) continues later on the selected path (member {witness_id}); fork is only legal at a run's tail - fork at the run's tail instead"
            )));
        }
    }
    let clone_path = &selected_path[..=fp_idx];

    let path_ids: Vec<String> = clone_path.iter().map(|(id, _)| id.clone()).collect();
    let messages = fetch_messages_by_ids(&state.db, &path_ids).await?;

    if messages.is_empty() {
        return Err(crate::error::AppError::InternalError(anyhow::anyhow!("No messages found along the fork path")));
    }

    // Regroup each source node's content blocks (the DB row no longer carries a
    // content column). Source data is committed, so the pool suffices here.
    let mut blocks_by_idx: Vec<Vec<crate::content::ContentBlock>> = Vec::with_capacity(messages.len());
    for m in &messages {
        blocks_by_idx.push(crate::content::regroup_blocks(&state.db, &m.id).await?);
    }

    let fork_links = derive_fork_links(&blocks_by_idx)?;

    let new_conv_id = Uuid::new_v4().to_string();
    let (parent_title, parent_kind) = get_conversation_title_and_kind(&state.db, parent_conv_id).await?;
    let new_title = format!("{} (fork)", parent_title);

    let model_id = crate::db::get_conversation_model_id(&state.db, parent_conv_id).await?;

    let mut tx = state.db.begin().await?;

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

    // A fork must inherit its source's kind; hardcoding 'chat' would silently
    // downgrade gated kinds.
    sqlx::query!(
        "INSERT INTO conversations (id, title, model_id, kind, updated_at) VALUES (?, ?, ?, ?, datetime('now'))",
        new_conv_id,
        &new_title,
        &model_id,
        &parent_kind,
    )
    .execute(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // OR IGNORE is defensive: the (conversation_id, application_id) PK makes a duplicate a no-op.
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

    let new_ids: Vec<String> = (0..messages.len()).map(|_| Uuid::new_v4().to_string()).collect();

    // A source node whose run head is NOT in the cloned prefix (e.g., the head
    // was deleted via the messages route, leaving later run members behind)
    // leaves no map entry: its member clones with `run_id` NULL (a boundary
    // marker with no following run) — not a panic.
    let mut head_clone: HashMap<String, String> = HashMap::new();
    for msg in messages.iter() {
        let Some(run_id) = &msg.run_id else { continue };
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
                None => Ok(None),
                Some(run_id) => {
                    let head_src = run_id.strip_prefix("r_").ok_or_else(|| {
                        crate::error::AppError::InternalError(anyhow::anyhow!(
                            "fork clone: run_id '{}' on message {} lacks the 'r_' prefix (data corruption)",
                            run_id,
                            msg.id
                        ))
                    })?;
                    Ok(head_clone.get(head_src).map(|cloned_head| format!("r_{cloned_head}")))
                }
            }
        })
        .collect::<AppResult<Vec<_>>>()?;
    let mut current_run_head: Option<String> = None;
    for (i, msg) in messages.iter().enumerate() {
        let new_id = new_ids[i].clone();
        let parent_id_ref: Option<&str> = if i > 0 { Some(new_ids[i - 1].as_str()) } else { None };

        let run_id = clone_run_ids[i].clone();
        let (variant, bvcv): (i64, i64) = if msg.role == "user" {
            current_run_head = None;
            (0, 1)
        } else if msg.role == "synthetic" {
            current_run_head = None;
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
            let is_branch_point = i > 0
                && messages[i - 1].role == "user"
                && msg.run_id.as_deref() == Some(&format!("r_{}", messages[i - 1].id));
            (variant, if is_branch_point { 1 } else { 0 })
        } else {
            match current_run_head.take() {
                None => {
                    current_run_head = Some(new_id.clone());
                    (1, 0)
                }
                Some(head) => {
                    current_run_head = Some(head);
                    (0, 0)
                }
            }
        };

        sqlx::query!(
            "INSERT INTO conversation_messages (id, conversation_id, role, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            new_id,
            &new_conv_id,
            &msg.role,
            parent_id_ref,
            variant,
            run_id,
            bvcv,
            &msg.stop_reason,
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        // Clone the node's content blocks in the same tx. For an R node the
        // pairing FK re-points at the cloned C (parent_id_ref == new_ids[i-1]),
        // whose blocks were inserted in the previous iteration — so the wire-id
        // match resolves against the clone, not the source.
        crate::content::insert_content_blocks(&mut tx, &new_id, &blocks_by_idx[i], parent_id_ref).await?;
    }

    tx.commit().await.map_err(crate::error::AppError::DatabaseError)?;

    let selected_path_variants = tree::walk_selected_path(&state.db, &new_conv_id).await?;

    let mut branch_viewed_child_variant: HashMap<String, i64> = HashMap::new();
    for (i, message) in messages.iter().enumerate().take(clone_path.len().saturating_sub(1)) {
        let is_branch_point = message.role == "user"
            || (message.role == "synthetic"
                && i > 0
                && messages[i - 1].role == "user"
                && message.run_id.as_deref() == Some(&format!("r_{}", messages[i - 1].id)));
        if !is_branch_point {
            continue;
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

fn run_group_key(run_id: Option<&str>, role: &str, id: &str) -> Option<String> {
    match run_id {
        Some(run_id) => Some(run_id.to_string()),
        None if role == "user" => Some(format!("r_{id}")),
        None => None,
    }
}

async fn fetch_messages_by_ids(
    pool: &sqlx::SqlitePool,
    ids: &[String],
) -> AppResult<Vec<crate::models::ConversationMessage>> {
    let mut messages = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    for id in ids {
        let row = sqlx::query_as!(
            crate::models::ConversationMessage,
            "SELECT id, conversation_id, role, created_at, parent_message_id, variant, branch_viewed_child_variant, run_id, stop_reason, provisional, revision, last_seen_revision
             FROM conversation_messages WHERE id = ?",
            id
        )
        .fetch_optional(pool)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        match row {
            Some(msg) => messages.push(msg),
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

fn derive_fork_links(blocks_by_idx: &[Vec<crate::content::ContentBlock>]) -> AppResult<Vec<String>> {
    let block_lists: Vec<&[crate::content::ContentBlock]> =
        blocks_by_idx.iter().map(|blocks| blocks.as_slice()).collect();
    let records = crate::staleness::scan_block_lists(&block_lists);
    let mut ids: Vec<String> = records.into_iter().filter(|(_, rec)| rec.write_seen).map(|(id, _)| id).collect();
    ids.sort();
    ids.dedup();
    Ok(ids)
}

async fn get_conversation_title_and_kind(pool: &sqlx::SqlitePool, conv_id: &str) -> AppResult<(String, String)> {
    let row = sqlx::query!("SELECT title, kind FROM conversations WHERE id = ?", conv_id)
        .fetch_one(pool)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    Ok((row.title, row.kind))
}

#[derive(Deserialize)]
pub struct ForkParams {
    pub parent_id: String,
}
