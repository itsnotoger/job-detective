use axum::{extract::State, Json};
use serde::Serialize;
use std::sync::Arc;
use tracing::info;
use crate::db::AppState;
use crate::error::AppResult;
use crate::models::{Conversation, ConversationMessage};
use sqlx::Row;

/// A conversation with its messages, for the frontend sidebar.
#[derive(Serialize)]
pub struct ConversationWithMessages {
    pub id: String,
    pub application_id: Option<String>,
    pub title: String,
    pub model_id: String,
    pub selected_path: String,
    pub messages: Vec<ConversationMessage>,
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
        "SELECT id, application_id, title, model_id FROM conversations WHERE id = ?",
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
        "SELECT id, conversation_id, role, content, created_at, parent_message_id, sibling_order, version FROM conversation_messages WHERE conversation_id = ? ORDER BY created_at ASC",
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
    // Get selected_path for this conversation.
    // If empty (e.g. existing conversations before migration 0005),
    // reconstruct from message order using created_at.
    let path_row = sqlx::query!(
        "SELECT selected_path FROM conversations WHERE id = ?",
        conversation_id
    )
    .fetch_one(&state.db)
    .await
    .ok();
    let selected_path = path_row
        .map(|r| r.selected_path)
        .unwrap_or_default();

    let reconstructed_path = if selected_path == "[]" && !messages.is_empty() {
        // Reconstruct the active path from message order.
        let path_ids: Vec<String> = messages
            .iter()
            .filter(|m| m.parent_message_id.is_none())
            .filter_map(|m| m.id.clone())
            .collect();
        let ids = if path_ids.is_empty() {
            // All messages have parent_message_id set (migration linked them),
            // fall back to all message IDs in created_at order.
            messages.iter().filter_map(|m| m.id.clone()).collect()
        } else {
            // Walk the chain from roots: find the deepest child of each root.
            let mut current_ids: Vec<String> = path_ids;
            loop {
                let mut next_ids = Vec::new();
                for parent_id in &current_ids {
                    let children: Vec<String> = messages
                        .iter()
                        .filter(|m| {
                            m.parent_message_id.as_ref().map(|p| p.as_str()) == Some(parent_id.as_str())
                        })
                        .filter_map(|m| m.id.clone())
                        .collect();
                    next_ids.extend(children);
                }
                if next_ids.is_empty() {
                    break;
                }
                current_ids = next_ids;
            }
            current_ids
        };
        // Serialize to JSON string for the String field.
        serde_json::to_string(&ids).unwrap_or_default()
    } else {
        selected_path.clone()
    };

    Ok(Json(ConversationWithMessages {
        id: conv.id,
        application_id: conv.application_id,
        title: conv.title,
        model_id: conv.model_id.unwrap_or_default(),
        selected_path: reconstructed_path,
        messages,
    }))
}
