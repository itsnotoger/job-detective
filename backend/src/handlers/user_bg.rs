use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use std::sync::Arc;
use tracing::info;

use crate::content::ContentBlock;
use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::llm::{call_llm, LlmCallParams, Message, MessageRole};
use crate::models::CalibrationQuestion;

#[derive(Deserialize)]
pub struct UpdateRequest {
    pub content: String,
    // The three save-state inputs (plan 0128 D6/D8), all `Option` so existing
    // callers keep deserializing unchanged:
    //   applied_model — the model that produced the draft this content started
    //     from; present → a derived save (provenance = this model), absent →
    //     hand-written (provenance NULL). It survives the user's subsequent
    //     edits and dies with the frontend flag on reload (D5/D6).
    //   model_id      — the judging model for the inclusion pass (the
    //     UI-configured model, Q2). NOT recorded as provenance.
    //   validate      — run the inclusion pass (D1) when true; absent = true.
    //     When false → skip the pass and mark every question included (D8).
    pub applied_model: Option<String>,
    pub model_id: Option<String>,
    pub validate: Option<bool>,
}

/// The pending derived draft as surfaced by `GET /user-background`
/// (plan 0128 Inc 3): the draft text plus the model that produced it
/// (`model` NULL → null — the raw DB state is surfaced, no fallback).
#[derive(serde::Serialize)]
pub struct Draft {
    pub text: String,
    pub model: Option<String>,
}

#[derive(serde::Serialize)]
pub struct UpdateResponse {
    pub content: String,
    /// The model that wrote the current SAVED content (NULL = hand-written;
    /// D6). Inc 3 surfaces it read-only; the PUT handler sets it in Inc 4.
    pub derived_from_model: Option<String>,
    /// When the current saved content was derived (Inc 3 read-only, Inc 4).
    pub derived_at: Option<String>,
    /// The pending derived draft (the D4/D5 lifecycle), or null.
    pub draft: Option<Draft>,
}

/// The keyed user-background table has one row per `key`. The production
/// frontend sends no `?key=` param and always addresses the real background
/// stored under `key = 'default'`; tests send `key=test…` so they can
/// structurally never clobber the real row.
#[derive(Deserialize)]
pub struct KeyQuery {
    pub key: Option<String>,
}

/// The effective key for a request: the explicit `?key=` param, or `'default'`
/// when the caller sends none (the production/frontend path).
pub fn effective_key(q: &KeyQuery) -> String {
    q.key.clone().unwrap_or_else(|| "default".to_string())
}

/// The stored row for one key — the five columns the endpoints surface
/// (`content` + the four plan 0128 provenance columns; `draft_model` is
/// nested into `draft.model` in the response).
#[derive(sqlx::FromRow)]
struct BackgroundRow {
    content: String,
    derived_from_model: Option<String>,
    derived_at: Option<String>,
    draft: Option<String>,
    draft_model: Option<String>,
}

/// Map a stored row (or its absence) to the response shape: a missing row is
/// empty content with no provenance and no draft (the pre-keyed "no row →
/// empty" contract, preserved).
fn row_to_response(row: Option<BackgroundRow>) -> UpdateResponse {
    match row {
        Some(r) => UpdateResponse {
            content: r.content,
            derived_from_model: r.derived_from_model,
            derived_at: r.derived_at,
            draft: r.draft.map(|text| Draft { text, model: r.draft_model }),
        },
        None => UpdateResponse { content: String::new(), derived_from_model: None, derived_at: None, draft: None },
    }
}

/// GET /user-background — return the stored user background for the keyed row
/// (`?key=`, defaulting to `'default'`) plus its provenance and pending draft
/// (plan 0128 Inc 3). A missing row returns empty content, preserving the
/// pre-keyed "no row → empty" contract.
pub async fn get_user_background(
    State(state): State<Arc<AppState>>,
    Query(q): Query<KeyQuery>,
) -> AppResult<Json<UpdateResponse>> {
    let key = effective_key(&q);
    let row = sqlx::query_as!(
        BackgroundRow,
        r#"SELECT content, derived_from_model, derived_at, draft, draft_model
           FROM user_background WHERE key = ?"#,
        key
    )
    .fetch_optional(&state.db)
    .await?;

    let has_draft = row.as_ref().is_some_and(|r| r.draft.is_some());
    info!(
        "GET /user-background key={} length={} draft={}",
        key,
        row.as_ref().map(|r| r.content.len()).unwrap_or(0),
        has_draft
    );
    Ok(Json(row_to_response(row)))
}

/// PUT /user-background — the save-state machine (plan 0128 D6/D7/D8/D1).
///
/// The request takes `{content, applied_model?, model_id?, validate?}`. The
/// save is sync and evaluates first, then writes (D7): only on a successful
/// inclusion pass (D1) — or the assume-all update (D8) — does it write
/// `{content, provenance, flags}` in ONE transaction; a failed/stopped pass
/// writes nothing and surfaces the raw error (never obfuscated). The response
/// is the stored row's full state re-read after the write — EXCEPT the no-op
/// save (D6: no applied_model + content unchanged), which writes nothing and
/// returns 204 No Content with no body.
pub async fn put_user_background(
    State(state): State<Arc<AppState>>,
    Query(q): Query<KeyQuery>,
    Json(req): Json<UpdateRequest>,
) -> AppResult<Response> {
    let key = effective_key(&q);

    // Read the stored row: (a) gate on a pending draft (D6 must-choose) and
    // (b) detect the no-op case (incoming content == stored content).
    let existing = read_row(&state.db, &key).await?;

    // D6 must-choose: a pending draft blocks the save — the user must resolve
    // it (apply/discard) first. 409 whenever a draft is pending, even if
    // `applied_model` is sent: a draft is DB state that must be cleared before
    // any save is attributed (a "the latest draft was used" assumption would
    // mis-attribute a genuine hand-write made while a draft is pending).
    if existing.as_ref().is_some_and(|r| r.draft.is_some()) {
        return Err(AppError::Conflict(
            "a derived draft is pending — resolve it before saving (plan 0128 D6)".to_string(),
        ));
    }

    // D6 no-op: no model (applied_model absent) + content unchanged → nothing
    // is written (provenance + flags untouched). A missing stored row counts
    // as "content changed" (the stored content is effectively empty).
    let content_unchanged = req.content == existing.as_ref().map(|r| r.content.clone()).unwrap_or_default();
    if req.applied_model.is_none() && content_unchanged {
        info!("PUT /user-background key={} no-op (content unchanged, no model)", key);
        // 204 No Content, no body: nothing was written (provenance + flags
        // untouched), and the DB already holds exactly the incoming content.
        return Ok(StatusCode::NO_CONTENT.into_response());
    }

    // D7 evaluate-first-then-write: compute the flag rewrite BEFORE writing
    // anything. `validate` (absent = true) on → run the inclusion pass (D1)
    // over every calibration_questions row (a per-row verdict, index-aligned);
    // off → assume-all (D8, every row included). A pass error propagates via
    // `?` and writes nothing. A validating save needs a judging model
    // (`model_id`) — a raw 400 naming it.
    let (rows, verdicts) = if req.validate.unwrap_or(true) {
        let model_id = req.model_id.clone().ok_or_else(|| {
            AppError::ValidationError(
                "model_id is required for a validating save (the judging model for the inclusion pass)".to_string(),
            )
        })?;
        let rows = read_all_questions(&state.db).await?;
        let verdicts = run_inclusion_pass(&state, &model_id, &req.content, &rows).await?;
        (rows, Some(verdicts))
    } else {
        (Vec::new(), None)
    };

    // D7: the single write transaction — {content, provenance, flags}. A
    // derived save (applied_model present) records `derived_from_model` +
    // `derived_at = now`; a hand-written save sets both NULL. The flags are
    // rewritten wholesale: per-row verdicts (validate on) or all-included
    // (validate off). The 409 gate above guarantees no draft is pending here.
    let mut txn = state.db.begin().await?;
    if let Some(model) = &req.applied_model {
        sqlx::query!(
            r#"INSERT INTO user_background(key, content, derived_from_model, derived_at)
               VALUES(?, ?, ?, datetime('now'))
               ON CONFLICT(key) DO UPDATE SET
                 content = excluded.content,
                 derived_from_model = excluded.derived_from_model,
                 derived_at = datetime('now'),
                 updated_at = datetime('now')"#,
            key,
            req.content,
            model
        )
        .execute(&mut *txn)
        .await?;
    } else {
        sqlx::query!(
            r#"INSERT INTO user_background(key, content)
               VALUES(?, ?)
               ON CONFLICT(key) DO UPDATE SET
                 content = excluded.content,
                 derived_from_model = NULL,
                 derived_at = NULL,
                 updated_at = datetime('now')"#,
            key,
            req.content
        )
        .execute(&mut *txn)
        .await?;
    }
    match &verdicts {
        Some(v) => {
            for (row, included) in rows.iter().zip(v.iter()) {
                sqlx::query!(
                    "UPDATE calibration_questions SET background_included = ? WHERE id = ?",
                    *included as i32,
                    row.id
                )
                .execute(&mut *txn)
                .await?;
            }
        }
        None => {
            // D8 assume-all: every question treated as included.
            sqlx::query!("UPDATE calibration_questions SET background_included = 1").execute(&mut *txn).await?;
        }
    }
    txn.commit().await?;

    info!(
        "PUT /user-background key={} length={} derived={} validate={}",
        key,
        req.content.len(),
        req.applied_model.is_some(),
        req.validate.unwrap_or(true)
    );

    // Re-read the stored row: the response is the row's full state, not an
    // echo of the request.
    let row = read_row(&state.db, &key).await?;
    Ok(Json(row_to_response(row)).into_response())
}

/// Read the stored row for a key (or its absence) — the five columns the
/// endpoints surface.
async fn read_row(db: &sqlx::sqlite::SqlitePool, key: &str) -> AppResult<Option<BackgroundRow>> {
    Ok(sqlx::query_as!(
        BackgroundRow,
        r#"SELECT content, derived_from_model, derived_at, draft, draft_model
               FROM user_background WHERE key = ?"#,
        key
    )
    .fetch_optional(db)
    .await?)
}

/// Read every `calibration_questions` row in the deterministic order the
/// inclusion pass numbers them (`created_at ASC, rowid ASC`).
async fn read_all_questions(db: &sqlx::sqlite::SqlitePool) -> AppResult<Vec<CalibrationQuestion>> {
    Ok(sqlx::query_as!(
        CalibrationQuestion,
        r#"SELECT id, question, answer, created_at, background_included, created_by
               FROM calibration_questions
               ORDER BY created_at ASC, rowid ASC"#
    )
    .fetch_all(db)
    .await?)
}

/// The D1 save-time inclusion pass: build the System message from the
/// inclusion prompt template (the save's content + every question, numbered),
/// call the judging model, and strict-parse the per-question verdicts. The
/// model is the request's `model_id` (the UI-configured judging model) — it is
/// NOT recorded as provenance (provenance is who *wrote* the background). A
/// malformed reply is a raw error carrying the raw model output (never a
/// guess, never a partial write).
async fn run_inclusion_pass(
    state: &Arc<AppState>,
    model_id: &str,
    content: &str,
    rows: &[CalibrationQuestion],
) -> AppResult<Vec<bool>> {
    // {{questions}} (D1): every recorded answer, numbered to match the strict
    // verdict format; empty string when there are none.
    let questions = rows
        .iter()
        .enumerate()
        .map(|(i, r)| format!("{}. Q: {} A: {}", i + 1, r.question, r.answer))
        .collect::<Vec<_>>()
        .join("\n");
    let values = std::collections::HashMap::from([
        ("questions".to_string(), questions),
        ("user_background".to_string(), content.to_string()),
    ]);
    // The inclusion System message (D11): the resolved inclusion prompt. A
    // placeholder present in the file but not resolved here is a raw error
    // (fail loud, the D11 assembly-time rule — never a silent pass-through).
    let system_content = crate::llm::template::resolve(&state.inclusion_prompt, &values)
        .map_err(|e| AppError::InternalError(anyhow::anyhow!("inclusion-prompt.txt: {e}")))?;

    let messages = vec![
        Message { role: MessageRole::System, content: vec![ContentBlock::Text { text: system_content }] },
        Message {
            role: MessageRole::User,
            content: vec![ContentBlock::Text {
                text: "Judge which recorded answers are included in the saved background.".to_string(),
            }],
        },
    ];

    let reply = call_llm(
        &state.client,
        LlmCallParams {
            provider_type: state.provider_type,
            api_key: &state.api_key,
            base_url: &state.api_url,
            model: model_id,
            messages: &messages,
            tools: &[],               // inclusion pass: no native tools
            generate_reasoning: true, // the documented default
            started_relay: None,      // the pass has no in-flight generation
        },
    )
    .await?
    .text();

    parse_inclusion_verdicts(&reply, rows.len())
}

/// Strict-parse the inclusion pass's reply into one verdict per question
/// (index-aligned to `rows`). The model must emit exactly `expected` lines of
/// the form `<index>: true` / `<index>: false` (1-indexed, matching the
/// `{{questions}}` numbering). Any deviation — wrong count, missing index,
/// non-numeric index, out-of-range index, duplicate index, or a non-boolean
/// value — is a raw `ValidationError` carrying the raw model output (never a
/// guess, never a partial write).
fn parse_inclusion_verdicts(reply: &str, expected: usize) -> AppResult<Vec<bool>> {
    let mut verdicts: Vec<Option<bool>> = vec![None; expected];
    for (line_idx, raw_line) in reply.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() {
            // Blank lines are formatting, not data; a genuinely missing
            // verdict is still caught by the completeness check below.
            continue;
        }
        let Some((idx_str, val_str)) = line.split_once(':') else {
            return Err(AppError::ValidationError(format!(
                "inclusion pass: line {} is not '<index>: <true|false>': {line:?} (raw model output: {reply:?})",
                line_idx + 1
            )));
        };
        let idx: usize = idx_str.trim().parse().map_err(|_| {
            AppError::ValidationError(format!(
                "inclusion pass: line {} has a non-numeric index {idx_str:?} (raw model output: {reply:?})",
                line_idx + 1
            ))
        })?;
        if idx < 1 || idx > expected {
            return Err(AppError::ValidationError(format!(
                "inclusion pass: index {idx} is out of range 1..={expected} (raw model output: {reply:?})",
            )));
        }
        let val = match val_str.trim() {
            "true" => true,
            "false" => false,
            other => {
                return Err(AppError::ValidationError(format!(
                    "inclusion pass: line {} value {other:?} is not 'true'/'false' (raw model output: {reply:?})",
                    line_idx + 1
                )))
            }
        };
        if verdicts[idx - 1].is_some() {
            return Err(AppError::ValidationError(format!(
                "inclusion pass: duplicate verdict for index {idx} (raw model output: {reply:?})",
            )));
        }
        verdicts[idx - 1] = Some(val);
    }
    // Completeness: every question has a verdict (no partial write).
    let mut out = Vec::with_capacity(expected);
    for (i, v) in verdicts.iter().enumerate() {
        out.push(v.ok_or_else(|| {
            AppError::ValidationError(format!(
                "inclusion pass: no verdict for question index {} (expected {expected} verdicts) (raw model output: {reply:?})",
                i + 1
            ))
        })?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Assert the reply failed with a strict-parse `ValidationError` — the
    /// "never guess, never default" contract (a different variant would mean
    /// the parse swallowed or misclassified a malformed reply).
    fn assert_validation_error(err: AppError) {
        match err {
            AppError::ValidationError(_) => {}
            other => panic!("expected a ValidationError, got: {other:?}"),
        }
    }

    // --- Happy paths -------------------------------------------------------

    #[test]
    fn parses_an_exact_count_of_mixed_verdicts() {
        let out = parse_inclusion_verdicts("1: true\n2: false", 2).unwrap();
        assert_eq!(out, vec![true, false]);
    }

    #[test]
    fn parses_verdicts_in_any_index_order() {
        // Order-insensitive: lines may arrive in any index order; the result
        // is still index-aligned to the question rows.
        let out = parse_inclusion_verdicts("3: false\n1: true\n2: false", 3).unwrap();
        assert_eq!(out, vec![true, false, false]);
    }

    #[test]
    fn tolerates_blank_lines() {
        let out = parse_inclusion_verdicts("\n1: true\n\n2: false\n\n", 2).unwrap();
        assert_eq!(out, vec![true, false]);
    }

    // --- Malformed replies: each must error, never guess/default -----------

    #[test]
    fn missing_verdict_errors() {
        // Count short: one of two questions has no verdict.
        assert_validation_error(parse_inclusion_verdicts("1: true", 2).unwrap_err());
    }

    #[test]
    fn extra_verdict_errors() {
        // Count over: an index above the question count is out of range.
        assert_validation_error(parse_inclusion_verdicts("1: true\n2: false\n3: true", 2).unwrap_err());
    }

    #[test]
    fn non_numeric_index_errors() {
        assert_validation_error(parse_inclusion_verdicts("x: true", 1).unwrap_err());
    }

    #[test]
    fn index_below_one_errors() {
        // 1-indexed: index 0 is out of range.
        assert_validation_error(parse_inclusion_verdicts("0: true", 1).unwrap_err());
    }

    #[test]
    fn duplicate_index_errors() {
        assert_validation_error(parse_inclusion_verdicts("1: true\n1: false", 1).unwrap_err());
    }

    #[test]
    fn non_boolean_value_errors() {
        assert_validation_error(parse_inclusion_verdicts("1: maybe", 1).unwrap_err());
    }

    #[test]
    fn empty_reply_errors() {
        assert_validation_error(parse_inclusion_verdicts("", 1).unwrap_err());
    }
}
