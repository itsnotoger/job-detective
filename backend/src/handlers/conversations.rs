use axum::{extract::State, Json};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Arc;
use tracing::info;
use crate::db::AppState;
use crate::error::AppResult;
use crate::models::{Conversation, ConversationMessage, ViewRequest};
use crate::tree;
use chrono::NaiveDateTime;

/// The GET /conversations/:id message projection (plan 0041 Phase 3): the DB
/// row's fields with `content` DECODED into the canonical content-block array
/// the frontend consumes. Field names mirror [`ConversationMessage`] exactly
/// — only `content`'s type changes (String → block array).
#[derive(Serialize)]
pub struct ApiConversationMessage {
    pub id: String,
    pub conversation_id: String,
    pub role: String,
    /// Decoded canonical content-block array (the DB `content` column).
    pub content: Vec<crate::content::ContentBlock>,
    /// Node kind: "text" / "tool_use" / "tool_result".
    pub content_type: String,
    pub created_at: Option<NaiveDateTime>,
    pub parent_message_id: Option<String>,
    pub variant: i64,
    pub branch_viewed_child_variant: i64,
    /// The run this node belongs to: `'r_' || <head id>` on every run member
    /// (head, tool nodes, final text), NULL on U nodes.
    pub run_id: Option<String>,
}

/// A conversation with its messages, for the frontend sidebar.
#[derive(Serialize)]
pub struct ConversationWithMessages {
    pub id: String,
    pub application_id: Option<String>,
    pub title: String,
    pub model_id: Option<String>,
    /// Root→leaf message IDs with their variant positions: `[[id, variant], ...]`.
    pub selected_path_variants: Vec<(String, i64)>,
    pub messages: Vec<ApiConversationMessage>,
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
    pub model_id: Option<String>,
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
            model_id: r.model_id,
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

    let rows = sqlx::query_as!(
        ConversationMessage,
        "SELECT id, conversation_id, role, content, content_type, created_at, parent_message_id, variant, branch_viewed_child_variant, run_id FROM conversation_messages WHERE conversation_id = ? ORDER BY created_at ASC",
        conversation_id
    )
    .fetch_all(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // API boundary (plan 0041 Phase 3): the DB `content` column is a canonical
    // content-block array, and the frontend consumes it as such — the GET
    // returns the DECODED block array + the `content_type` discriminator.
    // Decode strictly; unparseable content is a clear error, never a default.
    let messages: Vec<ApiConversationMessage> = rows
        .into_iter()
        .map(|row| {
            let content = crate::content::decode_content(&row.content)?;
            Ok(ApiConversationMessage {
                id: row.id,
                conversation_id: row.conversation_id,
                role: row.role,
                content,
                content_type: row.content_type,
                created_at: row.created_at,
                parent_message_id: row.parent_message_id,
                variant: row.variant,
                branch_viewed_child_variant: row.branch_viewed_child_variant,
                run_id: row.run_id,
            })
        })
        .collect::<AppResult<Vec<_>>>()?;

    info!(
        "GET /conversations/:id id={} msg_count={}",
        conversation_id,
        messages.len()
    );

    // Build selected_path_variants by walking the tree from root. An empty
    // conversation (no root message) is a VALID empty result, not an error:
    // walk_selected_path errors on a missing root ("No root message found"),
    // which would conflate "empty" (valid) with "corrupted non-empty"
    // (error) — so guard here. A non-empty conversation still walks (and still
    // errors on genuine corruption).
    let selected_path_variants = if messages.is_empty() {
        Vec::new()
    } else {
        tree::walk_selected_path(&state.db, &conv.id).await?
    };

    // Build the dense branch_viewed_child_variant map (plan 0050: U keys
    // only): every U node (role='user') with ≥1 child → the stored viewed head
    // variant. Non-U rows store 0 and carry no key.
    let child_parents: std::collections::HashSet<&str> = messages
        .iter()
        .filter_map(|m| m.parent_message_id.as_deref())
        .collect();
    let branch_viewed_child_variant: HashMap<String, i64> = messages
        .iter()
        .filter(|m| m.role == "user" && child_parents.contains(m.id.as_str()))
        .map(|m| (m.id.clone(), m.branch_viewed_child_variant))
        .collect();

    Ok(Json(ConversationWithMessages {
        id: conv.id,
        application_id: conv.application_id,
        title: conv.title,
        model_id: conv.model_id,
        selected_path_variants,
        messages,
        branch_viewed_child_variant,
    }))
}

/// PUT /conversations/:id/view
///
/// Persist the dense navigation state (bvcv) for a conversation with **no
/// structural change**. The request carries the COMPLETE dense map (dense in);
/// the backend validates it with the shared [`crate::handlers::bvcv::
/// validate_dense_bvcv`] under `PathCheck::None` — a pure navigation has no
/// single target to up-walk, so only the first three checks run (unknown keys,
/// missing keys, child-exists) — then persists the map. Only the stored
/// `branch_viewed_child_variant` values on the affected parent nodes change;
/// tree structure is untouched. The response echoes the persisted map (dense
/// out).
///
/// This closes the 0031 reload-revert limitation: a client can durably record
/// "the user is viewing sibling v2" between edit ops, so reloading restores the
/// last *viewed* path, not just the last *edited* path.
///
/// FRONTEND-ONLY SURFACE: this endpoint exists for the browser's durable
/// navigation (plan 0033). It is NOT a navigation primitive for the test
/// suite: the testkit produces navigation state only via the public
/// navigation ops (edit ops + `switch_sibling`) and must never call this
/// endpoint to set state — writing state directly would let a test assert the
/// view it wants instead of navigating there, hiding state-management bugs.
pub async fn put_conversation_view(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(conversation_id): axum::extract::Path<String>,
    Json(payload): Json<ViewRequest>,
) -> AppResult<Json<serde_json::Value>> {
    // A bad conversation id is a 400, not a silent no-op: the validator would
    // otherwise pass an empty tree against an empty map and echo success.
    let row = sqlx::query!("SELECT id FROM conversations WHERE id = ?", conversation_id)
        .fetch_optional(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    if row.is_none() {
        return Err(crate::error::AppError::ValidationError(format!(
            "Conversation not found: {}",
            conversation_id
        )));
    }

    // Dense bvcv validation: unknown keys, missing keys, child-exists. No
    // path check — a pure navigation declares the whole view at once.
    crate::handlers::bvcv::validate_dense_bvcv(
        &state,
        &conversation_id,
        &payload.branch_viewed_child_variant,
        crate::handlers::bvcv::PathCheck::None,
    )
    .await?;

    // Persist: scoped per-node bvcv UPDATEs in one transaction (reused query —
    // the same statement the edit op uses at apps.rs). Every key is a real
    // node with ≥1 child (checks 1-3), so each UPDATE matches exactly one row.
    let mut tx = state
        .db
        .begin()
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    for (id, variant) in &payload.branch_viewed_child_variant {
        sqlx::query!(
            "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ? AND conversation_id = ?",
            *variant,
            id,
            conversation_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }
    tx.commit()
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    info!(
        "PUT /conversations/:id/view id={} entries={}",
        conversation_id,
        payload.branch_viewed_child_variant.len()
    );

    Ok(Json(serde_json::json!({
        "status": "ok",
        "branch_viewed_child_variant": payload.branch_viewed_child_variant,
    })))
}
