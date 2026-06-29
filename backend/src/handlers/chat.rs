use axum::{extract::State, Json};
use std::sync::Arc;
use tracing::info;
use crate::db::AppState;
use crate::error::AppResult;
use crate::llm::{call_llm, Message, MessageRole};
use crate::models::{ChatRequest, ChatResponse, Conversation};

/// Convert DB (role, content) pairs into `Message` structs, prepending the system prompt
/// (with user background appended).

/// Fetch message history for a conversation, following the active path.
/// Falls back to `ORDER BY created_at ASC` when `selected_path` is empty.
async fn fetch_history(
    state: &Arc<AppState>,
    conversation_id: &str,
) -> Result<Vec<(String, String)>, crate::error::AppError> {
    // Get the selected path for this conversation.
    let path_row = sqlx::query!(
        "SELECT selected_path FROM conversations WHERE id = ?",
        conversation_id
    )
    .fetch_one(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let selected_path: Vec<String> = serde_json::from_str(&path_row.selected_path)
        .unwrap_or_default();

    // If selected_path is empty, fall back to linear ordering.
    if selected_path.is_empty() {
        let rows = sqlx::query!(
            "SELECT role, content FROM conversation_messages WHERE conversation_id = ? ORDER BY created_at ASC",
            conversation_id
        )
        .fetch_all(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        return Ok(rows
            .into_iter()
            .map(|r| (r.role, r.content))
            .collect());
    }

    // Walk the selected path to get messages in order.
    let mut history = Vec::new();
    for msg_id in &selected_path {
        let row = sqlx::query!(
            "SELECT role, content FROM conversation_messages WHERE id = ?",
            msg_id
        )
        .fetch_one(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        history.push((row.role, row.content));
    }

    Ok(history)
}


async fn build_messages(
    state: &Arc<AppState>,
    history: &[(String, String)],
    new_user_message: &str,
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

    // Append the new user message.
    messages.push(Message {
        role: MessageRole::User,
        content: new_user_message.to_string(),
    });

    messages
}

pub async fn handle_chat(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<ChatRequest>,
) -> AppResult<Json<ChatResponse>> {
    info!(
        "POST / message_len={} conversation_id={:?} model={:?}",
        payload.message.len(),
        payload.conversation_id,
        payload.model_id
    );

    let (conversation_id, model_id) = if let Some(id) = payload.conversation_id {
        let row = sqlx::query!(
            "SELECT id, application_id, title, model_id FROM conversations WHERE id = ?",
            id
        )
        .fetch_one(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        let conv = Conversation {
            id: row.id.clone().unwrap_or_default(),
            application_id: row.application_id,
            title: row.title,
            model_id: row.model_id,
        };
        (conv.id, conv.model_id.unwrap_or_default())
    } else {
        let cid = uuid::Uuid::new_v4().to_string();
        let mid = payload
            .model_id
            .clone()
            .ok_or_else(|| crate::error::AppError::ValidationError("model_id is required when creating a new conversation".to_string()))?;

        // For new conversations, start with an empty selected_path (it will be
        // extended once the first messages are inserted below).
        sqlx::query!(
            "INSERT INTO conversations (id, title, model_id, base_url, parent_id, selected_path) VALUES (?, ?, ?, ?, NULL, '[]')",
            cid,
            "New Chat",
            mid,
            state.api_url.as_str(),
        )
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        (cid, mid)
    };

    // Fetch history and build the full messages array.
    let history = fetch_history(&state, &conversation_id).await?;
    let messages = build_messages(&state, &history, &payload.message).await;

    // Call the LLM with the full conversation context.
    let reply = call_llm(
        &state.client,
        state.provider_type,
        &state.api_key,
        &state.api_url,
        &model_id,
        &messages,
    )
    .await?;

    // Determine the parent for the new user message.
    let last_parent = if conversation_id.is_empty() {
        None
    } else {
        // Get the last message on the active path.
        let path_row = sqlx::query!(
            "SELECT selected_path FROM conversations WHERE id = ?",
            conversation_id
        )
        .fetch_one(&state.db)
        .await
        .ok();

        let path: Vec<String> = path_row
            .and_then(|r| serde_json::from_str(&r.selected_path).ok())
            .unwrap_or_default();

        path.last().cloned()
    };

    // Store the user message in the DB.
    let user_msg_id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content, parent_message_id, sibling_order, version) VALUES (?, ?, ?, ?, ?, ?, ?)",
        user_msg_id,
        conversation_id,
        "user",
        payload.message,
        last_parent,
        0,
        1,
    )
    .execute(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // Store the assistant reply in the DB.
    let assistant_msg_id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content, parent_message_id, sibling_order, version) VALUES (?, ?, ?, ?, ?, ?, ?)",
        assistant_msg_id,
        conversation_id,
        "assistant",
        reply.clone(),
        user_msg_id.clone(),
        0,
        1,
    )
    .execute(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // Update selected_path to include the new messages.
    // For new conversations, start with an empty path (the INSERT didn't set it).
    // For existing conversations, extend the current path.
    let current_path = if conversation_id.is_empty() {
        Vec::new()
    } else {
        let path_row = sqlx::query!(
            "SELECT selected_path FROM conversations WHERE id = ?",
            conversation_id
        )
        .fetch_one(&state.db)
        .await
        .ok();

        path_row
            .and_then(|r| serde_json::from_str(&r.selected_path).ok())
            .unwrap_or_default()
    };
    let mut new_path = current_path;
    new_path.push(user_msg_id.clone());
    new_path.push(assistant_msg_id.clone());

    let path_json = serde_json::to_string(&new_path).unwrap_or_default();
    if !conversation_id.is_empty() {
        sqlx::query!(
            "UPDATE conversations SET selected_path = ? WHERE id = ?",
            path_json,
            conversation_id
        )
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    info!("POST / reply_len={} conversation_id={}", reply.len(), conversation_id);
    Ok(Json(ChatResponse {
        reply,
        conversation_id,
        model_id,
        user_message_id: user_msg_id,
        assistant_message_id: assistant_msg_id,
    }))
}
