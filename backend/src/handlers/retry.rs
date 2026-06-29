use axum::{Json, extract::{Path, State}};
use std::sync::Arc;
use tracing::info;
use crate::db::AppState;
use crate::error::AppResult;
use crate::llm::{call_llm, Message, MessageRole};
use crate::models::{RetryRequest, RetryResponse};
use uuid::Uuid;

/// Retry a specific assistant message: create a sibling version and regenerate the response.
pub async fn retry_message(
    State(state): State<Arc<AppState>>,
    Path(conversation_id): Path<String>,
    Json(payload): Json<RetryRequest>,
) -> AppResult<Json<RetryResponse>> {
    let mut tx = state.db.begin().await.map_err(crate::error::AppError::DatabaseError)?;

    // 1. Validate that the target message exists in this conversation.
    let target_row = sqlx::query!(
        "SELECT id, role, content, parent_message_id, sibling_order, version \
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

    // Only assistant messages can be retried.
    if target_row.role != "assistant" {
        return Err(crate::error::AppError::ValidationError(
            "Only assistant messages can be retried".to_string(),
        ));
    }

    let target_parent = target_row.parent_message_id;
    let target_sibling_order = target_row.sibling_order;
    let target_version = target_row.version;

    // 2. Get the active path from the conversation.
    let path_json = sqlx::query!(
        "SELECT selected_path FROM conversations WHERE id = ?",
        conversation_id
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let selected_path: Vec<String> = serde_json::from_str(&path_json.selected_path)
        .unwrap_or_default();

    // 3. Find the target's position in the active path.
    let target_pos = selected_path.iter().position(|id| {
        target_row.id.as_ref().map(|s| s.as_str()) == Some(id.as_str())
    });

    if target_pos.is_none() {
        return Err(crate::error::AppError::ValidationError(
            "Cannot retry: message is not on the active path".to_string(),
        ));
    }

    // 4. Get the conversation's model_id.
    let conv_model = sqlx::query!(
        "SELECT model_id FROM conversations WHERE id = ?",
        conversation_id
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;
    let model_id = conv_model.model_id.unwrap_or_default();

    // 5. Build history from active path up to (but not including) target.
    let mut history = Vec::new();
    if let Some(pos) = target_pos {
        for msg_id in &selected_path[..pos] {
            let row = sqlx::query!(
                "SELECT role, content FROM conversation_messages WHERE id = ?",
                msg_id
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;
            history.push((row.role, row.content));
        }
    }

    // 6. Generate new assistant response via LLM.
    let reply = call_llm(
        &state.client,
        state.provider_type,
        &state.api_key,
        &state.api_url,
        &model_id,
        &build_messages(&state, &history).await,
    ).await?;

    // 7. Create sibling user message (same content as original prompt).
    let new_msg_id = Uuid::new_v4().to_string();
    let new_version = target_version + 1;
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content, parent_message_id, sibling_order, version) VALUES (?, ?, ?, ?, ?, ?, ?)",
        new_msg_id,
        conversation_id,
        "user",
        target_row.content.clone(),
        target_parent,
        target_sibling_order + 1,
        new_version,
    )
    .execute(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // 8. Create assistant message as child of the new sibling.
    let assistant_id = Uuid::new_v4().to_string();
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content, parent_message_id, sibling_order, version) VALUES (?, ?, ?, ?, ?, ?, ?)",
        assistant_id,
        conversation_id,
        "assistant",
        reply.clone(),
        new_msg_id.clone(),
        0,
        new_version,
    )
    .execute(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // 9. Update selected_path by walking the tree from the root to the new
    //    assistant message. This always produces the full path regardless of
    //    what stale path was stored before.
    let mut new_path = Vec::new();

    // Walk up from the new sibling to the root.
    let mut current_parent: Option<String> = Some(new_msg_id.clone());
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

    // Append the new assistant message.
    new_path.push(assistant_id.clone());

    let path_json = serde_json::to_string(&new_path).unwrap_or_default();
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
        "POST /conversations/:id/retry conv={} msg={} new_version={}",
        conversation_id, payload.message_id, new_version
    );
    Ok(Json(RetryResponse {
        conversation_id,
        assistant_message_id: assistant_id,
        version: new_version as i64,
        reply,
    }))
}

/// Build messages array from history pairs, prepending the system prompt.
async fn build_messages(
    state: &Arc<AppState>,
    history: &[(String, String)],
) -> Vec<Message> {
    let mut messages = Vec::new();

    // Prepend system prompt (with user background appended) if non-empty.
    let mut system_text = state.system_prompt.clone();
    let user_bg = crate::db::load_user_background(state).await;
    if !user_bg.is_empty() {
        system_text.push_str("\n\nUser Background:\n");
        system_text.push_str(&user_bg);
    }
    if !system_text.is_empty() {
        messages.push(Message {
            role: MessageRole::System,
            content: system_text,
        });
    }

    // Append conversation history.
    for (role, content) in history {
        let msg_role = match role.as_str() {
            "system" => MessageRole::System,
            "user" => MessageRole::User,
            "assistant" => MessageRole::Assistant,
            "tool" => MessageRole::Tool,
            _ => MessageRole::User,
        };
        messages.push(Message {
            role: msg_role,
            content: content.clone(),
        });
    }

    messages
}
