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

#[derive(FromRow, Serialize)]
pub struct JobConversationItem {
    pub id: String,
    pub title: String,
    pub model_id: Option<String>,
    pub created_at: NaiveDateTime,
}

pub async fn link_application(
    State(state): State<Arc<AppState>>,
    Path((conv_id, app_id)): Path<(String, String)>,
) -> AppResult<Json<serde_json::Value>> {
    let conv = sqlx::query!("SELECT id FROM conversations WHERE id = ?", &conv_id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::DatabaseError)?;
    if conv.is_none() {
        return Err(AppError::NotFound(format!("conversation {conv_id} not found")));
    }

    let app = sqlx::query!("SELECT id FROM applications WHERE id = ?", &app_id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::DatabaseError)?;
    if app.is_none() {
        return Err(AppError::NotFound(format!("application {app_id} not found")));
    }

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

pub async fn unlink_application(
    State(state): State<Arc<AppState>>,
    Path((conv_id, app_id)): Path<(String, String)>,
) -> AppResult<Json<serde_json::Value>> {
    let conv = sqlx::query!("SELECT id FROM conversations WHERE id = ?", &conv_id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::DatabaseError)?;
    if conv.is_none() {
        return Err(AppError::NotFound(format!("conversation {conv_id} not found")));
    }

    let existing = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM conversation_applications WHERE conversation_id = ? AND application_id = ?",
        &conv_id,
        &app_id
    )
    .fetch_one(&state.db)
    .await
    .map_err(AppError::DatabaseError)?;
    if existing == 0 {
        return Err(AppError::NotFound(format!("no link between conversation {conv_id} and application {app_id}")));
    }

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

pub async fn list_conversation_applications(
    State(state): State<Arc<AppState>>,
    Path(conv_id): Path<String>,
) -> AppResult<Json<Vec<Application>>> {
    let conv = sqlx::query!("SELECT id FROM conversations WHERE id = ?", &conv_id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::DatabaseError)?;
    if conv.is_none() {
        return Err(AppError::NotFound(format!("conversation {conv_id} not found")));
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

pub async fn list_application_conversations(
    State(state): State<Arc<AppState>>,
    Path(app_id): Path<String>,
) -> AppResult<Json<Vec<JobConversationItem>>> {
    let app = sqlx::query!("SELECT id FROM applications WHERE id = ?", &app_id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::DatabaseError)?;
    if app.is_none() {
        return Err(AppError::NotFound(format!("application {app_id} not found")));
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

pub async fn get_most_recent_conversation(
    State(state): State<Arc<AppState>>,
    Path(app_id): Path<String>,
) -> AppResult<Json<MostRecentConversationResponse>> {
    let app = sqlx::query!("SELECT id FROM applications WHERE id = ?", &app_id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::DatabaseError)?;
    if app.is_none() {
        return Err(AppError::NotFound(format!("application {app_id} not found")));
    }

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

    Ok(Json(MostRecentConversationResponse { conversation_id }))
}
