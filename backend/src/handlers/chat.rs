use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tracing::info;
use crate::db::AppState;
use crate::error::AppResult;
use crate::llm::{call_llm, Message, MessageRole};
use crate::models::{ChatRequest, ChatResponse, Conversation};

/// Convert DB (role, content) pairs into `Message` structs, prepending the system prompt
/// (with user background appended).

#[derive(Serialize)]
struct InsightResult {
    tool: String,
    result: String,
}

/// Fetch message history for a conversation, ordered by creation time.
async fn fetch_history(
    state: &Arc<AppState>,
    conversation_id: &str,
) -> Result<Vec<(String, String)>, crate::error::AppError> {
    let rows = sqlx::query!(
        "SELECT role, content FROM conversation_messages WHERE conversation_id = ? ORDER BY created_at ASC",
        conversation_id
    )
    .fetch_all(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    Ok(rows
        .into_iter()
        .map(|r| (r.role, r.content))
        .collect())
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

        sqlx::query!(
            "INSERT INTO conversations (id, title, model_id, base_url, parent_id) VALUES (?, ?, ?, ?, NULL)",
            cid,
            "New Chat",
            mid,
            state.api_url.as_str()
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

    // Store the user message in the DB.
    let user_msg_id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content) VALUES (?, ?, ?, ?)",
        user_msg_id,
        conversation_id,
        "user",
        payload.message
    )
    .execute(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // Store the assistant reply in the DB.
    let assistant_msg_id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content) VALUES (?, ?, ?, ?)",
        assistant_msg_id,
        conversation_id,
        "assistant",
        reply.clone()
    )
    .execute(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    info!("POST / reply_len={} conversation_id={}", reply.len(), conversation_id);
    Ok(Json(ChatResponse {
        reply,
        conversation_id,
        model_id,
        user_message_id: user_msg_id,
        assistant_message_id: assistant_msg_id,
    }))
}
