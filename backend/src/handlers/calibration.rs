//! Calibration Q&A endpoints (plan 0036) — the learning loop.
//!
//! - `GET /calibration/questions` (opt `?application_id=`): the recorded Q&A,
//!   all or for one job.
//! - `POST /calibration/questions`: record one Q&A (the user's own words).
//! - `POST /calibration/suggest`: LLM-**suggested** questions (NOT saved) —
//!   the user picks which apply and answers them in their own words.
//! - `POST /calibration/derive`: LLM-**proposed** background draft (NOT saved)
//!   — shown for review; saving is the user's explicit `PUT /user-background`.
//!
//! **Sign-off boundary:** suggest and derive are read-only with respect to
//! persisted state. `derive` MUST NOT write `user_background` — no upsert,
//! no INSERT, no UPDATE of that table. The draft is a proposal only.

use axum::{
    extract::{Query, State},
    Json,
};
use std::sync::Arc;

use crate::db::AppState;
use crate::error::AppResult;
use crate::content::ContentBlock;
use crate::llm::{call_llm, Message, MessageRole};
use crate::models::{
    CalibrationQuestion, CalibrationQuestionsQuery, DeriveBackgroundRequest,
    DeriveBackgroundResponse, RecordCalibrationQuestion, SuggestQuestionsRequest,
    SuggestQuestionsResponse,
};

/// `GET /calibration/questions` (optional `?application_id=`).
///
/// Deterministic ordering, pinned by an integration test:
/// `ORDER BY created_at ASC, rowid ASC`. `created_at` is second-resolution
/// TEXT (`datetime('now')`), so same-second rows tie on it; `rowid` (implicit
/// on this non-INTEGER-PK table, assigned in insertion order) breaks those
/// ties to a stable insertion order. A missing `application_id` filter is a
/// plain read — it returns whatever rows exist (possibly none), never a 404.
pub async fn list_calibration_questions(
    State(state): State<Arc<AppState>>,
    Query(q): Query<CalibrationQuestionsQuery>,
) -> AppResult<Json<Vec<CalibrationQuestion>>> {
    let rows = match &q.application_id {
        Some(app_id) => {
            sqlx::query_as!(
                CalibrationQuestion,
                r#"SELECT id, application_id, question, answer, created_at
                   FROM calibration_questions
                   WHERE application_id = ?
                   ORDER BY created_at ASC, rowid ASC"#,
                app_id
            )
            .fetch_all(&state.db)
            .await
        }
        None => {
            sqlx::query_as!(
                CalibrationQuestion,
                r#"SELECT id, application_id, question, answer, created_at
                   FROM calibration_questions
                   ORDER BY created_at ASC, rowid ASC"#
            )
            .fetch_all(&state.db)
            .await
        }
    }
    .map_err(crate::error::AppError::DatabaseError)?;

    Ok(Json(rows))
}

/// `POST /calibration/questions` — record one Q&A (the user's own words).
///
/// Returns `{"id"}`. A provided `application_id` must name an existing job —
/// a missing one is a 404 that names the id (mirroring `apps.rs`). No
/// `model_id` is involved: recording is a plain write of the user's words.
pub async fn record_calibration_question(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<RecordCalibrationQuestion>,
) -> AppResult<Json<serde_json::Value>> {
    let id = uuid::Uuid::new_v4().to_string();

    // A provided application_id must exist (no-obfuscation 404, like apps.rs).
    if let Some(ref app_id) = payload.application_id {
        let exists = sqlx::query!("SELECT id FROM applications WHERE id = ?", app_id)
            .fetch_optional(&state.db)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;
        if exists.is_none() {
            return Err(crate::error::AppError::NotFound(format!(
                "application {app_id} not found"
            )));
        }
    }

    sqlx::query!(
        r#"INSERT INTO calibration_questions (id, application_id, question, answer)
           VALUES (?, ?, ?, ?)"#,
        id,
        payload.application_id,
        payload.question,
        payload.answer
    )
    .execute(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    Ok(Json(serde_json::json!({ "id": id })))
}

/// `POST /calibration/suggest` — LLM-suggested calibration questions (NOT
/// saved). The user picks which apply and answers them in their own words.
///
/// `model_id` is required — a missing one is a 400 that names `model_id`,
/// exactly like `/analyze`. It is checked **before** any job lookup, so a
/// missing `model_id` 400s regardless of whether a job exists.
///
/// **Mock-determinism contract (load-bearing for tests):** the prompt is a
/// single `[System, User]` call with NO Assistant message, so the mock
/// provider echoes the LAST User message byte-for-byte:
/// ```text
/// reply = "mock llm response for user message: <user content>"
/// ```
/// The System message carries the OUTPUT contract (one question per line, no
/// numbering/preamble); the User message carries the DATA (the job's
/// `job_description` + the current background). `suggestions` is the
/// non-empty lines of the reply. Because the User message is always non-empty
/// (an absent section uses a placeholder), the reply always has at least one
/// non-empty line — so `suggestions` is always non-empty with **no fallback**.
pub async fn suggest_questions(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<SuggestQuestionsRequest>,
) -> AppResult<Json<SuggestQuestionsResponse>> {
    // model_id first (400 naming it), like /analyze — before any job lookup.
    let model_id = payload
        .model_id
        .clone()
        .ok_or_else(|| {
            crate::error::AppError::ValidationError(
                "model_id is required for question suggestion".to_string(),
            )
        })?;

    // The job's description (404 naming the id if the job does not exist).
    // No job → no description (a placeholder keeps the prompt well-formed).
    let job_description = match &payload.application_id {
        Some(app_id) => {
            let row = sqlx::query_scalar!(
                "SELECT job_description FROM applications WHERE id = ?",
                app_id
            )
            .fetch_optional(&state.db)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;
            let row = row.ok_or_else(|| {
                crate::error::AppError::NotFound(format!("application {app_id} not found"))
            })?;
            row.unwrap_or_else(|| "(no job description provided)".to_string())
        }
        None => "(no job description provided)".to_string(),
    };

    let user_bg = crate::db::load_user_background(&state).await?;
    let background = if user_bg.is_empty() {
        "(no current background)".to_string()
    } else {
        user_bg
    };

    let system_content = "You are a career coach helping a user calibrate their job search. \
Given the job description and the user's background, suggest calibration questions \
that reveal the user's preferences and priorities for this role. \
Output exactly one question per line. No numbering, no preamble, no trailing text.";

    let user_content =
        format!("Job description:\n{job_description}\n\nCurrent background:\n{background}");

    let messages = vec![
        Message {
            role: MessageRole::System,
            content: vec![ContentBlock::Text {
                text: system_content.to_string(),
            }],
        },
        Message {
            role: MessageRole::User,
            content: vec![ContentBlock::Text { text: user_content }],
        },
    ];

    let reply = call_llm(
        &state.client,
        state.provider_type,
        &state.api_key,
        &state.api_url,
        &model_id,
        &messages,
        &[], // calibration suggest/derive: no native tools
        true, // calibration has no reasoning toggle: the documented default
    )
    .await?
    .text();

    // One question per line: the non-empty, trimmed lines of the reply.
    let suggestions: Vec<String> = reply
        .lines()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect();

    Ok(Json(SuggestQuestionsResponse { suggestions }))
}

/// `POST /calibration/derive` — LLM-proposed background draft (NOT saved).
///
/// Reads the recorded answers (for the job when `application_id` is given, or
/// all when it is not) plus the current background, and asks the LLM to
/// propose an updated background. Returns `{"draft"}`.
///
/// **The endpoint MUST NOT write `user_background`** — no upsert, INSERT, or
/// UPDATE of that table. The draft is a proposal; the user reviews it and
/// saves explicitly via `PUT /user-background` (the sign-off boundary).
///
/// `model_id` is required — a missing one is a 400 that names `model_id`,
/// checked before any lookup (like `/analyze`).
///
/// **Mock-determinism contract (load-bearing for tests):** a single
/// `[System, User]` call with NO Assistant message → the mock echoes the LAST
/// User message byte-for-byte:
/// ```text
/// reply = "mock llm response for user message: <user content>"
/// ```
/// The System message carries the contract (output ONLY the updated background
/// text); the User message carries the data (recorded answers + current
/// background). `draft` is the reply **verbatim**. Because the User message is
/// always non-empty (an absent section uses a placeholder), the draft is
/// always non-empty with **no fallback**.
pub async fn derive_background(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<DeriveBackgroundRequest>,
) -> AppResult<Json<DeriveBackgroundResponse>> {
    // model_id first (400 naming it), like /analyze — before any lookup.
    let model_id = payload
        .model_id
        .clone()
        .ok_or_else(|| {
            crate::error::AppError::ValidationError(
                "model_id is required for background derivation".to_string(),
            )
        })?;

    // Recorded answers: for the job, or all when no application_id. This is a
    // pure read of calibration_questions filtered by the id — a missing job
    // simply yields no rows (never a 404), mirroring GET /calibration/questions.
    let rows = match &payload.application_id {
        Some(app_id) => {
            sqlx::query_as!(
                CalibrationQuestion,
                r#"SELECT id, application_id, question, answer, created_at
                   FROM calibration_questions
                   WHERE application_id = ?
                   ORDER BY created_at ASC, rowid ASC"#,
                app_id
            )
            .fetch_all(&state.db)
            .await
        }
        None => {
            sqlx::query_as!(
                CalibrationQuestion,
                r#"SELECT id, application_id, question, answer, created_at
                   FROM calibration_questions
                   ORDER BY created_at ASC, rowid ASC"#
            )
            .fetch_all(&state.db)
            .await
        }
    }
    .map_err(crate::error::AppError::DatabaseError)?;

    let answers = if rows.is_empty() {
        "(no recorded answers)".to_string()
    } else {
        rows.iter()
            .map(|r| format!("- Q: {} A: {}", r.question, r.answer))
            .collect::<Vec<_>>()
            .join("\n")
    };

    let user_bg = crate::db::load_user_background(&state).await?;
    let background = if user_bg.is_empty() {
        "(no current background)".to_string()
    } else {
        user_bg
    };

    let system_content = "You are a career coach. Given the user's recorded calibration answers \
and their current background, write an updated user background that incorporates \
the preferences and priorities revealed by the answers. Output only the updated \
background text — no preamble, no labels.";

    let user_content = format!("Recorded answers:\n{answers}\n\nCurrent background:\n{background}");

    let messages = vec![
        Message {
            role: MessageRole::System,
            content: vec![ContentBlock::Text {
                text: system_content.to_string(),
            }],
        },
        Message {
            role: MessageRole::User,
            content: vec![ContentBlock::Text { text: user_content }],
        },
    ];

    let reply = call_llm(
        &state.client,
        state.provider_type,
        &state.api_key,
        &state.api_url,
        &model_id,
        &messages,
        &[], // calibration suggest/derive: no native tools
        true, // calibration has no reasoning toggle: the documented default
    )
    .await?
    .text();

    // The draft is the reply verbatim — no transformation, no fallback.
    Ok(Json(DeriveBackgroundResponse { draft: reply }))
}
