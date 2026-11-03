//! Calibration Q&A endpoints (plan 0036) — the learning loop.
//!
//! - `GET /calibration/questions`: the recorded Q&A — the full global
//!   library (de-scoped from jobs by plan 0048 D1). Each row carries
//!   `created_by` (provenance, plan 0122 Inc 1) in the response.
//! - `POST /calibration/questions`: record one Q&A (the user's own words).
//!   The body's optional `created_by` stamps the row's provenance (absent →
//!   NULL — there is NO default; the frontend explicitly sends `'user'` for
//!   the manual path, plan 0122 Inc 1).
//! - `DELETE /calibration/questions/:id`: delete one row (404 naming the id).
//! - `DELETE /calibration/questions`: delete all rows (returns the count);
//!   with the optional `?created_by=` param, delete ONLY that creator's rows
//!   (plan 0122 Inc 1 — absent param = today's delete-all behavior).
//! - `PATCH /calibration/questions/:id`: edit a row's answer ONLY (D12 —
//!   never touches `conversation_messages`).
//! - `POST /calibration/derive?key=`: LLM-**proposed** background draft for
//!   the keyed background row (`?key=`, defaulting to `'default'`) — the
//!   pending draft, NOT the saved content. At derive start it CLEARS the
//!   keyed row's pending draft (`draft` + `draft_model` → NULL); on success
//!   it WRITES the new draft + `draft_model` (the response is
//!   `{draft, model_id}`); a failed/stopped derive writes nothing after the
//!   clear (plan 0128 Inc 3, D4). A successful derive also sets
//!   `background_included = 1` on ALL existing `calibration_questions` rows
//!   (plan 0116 D2 — the whole-library flag-set); with the body's optional
//!   `created_by`, it reads AND flips ONLY that creator's rows (plan 0122
//!   Inc 1 — absent = today's whole-library behavior, unchanged).
//! - `POST /calibration/derive/resolve?key=`: clears the keyed row's pending
//!   draft (`draft` + `draft_model` → NULL) — the one endpoint both the apply
//!   (save) and the discard paths go through (plan 0128 Inc 3, D5). The apply
//!   path's save itself is `PUT /user-background` (Inc 4).
//!
//! **The `user_background` write boundary (plan 0128 Inc 3, D4/D5):** derive
//! writes ONLY the pending-draft columns (`draft`, `draft_model`) of the
//! keyed row — never `content`, never the saved provenance
//! (`derived_from_model`, `derived_at` — the save's job, Inc 4). Saving the
//! draft as the background is the user's explicit `PUT /user-background`.
//! The other write a successful derive performs is the `background_included`
//! flag-set on `calibration_questions` (a different table) (plan 0116 D2).
//!
//! **D12 (answer edit):** editing a row's answer updates ONLY that row's
//! `answer` column. The `question` is static, and the edit must NEVER touch
//! `conversation_messages` — conversation history is never rewritten
//! (prompt-cache safety).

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
use crate::llm::{call_llm, LlmCallParams, Message, MessageRole};
use crate::models::{
    CalibrationQuestion, DeriveBackgroundRequest, DeriveBackgroundResponse, RecordCalibrationQuestion,
    ResolveBackgroundDraftRequest, ResolveBackgroundDraftResponse, UpdateCalibrationAnswer,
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
        r#"SELECT id, question, answer, created_at, background_included, created_by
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
/// of the user's words. The optional `created_by` (plan 0122 Inc 1) stamps
/// the row's provenance: absent → NULL (unknown) — there is NO default and
/// no code path fills `'user'` by accident; the frontend explicitly sends
/// `'user'` for the manual path, and the ask_calibration tool path (the
/// other INSERT) stamps the run's model id server-side.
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
///
/// Optional `?created_by=` (plan 0122 Inc 1): present = delete ONLY that
/// creator's rows (the scoped delete); absent = delete ALL (today's
/// behavior, unchanged). The param is a plain provenance filter — NULL
/// rows are unreachable by a scoped delete (`WHERE created_by = ?` never
/// matches NULL).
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

/// `POST /calibration/derive?key=` — LLM-proposed background draft for the
/// keyed background row (`?key=`, defaulting to `'default'`).
///
/// Reads the recorded answers (the full global library — plan 0048 D1) plus
/// the request's `background` — the editor's current text (0109 inc 5 D7:
/// what the user is looking at, NOT the saved row) — and asks the LLM to
/// propose an updated background. Returns `{"draft", "model_id"}`. The
/// optional `created_by` (plan 0122 Inc 1) scopes the derive to one creator:
/// absent = read ALL rows and flip ALL rows (today's behavior, unchanged);
/// present = read AND flip ONLY that creator's rows (a scoped derive must not
/// pull other creators' rows into the prompt, nor flip them).
///
/// **The `user_background` write boundary (plan 0128 Inc 3, D4):** the
/// endpoint writes ONLY the pending-draft columns (`draft`, `draft_model`) of
/// the keyed row — never `content`, never the saved provenance
/// (`derived_from_model`, `derived_at` — the save's job, Inc 4). At derive
/// start it clears the keyed row's pending draft (txn 1); on success it
/// writes the new draft + `draft_model` (txn 2); a failed or stopped derive
/// writes nothing after the clear (a `call_llm` error propagates via `?` and
/// aborts before txn 2). The draft is still a proposal: saving it as the
/// background is the user's explicit `PUT /user-background` (D5/D6). The
/// other write a successful derive performs is the `background_included`
/// flag-set on `calibration_questions` (a different table) (plan 0116 D2).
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
/// The System message carries the data (the resolved derive-prompt.txt:
/// {{questions}} + {{user_background}} — D11, plan 0128); the User message is
/// the short fixed trigger. So `draft` is the reply **verbatim** = the fixed
/// trigger echo (constant across requests). The data's presence in the System
/// message is NOT end-to-end observable under the mock (it is unit-covered by
/// the template mechanism). No fallback: the trigger is always non-empty, so
/// the draft is always non-empty.
pub async fn derive_background(
    State(state): State<Arc<AppState>>,
    Query(q): Query<KeyQuery>,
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

    // Reasoning toggle (the UI's `#reasoning-toggle` state, plan 0128 follow-up):
    // absent = true (the documented default). The chat/branch/continue handlers
    // thread the same field this way.
    let generate_reasoning = payload.generate_reasoning.unwrap_or(true);

    // The keyed background row (plan 0128 Inc 3, D4): the derive's pending
    // draft is stored on the row the request addresses (`?key=`, defaulting
    // to `'default'`, the production path).
    let key = effective_key(&q);

    // D4 — txn 1: at derive start, clear any existing pending draft for the
    // keyed row — the new draft (or nothing, if the derive fails) is the only
    // pending draft. Runs after the 400s (a malformed request is not a derive
    // attempt). A missing row clears nothing (0 rows affected) — fine: the
    // txn-2 upsert creates the row on success.
    sqlx::query!("UPDATE user_background SET draft = NULL, draft_model = NULL WHERE key = ?", key)
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    // Recorded answers: the full global library (plan 0048 D1) — or, with
    // the optional `created_by` scope (plan 0122 Inc 1), ONLY that creator's
    // rows: a scoped derive must not pull other creators' rows into the
    // prompt (nor flip them below). Two static statements for the fixed
    // 2-shape (scoped / unscoped) — the tools.rs precedent; NULL rows are
    // unreachable by the scoped shape (`WHERE created_by = ?` never matches
    // NULL).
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

    // {{questions}} (D11, plan 0128): the recorded answers as `- Q: ... A: ...`
    // lines; empty string when there are none. An empty value substitutes
    // empty in the template (the user owns the layout, D11 accepted) — the old
    // "(no recorded answers)" placeholder is gone with the code-omitted-section
    // behavior.
    let questions = rows.iter().map(|r| format!("- Q: {} A: {}", r.question, r.answer)).collect::<Vec<_>>().join("\n");

    // {{user_background}} (D11): the request's `background` field — the
    // editor's current text (0109 inc 5 D7), NOT the saved DB row. An empty
    // string is legitimate (the editor is empty) and substitutes empty.
    let values = std::collections::HashMap::from([
        ("questions".to_string(), questions),
        ("user_background".to_string(), background),
    ]);

    // The derive System prompt (D11, plan 0128) — loaded at startup from
    // backend/.config/derive-prompt.txt into AppState (the same config-file
    // pattern as the main system prompt; file bytes ARE the prompt), resolved
    // with {{questions}} + {{user_background}}. The resolved template IS the
    // System message (same file-as-system convention). A placeholder present in
    // the file but not resolved here is a raw error (fail loud, the D11
    // assembly-time rule — never a silent pass-through).
    let system_content = crate::llm::template::resolve(&state.derive_prompt, &values)
        .map_err(|e| crate::error::AppError::InternalError(anyhow::anyhow!("derive-prompt.txt: {e}")))?;

    // The short fixed user trigger — the data now lives in the System message
    // (the resolved template), so the User message is just the ask.
    let user_content = "Write the updated user background.".to_string();

    let messages = vec![
        Message { role: MessageRole::System, content: vec![ContentBlock::Text { text: system_content }] },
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
            tools: &[],          // calibration derive: no native tools
            generate_reasoning,  // the UI's reasoning toggle (absent = true)
            started_relay: None, // calibration derive has no in-flight generation
        },
    )
    .await?
    .text();

    // D4 — txn 2: on success, write the new pending draft + the model that
    // produced it for the keyed row. An upsert: a derive can run before the
    // user has ever saved a background; `content` and `updated_at` take the
    // column defaults (a draft write is NOT a content update — `updated_at`
    // must not move). A `call_llm` error propagated via `?` above and
    // aborted before this line, so a failed derive never reaches it.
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

    // Derive-success hook (plan 0116 D2): a successful derive is a
    // whole-library event — the LLM read every recorded answer, so mark ALL
    // existing rows `background_included = 1`; with the `created_by` scope (plan 0122
    // Inc 1), mark ONLY that creator's rows — exactly the rows the LLM just
    // read. Idempotent on re-derive (questions recorded after this derive
    // start at 0 via the column default). The other write a successful derive
    // performs (the `user_background` draft writes are txn 1/txn 2 above).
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

    // The draft is the reply verbatim — no transformation, no fallback.
    // `model_id` is echoed: the model that produced the draft (stored as
    // `draft_model` by txn 2).
    Ok(Json(DeriveBackgroundResponse { draft: reply, model_id }))
}

/// `POST /calibration/derive/resolve?key=` — clear the keyed row's pending
/// draft (plan 0128 Inc 3, D5): `draft` + `draft_model` → NULL.
///
/// The one endpoint both paths of the draft lifecycle go through: the
/// DISCARD path is this call alone; the APPLY path is this call + the save
/// (`PUT /user-background` — Inc 4 writes the draft as `content` and sets the
/// saved provenance, D6). Idempotent: a missing row, or a row with no pending
/// draft, is a 200 no-op (clearing what is not there changes nothing). The
/// body is empty (`{}`); the key comes from `?key=` (defaulting to
/// `'default'`, the production path).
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
