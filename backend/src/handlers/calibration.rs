//! Writes here never touch conversation_messages: conversation history is immutable (prompt-cache safety).

use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::Deserialize;
use std::sync::Arc;
use tracing::info;

use crate::content::ContentBlock;
use crate::db::AppState;
use crate::error::AppResult;
use crate::handlers::user_bg::{effective_key, KeyQuery};
use crate::llm::{call_llm, CacheTtl, LlmCallParams, Message, MessageRole};
use crate::models::{
    CalibrationQuestion, DeriveBackgroundRequest, DeriveBackgroundResponse, RecordCalibrationQuestion,
    ResolveBackgroundDraftRequest, ResolveBackgroundDraftResponse, UpdateCalibrationAnswer,
};

pub async fn list_calibration_questions(
    State(state): State<Arc<AppState>>,
) -> AppResult<Json<Vec<CalibrationQuestion>>> {
    let rows = sqlx::query_as!(
        CalibrationQuestion,
        r#"SELECT id, question, answer, created_at, background_included, created_by
           FROM calibration_questions
           ORDER BY created_at ASC, rowid ASC"#
    )
    .fetch_all(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    Ok(Json(rows))
}

pub async fn record_calibration_question(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<RecordCalibrationQuestion>,
) -> AppResult<Json<serde_json::Value>> {
    let id = uuid::Uuid::new_v4().to_string();

    sqlx::query!(
        r#"INSERT INTO calibration_questions (id, question, answer, created_by)
           VALUES (?, ?, ?, ?)"#,
        id,
        payload.question,
        payload.answer,
        payload.created_by
    )
    .execute(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    Ok(Json(serde_json::json!({ "id": id })))
}

pub async fn delete_calibration_question(
    State(state): State<Arc<AppState>>,
    Path(q_id): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    let result = sqlx::query!("DELETE FROM calibration_questions WHERE id = ?", q_id)
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    if result.rows_affected() == 0 {
        return Err(crate::error::AppError::NotFound(format!("calibration question {q_id} not found")));
    }

    Ok(Json(serde_json::json!({ "id": q_id, "deleted": 1 })))
}

#[derive(Deserialize)]
pub struct DeleteAllQuery {
    pub created_by: Option<String>,
}

pub async fn delete_all_calibration_questions(
    State(state): State<Arc<AppState>>,
    Query(q): Query<DeleteAllQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let result = if let Some(creator) = q.created_by.as_deref() {
        sqlx::query!("DELETE FROM calibration_questions WHERE created_by = ?", creator).execute(&state.db).await
    } else {
        sqlx::query!("DELETE FROM calibration_questions").execute(&state.db).await
    }
    .map_err(crate::error::AppError::DatabaseError)?;

    Ok(Json(serde_json::json!({ "deleted": result.rows_affected() })))
}

pub async fn update_calibration_answer(
    State(state): State<Arc<AppState>>,
    Path(q_id): Path<String>,
    Json(payload): Json<UpdateCalibrationAnswer>,
) -> AppResult<Json<serde_json::Value>> {
    let result = sqlx::query!("UPDATE calibration_questions SET answer = ? WHERE id = ?", payload.answer, q_id)
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    if result.rows_affected() == 0 {
        return Err(crate::error::AppError::NotFound(format!("calibration question {q_id} not found")));
    }

    Ok(Json(serde_json::json!({ "id": q_id, "answer": payload.answer })))
}

/// The request's `background` is the editor's current text (possibly unsaved), NOT the saved DB row.
pub async fn derive_background(
    State(state): State<Arc<AppState>>,
    Query(q): Query<KeyQuery>,
    Json(payload): Json<DeriveBackgroundRequest>,
) -> AppResult<Json<DeriveBackgroundResponse>> {
    let model_id = payload.model_id.clone().ok_or_else(|| {
        crate::error::AppError::ValidationError("model_id is required for background derivation".to_string())
    })?;

    let background = payload.background.clone().ok_or_else(|| {
        crate::error::AppError::ValidationError("background is required for background derivation".to_string())
    })?;

    let generate_reasoning = payload.generate_reasoning.unwrap_or(true);

    let key = effective_key(&q);

    sqlx::query!("UPDATE user_background SET draft = NULL, draft_model = NULL WHERE key = ?", key)
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    let rows: Vec<CalibrationQuestion> = if let Some(creator) = payload.created_by.as_deref() {
        sqlx::query_as!(
            CalibrationQuestion,
            r#"SELECT id, question, answer, created_at, background_included, created_by
               FROM calibration_questions
               WHERE created_by = ?
               ORDER BY created_at ASC, rowid ASC"#,
            creator
        )
        .fetch_all(&state.db)
        .await
    } else {
        sqlx::query_as!(
            CalibrationQuestion,
            r#"SELECT id, question, answer, created_at, background_included, created_by
               FROM calibration_questions
               ORDER BY created_at ASC, rowid ASC"#
        )
        .fetch_all(&state.db)
        .await
    }
    .map_err(crate::error::AppError::DatabaseError)?;

    let questions = rows.iter().map(|r| format!("- Q: {} A: {}", r.question, r.answer)).collect::<Vec<_>>().join("\n");

    let values = std::collections::HashMap::from([
        ("questions".to_string(), questions),
        ("user_background".to_string(), background),
    ]);

    let system_content = crate::llm::template::resolve(&state.derive_prompt, &values)
        .map_err(|e| crate::error::AppError::InternalError(anyhow::anyhow!("derive-prompt.txt: {e}")))?;

    let user_content = "Write the updated user background.".to_string();

    let messages = vec![
        Message {
            role: MessageRole::System,
            content: vec![ContentBlock::Text { text: system_content }],
            source_id: None,
        },
        Message { role: MessageRole::User, content: vec![ContentBlock::Text { text: user_content }], source_id: None },
    ];

    let reply = call_llm(
        &state.client,
        LlmCallParams {
            provider_type: state.provider_type,
            api_key: &state.api_key,
            base_url: &state.api_url,
            model: &model_id,
            messages: &messages,
            tools: &[],
            generate_reasoning,
            // Derive flows are single-shot, non-branching: no cache markers.
            cache_ttl: CacheTtl::Off,
            branch_points: &[],
            started_relay: None,
        },
    )
    .await?
    .text();

    sqlx::query!(
        r#"INSERT INTO user_background(key, draft, draft_model) VALUES(?, ?, ?)
           ON CONFLICT(key) DO UPDATE SET draft = excluded.draft, draft_model = excluded.draft_model"#,
        key,
        reply,
        model_id
    )
    .execute(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    if let Some(creator) = payload.created_by.as_deref() {
        sqlx::query!("UPDATE calibration_questions SET background_included = 1 WHERE created_by = ?", creator)
            .execute(&state.db)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;
    } else {
        sqlx::query!("UPDATE calibration_questions SET background_included = 1")
            .execute(&state.db)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;
    }

    Ok(Json(DeriveBackgroundResponse { draft: reply, model_id }))
}

pub async fn resolve_background_draft(
    State(state): State<Arc<AppState>>,
    Query(q): Query<KeyQuery>,
    Json(_req): Json<ResolveBackgroundDraftRequest>,
) -> AppResult<Json<ResolveBackgroundDraftResponse>> {
    let key = effective_key(&q);
    sqlx::query!("UPDATE user_background SET draft = NULL, draft_model = NULL WHERE key = ?", key)
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    info!("POST /calibration/derive/resolve key={}", key);
    Ok(Json(ResolveBackgroundDraftResponse { ok: true }))
}
