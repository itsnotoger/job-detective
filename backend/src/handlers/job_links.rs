//! Dynamic job links (plan 0044, Inc 3): the `conversation_applications` m2m
//! that replaced the single `conversations.application_id` column (Inc 2).
//!
//! A conversation and an application are now independent entities joined by
//! link rows. This module owns the three link endpoints:
//!
//! - `POST   /conversations/:id/applications/:application_id` — **link** a
//!   conversation to an application. Validates both ids exist BEFORE writing
//!   (calibration.rs pattern); a duplicate link is a 400 naming BOTH ids.
//! - `DELETE /conversations/:id/applications/:application_id` — **unlink**.
//!   A missing link is a loud 404 naming BOTH ids (never a silent no-op).
//! - `GET    /conversations/:id/applications` — the conversation's jobs: a
//!   bare array of the full `Application` rows it is linked to.
//! - `GET    /applications/:id/conversations` — a job's conversations: a bare
//!   array of list items (`id, title, model_id, created_at`), newest first.
//! - `GET    /applications/:id/conversations/most-recent` — **the resolver**
//!   (plan 0044 D4): the job's linked conversation with the newest last
//!   message, a zero-message conversation ranking by its `created_at`;
//!   `{"conversation_id": null}` when the job is known but unlinked.
//!
//! Unlinking never destroys either entity — only the link row is removed.

use axum::{
    extract::{Path, State},
    Json,
};
use chrono::NaiveDateTime;
use serde::Serialize;
use sqlx::FromRow;
use std::sync::Arc;

use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::models::{Application, MostRecentConversationResponse};

/// A conversation as listed under a job (`GET /applications/:id/conversations`):
/// the identity fields plus the creation timestamp the plan's contract
/// requires (the `conversations` list item in `conversations.rs` predates the
/// `created_at` column and does not carry it, so this is a dedicated type).
#[derive(FromRow, Serialize)]
pub struct JobConversationItem {
    pub id: String,
    pub title: String,
    pub model_id: Option<String>,
    pub created_at: NaiveDateTime,
}

/// `POST /conversations/:id/applications/:application_id` — link a conversation
/// to an application.
///
/// Validate-before-write (calibration.rs:84-93): the conversation and the
/// application are each checked for existence BEFORE any row is written, and a
/// duplicate link is rejected up front. The duplicate check is an explicit
/// `COUNT` on the m2m (not a parse of the sqlite unique-constraint error), so
/// it surfaces as a clean 400 naming BOTH ids — never a 500.
pub async fn link_application(
    State(state): State<Arc<AppState>>,
    Path((conv_id, app_id)): Path<(String, String)>,
) -> AppResult<Json<serde_json::Value>> {
    // (1) The conversation must exist.
    let conv = sqlx::query!("SELECT id FROM conversations WHERE id = ?", &conv_id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::DatabaseError)?;
    if conv.is_none() {
        return Err(AppError::NotFound(format!(
            "conversation {conv_id} not found"
        )));
    }

    // (2) The application must exist.
    let app = sqlx::query!("SELECT id FROM applications WHERE id = ?", &app_id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::DatabaseError)?;
    if app.is_none() {
        return Err(AppError::NotFound(format!(
            "application {app_id} not found"
        )));
    }

    // (3) A duplicate link is a 400 naming BOTH ids (the task-endorsed
    //     pre-check; never let the unique constraint 500).
    let existing = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM conversation_applications WHERE conversation_id = ? AND application_id = ?",
        &conv_id,
        &app_id
    )
    .fetch_one(&state.db)
    .await
    .map_err(AppError::DatabaseError)?;
    if existing > 0 {
        return Err(AppError::ValidationError(format!(
            "conversation {conv_id} is already linked to application {app_id}"
        )));
    }

    // (4) All validated — write the link row.
    sqlx::query!(
        "INSERT INTO conversation_applications (conversation_id, application_id) VALUES (?, ?)",
        &conv_id,
        &app_id
    )
    .execute(&state.db)
    .await
    .map_err(AppError::DatabaseError)?;

    Ok(Json(serde_json::json!({
        "status": "linked",
        "conversation_id": conv_id,
        "application_id": app_id,
    })))
}

/// `DELETE /conversations/:id/applications/:application_id` — unlink a
/// conversation from an application.
///
/// The conversation must exist (404 naming it). The link itself must exist too:
/// unlinking a pair that is NOT linked is a loud 404 naming BOTH ids — a
/// silent no-op would hide a client bug. Only the link row is removed; neither
/// entity is destroyed.
pub async fn unlink_application(
    State(state): State<Arc<AppState>>,
    Path((conv_id, app_id)): Path<(String, String)>,
) -> AppResult<Json<serde_json::Value>> {
    // (1) The conversation must exist.
    let conv = sqlx::query!("SELECT id FROM conversations WHERE id = ?", &conv_id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::DatabaseError)?;
    if conv.is_none() {
        return Err(AppError::NotFound(format!(
            "conversation {conv_id} not found"
        )));
    }

    // (2) The link must exist — a missing link is a loud 404 naming BOTH ids.
    //     (An unknown application is subsumed here: without the app there can
    //     be no link row, so the count is 0 and the 404 names both ids.)
    let existing = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM conversation_applications WHERE conversation_id = ? AND application_id = ?",
        &conv_id,
        &app_id
    )
    .fetch_one(&state.db)
    .await
    .map_err(AppError::DatabaseError)?;
    if existing == 0 {
        return Err(AppError::NotFound(format!(
            "no link between conversation {conv_id} and application {app_id}"
        )));
    }

    // (3) Remove exactly the one link row.
    sqlx::query!(
        "DELETE FROM conversation_applications WHERE conversation_id = ? AND application_id = ?",
        &conv_id,
        &app_id
    )
    .execute(&state.db)
    .await
    .map_err(AppError::DatabaseError)?;

    Ok(Json(serde_json::json!({
        "status": "unlinked",
        "conversation_id": conv_id,
        "application_id": app_id,
    })))
}

/// `GET /conversations/:id/applications` — the conversation's jobs: a bare
/// array of the FULL `Application` rows it is linked to.
///
/// The conversation must exist (404 naming it). Order is deterministic
/// (link time, then application id) so a client can rely on a stable sequence.
pub async fn list_conversation_applications(
    State(state): State<Arc<AppState>>,
    Path(conv_id): Path<String>,
) -> AppResult<Json<Vec<Application>>> {
    // The conversation must exist.
    let conv = sqlx::query!("SELECT id FROM conversations WHERE id = ?", &conv_id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::DatabaseError)?;
    if conv.is_none() {
        return Err(AppError::NotFound(format!(
            "conversation {conv_id} not found"
        )));
    }

    let rows = sqlx::query_as!(
        Application,
        r#"SELECT a.id, a.company, a.company_score, a.llm_score, a.source,
                  a.resume_version, a.job_title, a.job_description, a.applicants,
                  a.cover_letter, a.response_delay, a.initial_response,
                  a.interview_invite, a.code_challenge, a.first_interview,
                  a.tech_interview, a.declined_referred, a.score, a.reasons,
                  a.job_type, a.extra_stats, a.revision
           FROM conversation_applications ca
           JOIN applications a ON a.id = ca.application_id
           WHERE ca.conversation_id = ?
           ORDER BY ca.created_at ASC, ca.application_id ASC"#,
        &conv_id
    )
    .fetch_all(&state.db)
    .await
    .map_err(AppError::DatabaseError)?;

    Ok(Json(rows))
}

/// `GET /applications/:id/conversations` — a job's conversations: a bare
/// array of [`JobConversationItem`]s (`id, title, model_id, created_at`),
/// newest first (`created_at DESC`).
///
/// The application must exist (404 naming it).
pub async fn list_application_conversations(
    State(state): State<Arc<AppState>>,
    Path(app_id): Path<String>,
) -> AppResult<Json<Vec<JobConversationItem>>> {
    // The application must exist.
    let app = sqlx::query!("SELECT id FROM applications WHERE id = ?", &app_id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::DatabaseError)?;
    if app.is_none() {
        return Err(AppError::NotFound(format!(
            "application {app_id} not found"
        )));
    }

    let rows = sqlx::query_as!(
        JobConversationItem,
        r#"SELECT c.id, c.title, c.model_id, c.created_at
           FROM conversation_applications ca
           JOIN conversations c ON c.id = ca.conversation_id
           WHERE ca.application_id = ?
           ORDER BY c.created_at DESC, c.id DESC"#,
        &app_id
    )
    .fetch_all(&state.db)
    .await
    .map_err(AppError::DatabaseError)?;

    Ok(Json(rows))
}

/// `GET /applications/:id/conversations/most-recent` — the most-recently-
/// active resolver (plan 0044, Inc 4, D4): among the conversations linked to
/// this application, return the one with the newest last message
/// (`MAX(conversation_messages.created_at)`), falling back to the
/// conversation's own `created_at` when it has no messages. Ties break on
/// `conversation_id ASC` (the tie is semantically arbitrary; the order is
/// deterministic).
///
/// The application must exist (404 naming it) — checked BEFORE the ranking
/// query (the Inc 3 existence-check pattern). Zero linked conversations is a
/// legitimate result, NOT an error: 200 `{"conversation_id": null}` (D3) —
/// 0042's Chat action branches on it to create a fresh linked conversation.
pub async fn get_most_recent_conversation(
    State(state): State<Arc<AppState>>,
    Path(app_id): Path<String>,
) -> AppResult<Json<MostRecentConversationResponse>> {
    // (1) The application must exist — checked before the ranking query.
    let app = sqlx::query!("SELECT id FROM applications WHERE id = ?", &app_id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::DatabaseError)?;
    if app.is_none() {
        return Err(AppError::NotFound(format!(
            "application {app_id} not found"
        )));
    }

    // (2) Rank the linked conversations by most-recently-active (D4). The
    //     subquery yields one `last_active` per linked conversation; the outer
    //     ORDER BY picks the winner. Zero linked rows -> no row -> None ->
    //     {"conversation_id": null} (D3).
    let conversation_id = sqlx::query_scalar!(
        r#"SELECT conv_id FROM (
               SELECT ca.conversation_id AS conv_id,
                      COALESCE(
                          (SELECT MAX(created_at) FROM conversation_messages
                           WHERE conversation_id = ca.conversation_id),
                          (SELECT created_at FROM conversations
                           WHERE id = ca.conversation_id)
                      ) AS last_active
               FROM conversation_applications ca
               WHERE ca.application_id = ?
           )
           ORDER BY last_active DESC, conv_id ASC
           LIMIT 1"#,
        &app_id
    )
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::DatabaseError)?;

    Ok(Json(MostRecentConversationResponse {
        conversation_id,
    }))
}
