use axum::{extract::State, Json};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Arc;
use tracing::info;
use crate::db::AppState;
use crate::error::AppResult;
use crate::models::{Conversation, ConversationMessage};

/// A conversation with its messages, for the frontend sidebar.
#[derive(Serialize)]
pub struct ConversationWithMessages {
    pub id: String,
    pub application_id: Option<String>,
    pub title: String,
    pub model_id: String,
    /// Root→leaf message IDs with their variant positions: `[[id, variant], ...]`.
    pub selected_path_variants: Vec<(String, i64)>,
    pub messages: Vec<ConversationMessage>,
    /// Sparse map of parent message ID → viewed child variant (only non-default values).
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
}

/// Conversation list item (no content).
#[derive(Serialize)]
pub struct ConversationListItem {
    pub id: String,
    pub application_id: Option<String>,
    pub title: String,
    pub model_id: String,
}

/// List all conversations for the sidebar.
pub async fn list_conversations(
    State(state): State<Arc<AppState>>,
) -> AppResult<Json<Vec<ConversationListItem>>> {
    let rows = sqlx::query!(
        r#"SELECT id, application_id, title, model_id FROM conversations ORDER BY created_at DESC"#
    )
    .fetch_all(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let conversations: Vec<ConversationListItem> = rows
        .into_iter()
        .map(|r| ConversationListItem {
            id: r.id.unwrap_or_default(),
            application_id: r.application_id,
            title: r.title,
            model_id: r.model_id.unwrap_or_default(),
        })
        .collect();

    info!("GET /conversations count={}", conversations.len());
    Ok(Json(conversations))
}

/// Get a single conversation with its full message history.
pub async fn get_conversation(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(conversation_id): axum::extract::Path<String>,
) -> AppResult<Json<ConversationWithMessages>> {
    let row = sqlx::query!(
        "SELECT id, application_id, title, model_id, selected_path FROM conversations WHERE id = ?",
        conversation_id
    )
    .fetch_one(&state.db)
    .await
    .map_err(|_| {
        crate::error::AppError::ValidationError(format!("Conversation not found: {}", conversation_id))
    })?;

    let conv = Conversation {
        id: row.id.unwrap_or_default(),
        application_id: row.application_id,
        title: row.title,
        model_id: row.model_id,
    };

    let messages = sqlx::query_as!(
        ConversationMessage,
        "SELECT id, conversation_id, role, content, created_at, parent_message_id, variant, branch_viewed_child_variant FROM conversation_messages WHERE conversation_id = ? ORDER BY created_at ASC",
        conversation_id
    )
    .fetch_all(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    info!(
        "GET /conversations/:id id={} msg_count={}",
        conversation_id,
        messages.len()
    );

    // Construct selected_path_variants by looking up each ID's variant from messages.
    let path: Vec<String> = serde_json::from_str(&row.selected_path).unwrap_or_default();
    let messages_by_id: HashMap<String, &ConversationMessage> = messages
        .iter()
        .filter_map(|m| m.id.as_deref().map(|id| (id.to_string(), m)))
        .collect();
    let selected_path_variants: Vec<(String, i64)> = path
        .iter()
        .filter_map(|id| {
            messages_by_id.get(id).map(|msg| (id.to_string(), msg.variant))
        })
        .collect();

    // Build sparse branch_viewed_child_variant map (only non-default values).
    let branch_viewed_child_variant: HashMap<String, i64> = messages
        .iter()
        .filter_map(|m| {
            m.id.as_ref().filter(|_| m.branch_viewed_child_variant != 1).map(|id| {
                (id.to_string(), m.branch_viewed_child_variant)
            })
        })
        .collect();

    Ok(Json(ConversationWithMessages {
        id: conv.id,
        application_id: conv.application_id,
        title: conv.title,
        model_id: conv.model_id.unwrap_or_default(),
        selected_path_variants,
        messages,
        branch_viewed_child_variant,
    }))
}
