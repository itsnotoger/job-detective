use axum::{extract::State, Json};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Arc;
use tracing::info;
use crate::db::AppState;
use crate::error::AppResult;
use crate::models::{Conversation, ConversationMessage};
use crate::tree;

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
    /// Dense map: every node with ≥1 child → the stored viewed child variant.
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
            id: r.id,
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
    .map_err(|e| {
        if matches!(e, sqlx::Error::RowNotFound) {
            crate::error::AppError::ValidationError(format!("Conversation not found: {}", conversation_id))
        } else {
            crate::error::AppError::DatabaseError(e)
        }
    })?;

    let conv = Conversation {
        id: row.id,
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

    // Build selected_path_variants by walking the tree from root.
    let selected_path_variants = tree::walk_selected_path(&state.db, &conv.id).await?;

    // Build the dense branch_viewed_child_variant map: every node with ≥1
    // child → the stored viewed child variant.
    let child_parents: std::collections::HashSet<&str> = messages
        .iter()
        .filter_map(|m| m.parent_message_id.as_deref())
        .collect();
    let branch_viewed_child_variant: HashMap<String, i64> = messages
        .iter()
        .filter(|m| child_parents.contains(m.id.as_str()))
        .map(|m| (m.id.clone(), m.branch_viewed_child_variant))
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
