use axum::{Json, extract::{Path, State}};
use serde::Deserialize;
use std::sync::Arc;
use crate::db::AppState;
use crate::models::{Conversation, BranchRequest};
use uuid::Uuid;
use crate::error::AppResult;
use tracing::info;

#[derive(Deserialize)]
pub struct BranchParams {
    pub parent_id: String,
}

pub async fn branch_conversation(
    State(state): State<Arc<AppState>>,
    Path(params): Path<BranchParams>,
    Json(payload): Json<BranchRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let parent_id_str = params.parent_id;

    let mut tx = state.db.begin().await.map_err(crate::error::AppError::DatabaseError)?;

    // 1. Find the branching point message and get its tree info.
    let branching_point_row = sqlx::query!(
        "SELECT id, conversation_id, role, content, parent_message_id, sibling_order, version \
         FROM conversation_messages WHERE id = ?",
        payload.branching_point_id
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| match e {
        sqlx::Error::RowNotFound => crate::error::AppError::ValidationError(
            format!("Branching point message '{}' not found", payload.branching_point_id),
        ),
        other => crate::error::AppError::DatabaseError(other),
    })?;

    let parent_conv_row = sqlx::query!(
        "SELECT id, application_id, title, model_id FROM conversations WHERE id = ?",
        parent_id_str
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let parent_conv = Conversation {
        id: parent_conv_row.id.clone().unwrap_or_default(),
        application_id: parent_conv_row.application_id.clone(),
        title: parent_conv_row.title,
        model_id: parent_conv_row.model_id,
    };

    // 2. Create sibling message in the ORIGINAL conversation (tree model).
    let new_sibling_id = Uuid::new_v4().to_string();
    let new_sibling_version = branching_point_row.version + 1;
    let target_parent = branching_point_row.parent_message_id.clone();
    let new_sibling_order = branching_point_row.sibling_order + 1;

    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content, parent_message_id, sibling_order, version) VALUES (?, ?, ?, ?, ?, ?, ?)",
        new_sibling_id,
        parent_id_str,
        branching_point_row.role,
        branching_point_row.content,
        target_parent,
        new_sibling_order,
        new_sibling_version,
    )
    .execute(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // 3. Shallow clone: copy only messages on the active path up to branching point.
    let path_row = sqlx::query!(
        "SELECT selected_path FROM conversations WHERE id = ?",
        parent_id_str
    )
    .fetch_one(&mut *tx)
    .await
    .ok();

    let selected_path: Vec<String> = path_row
        .and_then(|r| serde_json::from_str(&r.selected_path).ok())
        .unwrap_or_default();

    let new_cid = Uuid::new_v4().to_string();
    let new_title = format!("Branch of {}", parent_conv.title);

    // Build the path for the new branch by walking up from the new sibling to the root.
    let mut new_path = Vec::new();
    let mut current_parent: Option<String> = Some(new_sibling_id.clone());
    let mut ancestors = Vec::new();
    while let Some(parent_id) = current_parent {
        let parent_row = sqlx::query!(
            "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
            parent_id
        )
        .fetch_one(&mut *tx)
        .await
        .ok();

        ancestors.push(parent_id);
        current_parent = parent_row.and_then(|r| r.parent_message_id);
    }
    ancestors.reverse();
    new_path.extend(ancestors);

    // Create the new conversation with the correct initial selected_path.
    let path_json = serde_json::to_string(&new_path).unwrap_or_default();
    sqlx::query!(
        "INSERT INTO conversations (id, application_id, title, model_id, base_url, parent_id, selected_path) VALUES (?, ?, ?, ?, ?, ?, ?)",
        new_cid,
        parent_conv.application_id,
        new_title,
        parent_conv.model_id,
        state.api_url.as_str(),
        parent_id_str,
        path_json,
    )
    .execute(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // Walk the selected path up to (and including) the branching point, copy those messages.
    // If the branching point is not on selected_path (e.g. empty path), fall back to
    // walking the parent chain from the branching point to find all ancestors.
    let branch_idx = selected_path.iter().position(|id| {
        branching_point_row.id.as_ref().map(|s| s.as_str()) == Some(id.as_str())
    });
    let path_ids: Vec<String> = if let Some(pos) = branch_idx {
        let mut ids = selected_path[..=pos].to_vec();
        ids[pos] = new_sibling_id.clone();
        ids
    } else {
        // Fallback: walk parent chain from the branching point to the root.
        let mut ancestors = Vec::new();
        let mut current_id = branching_point_row.id.as_ref().cloned();
        let mut visited = std::collections::HashSet::new();
        while let Some(id) = current_id {
            if !visited.insert(id.clone()) {
                break; // cycle detected
            }
            ancestors.push(id.clone());
            current_id = sqlx::query!(
                "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
                id
            )
            .fetch_one(&mut *tx)
            .await
            .ok()
            .and_then(|r| r.parent_message_id);
        }
        ancestors
    };

    for msg_id in &path_ids {
        let row = sqlx::query!(
            "SELECT id, conversation_id, role, content, parent_message_id, sibling_order, version \
             FROM conversation_messages WHERE id = ?",
            msg_id
        )
        .fetch_one(&mut *tx)
        .await
        .ok();

        if let Some(msg) = row {
            let new_msg_id = Uuid::new_v4().to_string();
            // Clone parent_message_id: if the parent is in the cloned set, remap it.
            let cloned_parent = msg.parent_message_id.clone().and_then(|p_id| {
                // Check if parent is in the path being cloned.
                path_ids.iter().position(|pid| pid == &p_id).map(|_p_idx| {
                    // Parent is in the cloned set, so keep the same parent link
                    // (it will be in the new conversation too).
                    p_id
                })
            });

            sqlx::query!(
                "INSERT INTO conversation_messages (id, conversation_id, role, content, parent_message_id, sibling_order, version) VALUES (?, ?, ?, ?, ?, ?, ?)",
                new_msg_id,
                new_cid.clone(),
                msg.role,
                msg.content,
                cloned_parent,
                msg.sibling_order,
                msg.version,
            )
            .execute(&mut *tx)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;
        }
    }

    tx.commit().await.map_err(crate::error::AppError::DatabaseError)?;

    info!(
        "POST /conversations/:id/branch conv={} branching_point={} new_sibling={} new_conv={}",
        parent_id_str, payload.branching_point_id, new_sibling_id, new_cid
    );
    Ok(Json(serde_json::json!({
        "id": new_cid,
        "title": new_title,
        "sibling_id": new_sibling_id,
    })))
}
