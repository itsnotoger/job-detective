//! Calibration Q&A endpoints (plan 0036) — the learning loop.
//!
//! - `GET /calibration/questions`: the recorded Q&A — the full global
//!   library (de-scoped from jobs by plan 0048 D1).
//! - `POST /calibration/questions`: record one Q&A (the user's own words).
//! - `DELETE /calibration/questions/:id`: delete one row (404 naming the id).
//! - `DELETE /calibration/questions`: delete all rows (returns the count).
//! - `PATCH /calibration/questions/:id`: edit a row's answer ONLY (D12 —
//!   never touches `conversation_messages`).
//! - `POST /calibration/derive`: LLM-**proposed** background draft (NOT saved)
//!   — shown for review; saving is the user's explicit `PUT /user-background`.
//!   A successful derive sets `derived = 1` on ALL existing
//!   `calibration_questions` rows (plan 0116 D2 — the whole-library
//!   flag-set).
//!
//! **Sign-off boundary:** `derive` MUST NOT write `user_background` — no
//! upsert, no INSERT, no UPDATE of that table. The draft is a proposal only;
//! persistence is the user's explicit `PUT /user-background`. The `derived`
//! flag-set on `calibration_questions` (a different table) is the one write a
//! successful derive performs (plan 0116 D2).
//!
//! **D12 (answer edit):** editing a row's answer updates ONLY that row's
//! `answer` column. The `question` is static, and the edit must NEVER touch
//! `conversation_messages` — conversation history is never rewritten
//! (prompt-cache safety).

use axum::{
    extract::{Path, State},
    Json,
};
use std::sync::Arc;

use crate::content::ContentBlock;
use crate::db::AppState;
use crate::error::AppResult;
use crate::llm::{call_llm, LlmCallParams, Message, MessageRole};
use crate::models::{
    CalibrationQuestion, DeriveBackgroundRequest, DeriveBackgroundResponse, RecordCalibrationQuestion,
    UpdateCalibrationAnswer,
};

/// `GET /calibration/questions` — the full recorded Q&A library (global:
/// de-scoped from jobs by plan 0048 D1 — no `?application_id=` filter).
///
/// Deterministic ordering, pinned by an integration test:
/// `ORDER BY created_at ASC, rowid ASC`. `created_at` is second-resolution
/// TEXT (`datetime('now')`), so same-second rows tie on it; `rowid` (implicit
/// on this non-INTEGER-PK table, assigned in insertion order) breaks those
/// ties to a stable insertion order. A plain read — it returns whatever rows
/// exist (possibly none), never a 404.
pub async fn list_calibration_questions(
    State(state): State<Arc<AppState>>,
) -> AppResult<Json<Vec<CalibrationQuestion>>> {
    let rows = sqlx::query_as!(
        CalibrationQuestion,
        r#"SELECT id, question, answer, created_at, derived
           FROM calibration_questions
           ORDER BY created_at ASC, rowid ASC"#
    )
    .fetch_all(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    Ok(Json(rows))
}

/// `POST /calibration/questions` — record one Q&A (the user's own words).
///
/// Returns `{"id"}`. The library is global (plan 0048 D1): there is no
/// `application_id`. No `model_id` is involved: recording is a plain write
/// of the user's words.
pub async fn record_calibration_question(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<RecordCalibrationQuestion>,
) -> AppResult<Json<serde_json::Value>> {
    let id = uuid::Uuid::new_v4().to_string();

    sqlx::query!(
        r#"INSERT INTO calibration_questions (id, question, answer)
           VALUES (?, ?, ?)"#,
        id,
        payload.question,
        payload.answer
    )
    .execute(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    Ok(Json(serde_json::json!({ "id": id })))
}

/// `DELETE /calibration/questions/:id` — delete one Q&A row by id.
///
/// A missing row is a loud 404 that NAMES the id (a silent no-op would hide a
/// client bug). Only the one `calibration_questions` row is removed — this
/// never touches `conversation_messages` (D12: history is never rewritten).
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

/// `DELETE /calibration/questions` — delete ALL Q&A rows; returns the count.
///
/// A plain bulk write: returns `{"deleted": N}` where `N` is the number of
/// rows removed (possibly zero — an empty library is not an error). Only the
/// `calibration_questions` table is touched (D12: never `conversation_messages`).
pub async fn delete_all_calibration_questions(
    State(state): State<Arc<AppState>>,
) -> AppResult<Json<serde_json::Value>> {
    let result = sqlx::query!("DELETE FROM calibration_questions")
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    Ok(Json(serde_json::json!({ "deleted": result.rows_affected() })))
}

/// `PATCH /calibration/questions/:id` — edit a row's answer ONLY (D12).
///
/// Updates ONLY the `answer` column of the named row. The `question` is
/// static (never edited here), and this MUST NOT touch `conversation_messages`
/// — conversation history is never rewritten (prompt-cache safety). A missing
/// row is a loud 404 that NAMES the id.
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

/// `POST /calibration/derive` — LLM-proposed background draft (NOT saved).
///
/// Reads the recorded answers (the full global library — plan 0048 D1) plus
/// the request's `background` — the editor's current text (0109 inc 5 D7:
/// what the user is looking at, NOT the saved row) — and asks the LLM to
/// propose an updated background. Returns `{"draft"}`.
///
/// **The endpoint MUST NOT write `user_background`** — no upsert, INSERT, or
/// UPDATE of that table. The draft is a proposal; the user reviews it and
/// saves explicitly via `PUT /user-background` (the sign-off boundary). The
/// one write it DOES perform is the `derived` flag-set on
/// `calibration_questions` (a different table) after a successful LLM call
/// (plan 0116 D2).
///
/// `model_id` is required — a missing one is a 400 that names `model_id`,
/// checked before any lookup (like `/analyze`). `background` is required too
/// — a missing one is a 400 that names `background`, checked right after
/// `model_id`, also before any lookup. An empty `background` string is
/// legitimate (the editor is empty) and becomes the placeholder below.
///
/// **Mock-determinism contract (load-bearing for tests):** a single
/// `[System, User]` call with NO Assistant message → the mock echoes the LAST
/// User message byte-for-byte:
/// ```text
/// reply = "mock llm response for user message: <user content>"
/// ```
/// The System message carries the contract (output ONLY the updated background
/// text); the User message carries the data (recorded answers + the request's
/// `background` text). `draft` is the reply **verbatim**. Because the User
/// message is always non-empty (an absent section uses a placeholder), the
/// draft is always non-empty with **no fallback**.
pub async fn derive_background(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<DeriveBackgroundRequest>,
) -> AppResult<Json<DeriveBackgroundResponse>> {
    // model_id first (400 naming it), like /analyze — before any lookup.
    let model_id = payload.model_id.clone().ok_or_else(|| {
        crate::error::AppError::ValidationError("model_id is required for background derivation".to_string())
    })?;

    // background second (400 naming it) — checked before any lookup. The
    // request carries the editor's current text (0109 inc 5 D7); there is NO
    // fallback to the saved DB row. An empty string is legitimate (the editor
    // is empty) and becomes the placeholder below.
    let background = payload.background.clone().ok_or_else(|| {
        crate::error::AppError::ValidationError("background is required for background derivation".to_string())
    })?;

    // Recorded answers: the full global library (plan 0048 D1). This is a
    // pure read of calibration_questions — a plain read that returns
    // whatever rows exist (possibly none), mirroring GET /calibration/questions.
    let rows = sqlx::query_as!(
        CalibrationQuestion,
        r#"SELECT id, question, answer, created_at, derived
           FROM calibration_questions
           ORDER BY created_at ASC, rowid ASC"#
    )
    .fetch_all(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let answers = if rows.is_empty() {
        "(no recorded answers)".to_string()
    } else {
        rows.iter().map(|r| format!("- Q: {} A: {}", r.question, r.answer)).collect::<Vec<_>>().join("\n")
    };

    let background = if background.is_empty() { "(no current background)".to_string() } else { background };

    // The derive System prompt (plan 0109 Inc 4) — loaded at startup from
    // backend/.config/derive-prompt.txt into AppState (the same config-file
    // pattern as the main system prompt; file bytes ARE the prompt).
    let system_content = state.derive_prompt.clone();

    let user_content = format!("Recorded answers:\n{answers}\n\nCurrent background:\n{background}");

    let messages = vec![
        Message { role: MessageRole::System, content: vec![ContentBlock::Text { text: system_content.to_string() }] },
        Message { role: MessageRole::User, content: vec![ContentBlock::Text { text: user_content }] },
    ];

    let reply = call_llm(
        &state.client,
        LlmCallParams {
            provider_type: state.provider_type,
            api_key: &state.api_key,
            base_url: &state.api_url,
            model: &model_id,
            messages: &messages,
            tools: &[],               // calibration derive: no native tools
            generate_reasoning: true, // calibration has no reasoning toggle: the documented default
            started_relay: None,      // calibration derive has no in-flight generation
        },
    )
    .await?
    .text();

    // Derive-success hook (plan 0116 D2): a successful derive is a
    // whole-library event — the LLM read every recorded answer, so mark ALL
    // existing rows `derived = 1`. Idempotent on re-derive (questions
    // recorded after this derive start at 0 via the column default). This is
    // the endpoint's only write — it never touches `user_background`. A
    // `call_llm` error propagates via `?` above and aborts before this line,
    // so a failed derive never sets the flag.
    sqlx::query!("UPDATE calibration_questions SET derived = 1")
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    // The draft is the reply verbatim — no transformation, no fallback.
    Ok(Json(DeriveBackgroundResponse { draft: reply }))
}
