use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde::de::Error as _; // for `A::Error::custom(...)` on the visitor's associated error type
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
    // The save-state inputs (plan 0128 D6/D8), all `Option` so existing
    // callers keep deserializing unchanged:
    //   applied_model — the model that produced the draft this content started
    //     from; present → a derived save (provenance = this model), absent →
    //     hand-written (provenance NULL). It survives the user's subsequent
    //     edits and dies with the frontend flag on reload (D5/D6).
    //   model_id      — the judging model for the inclusion pass (the
    //     UI-configured model, Q2). NOT recorded as provenance.
    //   validate      — run the inclusion pass (D1) when true; absent = true.
    //     When false → skip the pass and mark the in-scope questions included
    //     (D8).
    //   generate_reasoning — the UI's reasoning toggle state for the pass's
    //     call; absent = true (the documented default — behavior-preserving
    //     for callers that don't send it, plan 0128 follow-up).
    //   created_by    — the provenance-scoping param (plan 0122 pattern, 0128
    //     follow-up D): present → this save's question-flag writes reach ONLY
    //     that creator's rows (and the validate-on read is scoped too, so
    //     other creators' rows never enter the inclusion prompt); absent →
    //     every row (the production behavior, unchanged). NULL-stamped rows
    //     are unreachable under any scope (`WHERE created_by = ?` never
    //     matches NULL).
    pub applied_model: Option<String>,
    pub model_id: Option<String>,
    pub validate: Option<bool>,
    pub generate_reasoning: Option<bool>,
    pub created_by: Option<String>,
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

/// The PUT /user-background 200 response (0128 follow-up): the stored row's
/// full state — the same four fields as `UpdateResponse` — PLUS the
/// inclusion-pass outcome counts: `included_questions` = the in-scope
/// questions the pass marked included, `total_questions` = the in-scope
/// questions judged. Validate-on, the counts ARE the model's verdicts (the
/// D1 design: they were just written wholesale row-for-row); validate-off,
/// the pass was skipped (assume-all is an assumption, not a finding), so no
/// claim is made (both null). GET keeps `UpdateResponse` (unchanged wire
/// shape).
#[derive(serde::Serialize)]
pub struct SaveResponse {
    pub content: String,
    /// The model that wrote the current SAVED content (NULL = hand-written;
    /// D6).
    pub derived_from_model: Option<String>,
    /// When the current saved content was derived.
    pub derived_at: Option<String>,
    /// The pending derived draft (the D4/D5 lifecycle), or null.
    pub draft: Option<Draft>,
    /// The inclusion-pass included count; null when the pass was skipped
    /// (validate off — no claim is made).
    pub included_questions: Option<u32>,
    /// The inclusion-pass total judged count; null when the pass was skipped
    /// (validate off — no claim is made).
    pub total_questions: Option<u32>,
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
/// The request takes `{content, applied_model?, model_id?, validate?,
/// created_by?}`. The save is sync and evaluates first, then writes (D7):
/// only on a successful inclusion pass (D1) — or the assume-all update (D8) —
/// does it write `{content, provenance, flags}` in ONE transaction; a
/// failed/stopped pass writes nothing and surfaces the raw error (never
/// obfuscated). The 200 response is a `SaveResponse`: the stored row's full
/// state re-read after the write PLUS the inclusion-pass outcome counts
/// (`included_questions` / `total_questions` — the model's verdicts when the
/// pass ran, null when it was skipped: assume-all is an assumption, not a
/// finding, so no claim is made) — EXCEPT the no-op save (D6: no
/// applied_model + content unchanged), which writes nothing and returns 204
/// No Content with no body.
///
/// `created_by` scopes the question-flag writes (plan 0122 pattern, 0128
/// follow-up D): present → only that creator's rows are read for the
/// inclusion pass and only their flags are rewritten; absent → every row
/// (the production behavior, unchanged).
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
    // over the calibration_questions rows in scope (a per-row verdict,
    // index-aligned); off → assume-all (D8, the in-scope rows included).
    // `created_by` (absent = every row, the production behavior) scopes both
    // shapes: a present scope keeps other creators' rows out of the inclusion
    // prompt AND out of the flag writes (plan 0122 pattern, 0128 follow-up D).
    // A pass error propagates via `?` and writes nothing. A validating save
    // needs a judging model (`model_id`) — a raw 400 naming it.
    // The UI's reasoning toggle for the pass's call (plan 0128 follow-up):
    // absent = true (the documented default). Resolved once here and threaded
    // into `run_inclusion_pass` (only the validating path makes the call).
    let generate_reasoning = req.generate_reasoning.unwrap_or(true);

    let (rows, verdicts) = if req.validate.unwrap_or(true) {
        let model_id = req.model_id.clone().ok_or_else(|| {
            AppError::ValidationError(
                "model_id is required for a validating save (the judging model for the inclusion pass)".to_string(),
            )
        })?;
        let rows = read_questions(&state.db, req.created_by.as_deref()).await?;
        let verdicts = run_inclusion_pass(&state, &model_id, &req.content, &rows, generate_reasoning).await?;
        (rows, Some(verdicts))
    } else {
        (Vec::new(), None)
    };

    // D7: the single write transaction — {content, provenance, flags}. A
    // derived save (applied_model present) records `derived_from_model` +
    // `derived_at = now`; a hand-written save sets both NULL. The flags are
    // rewritten wholesale within scope: per-row verdicts for the in-scope rows
    // (validate on) or in-scope all-included (validate off). The 409 gate
    // above guarantees no draft is pending here.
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
            // D8 assume-all: the in-scope questions are treated as included —
            // the scoped creator's rows when `created_by` is present, every
            // row when it is absent (the production behavior; plan 0122
            // pattern, 0128 follow-up D). Two static statements for the fixed
            // 2-shape; NULL rows are unreachable by the scoped shape
            // (`WHERE created_by = ?` never matches NULL).
            if let Some(creator) = req.created_by.as_deref() {
                sqlx::query!("UPDATE calibration_questions SET background_included = 1 WHERE created_by = ?", creator)
                    .execute(&mut *txn)
                    .await?;
            } else {
                sqlx::query!("UPDATE calibration_questions SET background_included = 1").execute(&mut *txn).await?;
            }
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

    // Inclusion-pass outcome counts (0128 follow-up): validate-on, the counts
    // ARE the model's verdicts (just written wholesale row-for-row — the D1
    // design; `parse_inclusion_verdicts` enforces rows-alignment, so
    // `verdicts.len() == rows.len()`); validate-off, the pass did not run
    // (assume-all is an assumption, not a finding), so no claim is made
    // (null, null). No database read — the verdicts are already in hand.
    let (included_questions, total_questions) = match &verdicts {
        Some(v) => (Some(v.iter().filter(|b| **b).count() as u32), Some(v.len() as u32)),
        None => (None, None),
    };

    // Re-read the stored row: the response is the row's full state, not an
    // echo of the request, plus the pass's outcome counts.
    let row = read_row(&state.db, &key).await?;
    let base = row_to_response(row);
    Ok(Json(SaveResponse {
        content: base.content,
        derived_from_model: base.derived_from_model,
        derived_at: base.derived_at,
        draft: base.draft,
        included_questions,
        total_questions,
    })
    .into_response())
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

/// Read the `calibration_questions` rows the inclusion pass must judge, in
/// the deterministic order it lists them (`created_at ASC, rowid ASC`) — the
/// order the verdicts must come back in (rows-aligned). The optional
/// `created_by` scope (plan 0122 pattern, 0128 follow-up D): present → ONLY
/// that creator's rows (other creators' rows must not enter the inclusion
/// prompt); absent → every row (the production behavior). Two static
/// statements for the fixed 2-shape (scoped / unscoped); NULL rows are
/// unreachable by the scoped shape (`WHERE created_by = ?` never matches
/// NULL).
async fn read_questions(
    db: &sqlx::sqlite::SqlitePool,
    created_by: Option<&str>,
) -> AppResult<Vec<CalibrationQuestion>> {
    let rows = if let Some(creator) = created_by {
        sqlx::query_as!(
            CalibrationQuestion,
            r#"SELECT id, question, answer, created_at, background_included, created_by
               FROM calibration_questions
               WHERE created_by = ?
               ORDER BY created_at ASC, rowid ASC"#,
            creator
        )
        .fetch_all(db)
        .await?
    } else {
        sqlx::query_as!(
            CalibrationQuestion,
            r#"SELECT id, question, answer, created_at, background_included, created_by
               FROM calibration_questions
               ORDER BY created_at ASC, rowid ASC"#
        )
        .fetch_all(db)
        .await?
    };
    Ok(rows)
}

/// The D1 save-time inclusion pass: build the System message from the
/// inclusion prompt template (the save's content + every question, each
/// prefixed by its short id), call the judging model, and strict-parse the
/// short-id-keyed JSON verdict object into rows-aligned per-question verdicts. The
/// model is the request's `model_id` (the UI-configured judging model) — it is
/// NOT recorded as provenance (provenance is who *wrote* the background). A
/// malformed reply is a raw error carrying the raw model output (never a
/// guess, never a partial write). `generate_reasoning` is the resolved
/// reasoning-toggle value (absent = true, plan 0128 follow-up).
async fn run_inclusion_pass(
    state: &Arc<AppState>,
    model_id: &str,
    content: &str,
    rows: &[CalibrationQuestion],
    generate_reasoning: bool,
) -> AppResult<Vec<bool>> {
    // {{questions}} (D1): every recorded answer, each prefixed by its short id
    // (the first 8 chars of the row's stored UUID) in double quotes; empty
    // string when there are none. The short ids are the keys of the verdict
    // object the model must emit — rows-aligned to `rows` (created_at ASC,
    // rowid ASC).
    let questions = rows
        .iter()
        .map(|r| format!("\"{}\" Q: {} A: {}", &r.id[..8], r.question, r.answer))
        .collect::<Vec<_>>()
        .join("\n");
    // The short ids in the same rows-aligned order: the exact set of keys the
    // reply's JSON object must contain, each exactly once.
    let short_ids: Vec<&str> = rows.iter().map(|r| &r.id[..8]).collect();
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
            tools: &[],          // inclusion pass: no native tools
            generate_reasoning,  // the UI's reasoning toggle (absent = true)
            started_relay: None, // the pass has no in-flight generation
        },
    )
    .await?
    .text();

    parse_inclusion_verdicts(&reply, &short_ids)
}

/// A JSON object's key/value pairs captured IN ORDER with duplicates kept. A
/// custom `Deserialize` (NOT `serde_json::Map` / `BTreeMap`) so that a
/// duplicate key is VISIBLE to the caller rather than silently last-wins (the
/// reason plain `serde_json::from_str::<Map>` is forbidden here). A top-level
/// value that is not an object (array, scalar, …) is an error.
struct ObjectPairs(Vec<(String, serde_json::Value)>);

impl<'de> serde::Deserialize<'de> for ObjectPairs {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = ObjectPairs;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON object mapping short ids to booleans")
            }
            // Capture every key/value pair IN ORDER; duplicates are kept (the
            // caller detects them) instead of collapsed (Map would last-wins).
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<ObjectPairs, A::Error> {
                let mut pairs = Vec::new();
                while let Some(key) = map.next_key::<String>()? {
                    let value = map.next_value::<serde_json::Value>()?;
                    pairs.push((key, value));
                }
                Ok(ObjectPairs(pairs))
            }
            // A non-object top level is a hard error (the reply must be ONE object).
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, _s: A) -> Result<ObjectPairs, A::Error> {
                Err(A::Error::custom("not a JSON object (got an array)"))
            }
            fn visit_bool<E: serde::de::Error>(self, _b: bool) -> Result<ObjectPairs, E> {
                Err(E::custom("not a JSON object (got a boolean)"))
            }
            fn visit_str<E: serde::de::Error>(self, _s: &str) -> Result<ObjectPairs, E> {
                Err(E::custom("not a JSON object (got a string)"))
            }
            fn visit_i64<E: serde::de::Error>(self, _n: i64) -> Result<ObjectPairs, E> {
                Err(E::custom("not a JSON object (got a number)"))
            }
            fn visit_u64<E: serde::de::Error>(self, _n: u64) -> Result<ObjectPairs, E> {
                Err(E::custom("not a JSON object (got a number)"))
            }
            fn visit_f64<E: serde::de::Error>(self, _n: f64) -> Result<ObjectPairs, E> {
                Err(E::custom("not a JSON object (got a number)"))
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<ObjectPairs, E> {
                Err(E::custom("not a JSON object (got null)"))
            }
        }
        d.deserialize_map(V)
    }
}

/// Strict-parse the inclusion pass's reply into one verdict per question,
/// rows-aligned to the `short_ids` (which are rows-aligned to `rows`). The
/// reply must be a SINGLE JSON object mapping each short id (the first 8 chars
/// of a question's stored UUID — the id printed in the `{{questions}}` block)
/// to a boolean: a JSON boolean, or the exact lowercase strings `"true"` /
/// `"false"`. Every short id must appear EXACTLY once. Any deviation —
/// unparseable JSON, a non-object top level, trailing content, a duplicate
/// key, an unknown key, a missing key, or a bad value — is a raw
/// `ValidationError` carrying the raw model output VERBATIM (never a guess,
/// never a default, never a partial write).
fn parse_inclusion_verdicts(reply: &str, short_ids: &[&str]) -> AppResult<Vec<bool>> {
    // Capture the object's pairs IN ORDER, duplicates kept. `from_str` runs the
    // streaming Deserializer and rejects trailing content; a custom visitor
    // (not `Map`) keeps duplicate keys visible.
    let pairs = serde_json::from_str::<ObjectPairs>(reply)
        .map_err(|e| {
            AppError::ValidationError(format!(
                "inclusion pass: reply is not a single JSON object of short-id -> boolean ({e}) (raw model output: {reply})"
            ))
        })?
        .0;

    // Map each short id -> verdict, detecting duplicates and unknown keys as we
    // go. `seen` is indexed to align with `short_ids` (rows-aligned).
    let mut seen: Vec<Option<bool>> = vec![None; short_ids.len()];
    for (key, value) in &pairs {
        let Some(pos) = short_ids.iter().position(|id| *id == key.as_str()) else {
            return Err(AppError::ValidationError(format!(
                "inclusion pass: unknown short id {key:?} in the reply (raw model output: {reply})"
            )));
        };
        if seen[pos].is_some() {
            return Err(AppError::ValidationError(format!(
                "inclusion pass: duplicate verdict for short id {key:?} (raw model output: {reply})"
            )));
        }
        seen[pos] = Some(parse_bool_value(key, value, reply)?);
    }

    // Completeness: every question's short id has a verdict (no partial write).
    let mut out = Vec::with_capacity(seen.len());
    for (i, v) in seen.iter().enumerate() {
        out.push(v.ok_or_else(|| {
            AppError::ValidationError(format!(
                "inclusion pass: no verdict for short id {} (raw model output: {reply})",
                short_ids[i]
            ))
        })?);
    }
    Ok(out)
}

/// A single verdict value: a JSON boolean, or the exact lowercase strings
/// `"true"` / `"false"`. Anything else is a `ValidationError` with the raw
/// model output (never a guess, never a default).
fn parse_bool_value(key: &str, value: &serde_json::Value, reply: &str) -> AppResult<bool> {
    match value {
        serde_json::Value::Bool(b) => Ok(*b),
        serde_json::Value::String(s) => match s.as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            other => Err(AppError::ValidationError(format!(
                "inclusion pass: short id {key:?} has a non-boolean value {other:?} (raw model output: {reply})"
            ))),
        },
        other => Err(AppError::ValidationError(format!(
            "inclusion pass: short id {key:?} has a non-boolean value {other} (raw model output: {reply})"
        ))),
    }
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

    /// Assert the reply failed with a strict-parse `ValidationError` whose
    /// message carries the raw model output VERBATIM (the "never obfuscate"
    /// contract) — `needle` is the raw reply (or a substring of it).
    fn assert_error_verbatim(err: AppError, needle: &str) {
        match err {
            AppError::ValidationError(msg) => {
                assert!(msg.contains(needle), "expected the error to carry the raw output {needle:?}, got: {msg}");
            }
            other => panic!("expected a ValidationError, got: {other:?}"),
        }
    }

    // --- Happy paths -------------------------------------------------------

    #[test]
    fn parses_an_exact_object_of_boolean_verdicts() {
        let out =
            parse_inclusion_verdicts(r#"{"aaaa1111": true, "bbbb2222": false}"#, &["aaaa1111", "bbbb2222"]).unwrap();
        assert_eq!(out, vec![true, false]);
    }

    #[test]
    fn accepts_lowercase_string_true_false_values() {
        // A JSON boolean OR the exact lowercase strings "true"/"false".
        let out = parse_inclusion_verdicts(
            r#"{"aaaa1111": "true", "bbbb2222": "false", "cccc3333": false}"#,
            &["aaaa1111", "bbbb2222", "cccc3333"],
        )
        .unwrap();
        assert_eq!(out, vec![true, false, false]);
    }

    #[test]
    fn verdicts_are_rows_aligned_not_reply_ordered() {
        // Order-insensitive: the object's keys may appear in any order; the
        // result is still rows-aligned to `short_ids` (the question rows).
        let out =
            parse_inclusion_verdicts(r#"{"bbbb2222": false, "aaaa1111": true}"#, &["aaaa1111", "bbbb2222"]).unwrap();
        assert_eq!(out, vec![true, false]);
    }

    #[test]
    fn empty_object_with_no_questions_is_ok() {
        // No questions → an empty object is the correct (empty) verdict set.
        let out = parse_inclusion_verdicts(r#"{}"#, &[]).unwrap();
        assert!(out.is_empty());
    }

    // --- Malformed replies: each must error, never guess/default -----------

    #[test]
    fn duplicate_key_errors() {
        // A short id appearing twice (duplicate key) is a strict error — the
        // streaming capture keeps it visible rather than silently last-wins.
        assert_validation_error(
            parse_inclusion_verdicts(r#"{"aaaa1111": true, "aaaa1111": false}"#, &["aaaa1111"]).unwrap_err(),
        );
    }

    #[test]
    fn unknown_key_errors() {
        // A key that is not one of the printed short ids.
        assert_validation_error(parse_inclusion_verdicts(r#"{"zzzz9999": true}"#, &["aaaa1111"]).unwrap_err());
    }

    #[test]
    fn missing_key_errors() {
        // One of two short ids has no verdict (incomplete object).
        assert_validation_error(
            parse_inclusion_verdicts(r#"{"aaaa1111": true}"#, &["aaaa1111", "bbbb2222"]).unwrap_err(),
        );
    }

    #[test]
    fn non_object_array_errors() {
        assert_error_verbatim(
            parse_inclusion_verdicts(r#"[true, false]"#, &["aaaa1111"]).unwrap_err(),
            "[true, false]",
        );
    }

    #[test]
    fn non_object_bare_bool_errors() {
        assert_error_verbatim(parse_inclusion_verdicts(r#"true"#, &["aaaa1111"]).unwrap_err(), "true");
    }

    #[test]
    fn non_object_prose_errors() {
        // Prose is not even valid JSON — still a strict ValidationError, with
        // the raw output verbatim (never a guess, never a default).
        assert_error_verbatim(
            parse_inclusion_verdicts("Yes, the first answer is reflected.", &["aaaa1111"]).unwrap_err(),
            "Yes, the first answer is reflected.",
        );
    }

    #[test]
    fn garbage_json_errors() {
        assert_error_verbatim(
            parse_inclusion_verdicts(r#"{"aaaa1111": "#, &["aaaa1111"]).unwrap_err(),
            r#"{"aaaa1111": "#,
        );
    }

    #[test]
    fn trailing_content_after_object_errors() {
        // A SINGLE JSON object is required; trailing content after it is a
        // partial-apply risk and is rejected (not silently ignored).
        assert_error_verbatim(
            parse_inclusion_verdicts(r#"{"aaaa1111": true} and that is all"#, &["aaaa1111"]).unwrap_err(),
            r#"{"aaaa1111": true} and that is all"#,
        );
    }

    #[test]
    fn non_boolean_value_errors() {
        // A number is not a boolean (and not the "true"/"false" strings).
        assert_validation_error(parse_inclusion_verdicts(r#"{"aaaa1111": 1}"#, &["aaaa1111"]).unwrap_err());
        // A string that is not exactly "true"/"false".
        assert_validation_error(parse_inclusion_verdicts(r#"{"aaaa1111": "maybe"}"#, &["aaaa1111"]).unwrap_err());
        // Uppercase "True" is not accepted (exact lowercase only).
        assert_validation_error(parse_inclusion_verdicts(r#"{"aaaa1111": "True"}"#, &["aaaa1111"]).unwrap_err());
    }

    #[test]
    fn empty_reply_errors() {
        assert_validation_error(parse_inclusion_verdicts("", &["aaaa1111"]).unwrap_err());
    }
}
