use axum::{Json, extract::{Path, State}};
use std::sync::Arc;
use tracing::info;
use crate::db::AppState;
use crate::error::AppResult;
use crate::llm::{build_messages, call_llm};
use crate::models::{RegenerateRequest, RegenerateResponse};
use uuid::Uuid;

/// Regenerate a specific assistant message: create a sibling version with a new response.
///
/// Conversion boundary: this function receives a message ID (tree model) and must
/// translate it to a path position to update selected_path. The target may or may not
/// be on the active path, so three cases are handled:
///
/// 1. Target on path: replace its position with the new sibling ID.
/// 2. Target off-path but parent on path: clip the path at the parent position,
///    then extend with the new sibling (tree→path conversion at branch boundary).
/// 3. Parent also off-path: append to end (edge case for deeply nested off-path siblings).
///
/// The `version` field is tree-only (no representation in selected_path).
/// The frontend tracks versions via displayedVersion (message-ID-keyed map).
pub async fn regenerate_message(
    State(state): State<Arc<AppState>>,
    Path(conversation_id): Path<String>,
    Json(payload): Json<RegenerateRequest>,
) -> AppResult<Json<RegenerateResponse>> {
    let mut tx = state.db.begin().await.map_err(crate::error::AppError::DatabaseError)?;

    // 1. Validate that the target message exists in this conversation.
    let target_row = sqlx::query!(
        "SELECT id, role, content, parent_message_id, version \
         FROM conversation_messages WHERE id = ? AND conversation_id = ?",
        payload.message_id,
        conversation_id
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| match e {
        sqlx::Error::RowNotFound => crate::error::AppError::ValidationError(
            format!("Message '{}' not found in conversation", payload.message_id),
        ),
        other => crate::error::AppError::DatabaseError(other),
    })?;

    // Only assistant messages can be regenerated.
    if target_row.role != "assistant" {
        return Err(crate::error::AppError::ValidationError(
            "Only assistant messages can be regenerated".to_string(),
        ));
    }

    let target_version = target_row.version;

    // 2. Get the active path from the conversation.
    let path_json = sqlx::query!(
        "SELECT selected_path FROM conversations WHERE id = ?",
        conversation_id
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let mut selected_path: Vec<String> = serde_json::from_str(&path_json.selected_path)
        .unwrap_or_default();

    // 3. Find the target's position in the active path (may be absent for off-path siblings).
    let target_pos = selected_path.iter().position(|id| {
        target_row.id.as_ref().map(|s| s.as_str()) == Some(id.as_str())
    });

    // 4. Build history by walking the parent chain from the target upward.
    //    This works regardless of whether the target is on the active path.
    let mut history = Vec::new();
    let mut current_id = target_row.parent_message_id.clone();
    while let Some(parent_id) = current_id {
        let parent_row = sqlx::query!(
            "SELECT role, content, parent_message_id FROM conversation_messages WHERE id = ?",
            parent_id
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| match e {
            sqlx::Error::RowNotFound => crate::error::AppError::ValidationError(
                format!("Parent message '{}' not found", parent_id),
            ),
            other => crate::error::AppError::DatabaseError(other),
        })?;
        history.push((parent_row.role, parent_row.content));
        current_id = parent_row.parent_message_id;
    }
    history.reverse(); // Walk from root to target's parent

    // 5. Get the conversation's model_id.
    let conv_model = sqlx::query!(
        "SELECT model_id FROM conversations WHERE id = ?",
        conversation_id
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;
    let model_id = conv_model.model_id.unwrap_or_default();

    // 6. Generate new assistant response via LLM.
    let reply = call_llm(
        &state.client,
        state.provider_type,
        &state.api_key,
        &state.api_url,
        &model_id,
        &build_messages(&state, &history, None).await,
    ).await?;

    // 7. Create a new assistant message as a sibling of the original.
    //    Same parent_message_id, incremented version.
    let assistant_id = Uuid::new_v4().to_string();
    let new_version = target_version + 1;
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content, parent_message_id, sibling_order, version) VALUES (?, ?, ?, ?, ?, ?, ?)",
        assistant_id,
        conversation_id,
        "assistant",
        reply.clone(),
        target_row.parent_message_id.clone(),
        0,
        new_version,
    )
    .execute(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // 8. Update selected_path.
    //    If target is on the path, replace its position with the new sibling.
    //    If target is off-path, find where the parent sits in the path and
    //    insert the new message after it (clipping the old path at the branching point).
    if let Some(pos) = target_pos {
        selected_path[pos] = assistant_id.clone();
    } else if let Some(ref parent_id) = target_row.parent_message_id {
        if let Some(parent_pos) = selected_path.iter().position(|id| {
            parent_id.as_str() == id.as_str()
        }) {
            // Clip at parent and extend with the new sibling.
            selected_path.truncate(parent_pos + 1);
            selected_path.push(assistant_id.clone());
        } else {
            // Parent not on path either — append to end.
            selected_path.push(assistant_id.clone());
        }
    } else {
        // Target has no parent (root message) — append to end.
        selected_path.push(assistant_id.clone());
    }
    let path_json = serde_json::to_string(&selected_path).unwrap_or_default();
    sqlx::query!(
        "UPDATE conversations SET selected_path = ? WHERE id = ?",
        path_json,
        conversation_id
    )
    .execute(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    tx.commit().await.map_err(crate::error::AppError::DatabaseError)?;

    info!(
        "POST /conversations/:id/regenerate conv={} msg={} new_version={}",
        conversation_id, payload.message_id, new_version
    );
    Ok(Json(RegenerateResponse {
        conversation_id,
        assistant_message_id: assistant_id,
        version: new_version as i64,
        reply,
    }))
}

