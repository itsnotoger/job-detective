use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde::de::Error as _;
use serde::Deserialize;
use std::sync::Arc;
use tracing::info;

use crate::content::ContentBlock;
use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::llm::{call_llm, CacheTtl, LlmCallParams, Message, MessageRole};
use crate::models::CalibrationQuestion;

#[derive(Deserialize)]
pub struct UpdateRequest {
    pub content: String,
    pub applied_model: Option<String>,
    pub model_id: Option<String>,
    pub validate: Option<bool>,
    pub generate_reasoning: Option<bool>,
    pub created_by: Option<String>,
}

#[derive(serde::Serialize)]
pub struct Draft {
    pub text: String,
    pub model: Option<String>,
}

#[derive(serde::Serialize)]
pub struct UpdateResponse {
    pub content: String,
    pub derived_from_model: Option<String>,
    pub derived_at: Option<String>,
    pub draft: Option<Draft>,
}

#[derive(serde::Serialize)]
pub struct SaveResponse {
    pub content: String,
    pub derived_from_model: Option<String>,
    pub derived_at: Option<String>,
    pub draft: Option<Draft>,
    pub included_questions: Option<u32>,
    pub total_questions: Option<u32>,
}

#[derive(Deserialize)]
pub struct KeyQuery {
    pub key: Option<String>,
}

pub fn effective_key(q: &KeyQuery) -> String {
    q.key.clone().unwrap_or_else(|| "default".to_string())
}

#[derive(sqlx::FromRow)]
struct BackgroundRow {
    content: String,
    derived_from_model: Option<String>,
    derived_at: Option<String>,
    draft: Option<String>,
    draft_model: Option<String>,
}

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

pub async fn put_user_background(
    State(state): State<Arc<AppState>>,
    Query(q): Query<KeyQuery>,
    Json(req): Json<UpdateRequest>,
) -> AppResult<Response> {
    let key = effective_key(&q);

    let existing = read_row(&state.db, &key).await?;

    if existing.as_ref().is_some_and(|r| r.draft.is_some()) {
        return Err(AppError::Conflict(
            "a derived draft is pending — resolve it before saving (plan 0128 D6)".to_string(),
        ));
    }

    let content_unchanged = req.content == existing.as_ref().map(|r| r.content.clone()).unwrap_or_default();
    if req.applied_model.is_none() && content_unchanged {
        info!("PUT /user-background key={} no-op (content unchanged, no model)", key);
        return Ok(StatusCode::NO_CONTENT.into_response());
    }

    let generate_reasoning = req
        .generate_reasoning
        .ok_or_else(|| AppError::ValidationError("generate_reasoning is required".to_string()))?;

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

    let (included_questions, total_questions) = match &verdicts {
        Some(v) => (Some(v.iter().filter(|b| **b).count() as u32), Some(v.len() as u32)),
        None => (None, None),
    };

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

async fn read_questions(
    db: &sqlx::sqlite::SqlitePool,
    created_by: Option<&str>,
) -> AppResult<Vec<CalibrationQuestion>> {
    let rows = if let Some(creator) = created_by {
        sqlx::query_as!(
            CalibrationQuestion,
            r#"SELECT id, question, answer, created_at, background_included, created_by, origin_conversation_id, origin_message_id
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
            r#"SELECT id, question, answer, created_at, background_included, created_by, origin_conversation_id, origin_message_id
               FROM calibration_questions
               ORDER BY created_at ASC, rowid ASC"#
        )
        .fetch_all(db)
        .await?
    };
    Ok(rows)
}

async fn run_inclusion_pass(
    state: &Arc<AppState>,
    model_id: &str,
    content: &str,
    rows: &[CalibrationQuestion],
    generate_reasoning: bool,
) -> AppResult<Vec<bool>> {
    let questions = rows
        .iter()
        .map(|r| format!("\"{}\" Q: {} A: {}", &r.id[..8], r.question, r.answer))
        .collect::<Vec<_>>()
        .join("\n");
    let short_ids: Vec<&str> = rows.iter().map(|r| &r.id[..8]).collect();
    let values = std::collections::HashMap::from([
        ("questions".to_string(), questions),
        ("user_background".to_string(), content.to_string()),
    ]);
    let system_content = crate::llm::template::resolve(&state.inclusion_prompt, &values)
        .map_err(|e| AppError::InternalError(anyhow::anyhow!("inclusion-prompt.txt: {e}")))?;

    let messages = vec![
        Message {
            role: MessageRole::System,
            content: vec![ContentBlock::Text { text: system_content }],
            source_id: None,
        },
        Message {
            role: MessageRole::User,
            content: vec![ContentBlock::Text {
                text: "Judge which recorded answers are included in the saved background.".to_string(),
            }],
            source_id: None,
        },
    ];

    let reply = call_llm(
        &state.client,
        LlmCallParams {
            provider_type: state.provider_type,
            api_key: &state.api_key,
            base_url: &state.api_url,
            chat_path: state.chat_path(),
            model: model_id,
            messages: &messages,
            tools: &[],
            generate_reasoning,
            max_completion_tokens: state.max_completion_tokens,
            thinking_budget_tokens: state.thinking_budget_tokens,
            // The inclusion pass is a single-shot, non-branching judge call: no cache markers.
            cache_ttl: CacheTtl::Off,
            branch_points: &[],
            started_relay: None,
        },
    )
    .await?
    .text();

    parse_inclusion_verdicts(&reply, &short_ids)
}

struct ObjectPairs(Vec<(String, serde_json::Value)>);

impl<'de> serde::Deserialize<'de> for ObjectPairs {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = ObjectPairs;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON object mapping short ids to booleans")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<ObjectPairs, A::Error> {
                let mut pairs = Vec::new();
                while let Some(key) = map.next_key::<String>()? {
                    let value = map.next_value::<serde_json::Value>()?;
                    pairs.push((key, value));
                }
                Ok(ObjectPairs(pairs))
            }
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

fn parse_inclusion_verdicts(reply: &str, short_ids: &[&str]) -> AppResult<Vec<bool>> {
    let pairs = serde_json::from_str::<ObjectPairs>(reply)
        .map_err(|e| {
            AppError::ValidationError(format!(
                "inclusion pass: reply is not a single JSON object of short-id -> boolean ({e}) (raw model output: {reply})"
            ))
        })?
        .0;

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

    fn assert_validation_error(err: AppError) {
        match err {
            AppError::ValidationError(_) => {}
            other => panic!("expected a ValidationError, got: {other:?}"),
        }
    }

    fn assert_error_verbatim(err: AppError, needle: &str) {
        match err {
            AppError::ValidationError(msg) => {
                assert!(msg.contains(needle), "expected the error to carry the raw output {needle:?}, got: {msg}");
            }
            other => panic!("expected a ValidationError, got: {other:?}"),
        }
    }

    #[test]
    fn parses_an_exact_object_of_boolean_verdicts() {
        let out =
            parse_inclusion_verdicts(r#"{"aaaa1111": true, "bbbb2222": false}"#, &["aaaa1111", "bbbb2222"]).unwrap();
        assert_eq!(out, vec![true, false]);
    }

    #[test]
    fn accepts_lowercase_string_true_false_values() {
        let out = parse_inclusion_verdicts(
            r#"{"aaaa1111": "true", "bbbb2222": "false", "cccc3333": false}"#,
            &["aaaa1111", "bbbb2222", "cccc3333"],
        )
        .unwrap();
        assert_eq!(out, vec![true, false, false]);
    }

    #[test]
    fn verdicts_are_rows_aligned_not_reply_ordered() {
        let out =
            parse_inclusion_verdicts(r#"{"bbbb2222": false, "aaaa1111": true}"#, &["aaaa1111", "bbbb2222"]).unwrap();
        assert_eq!(out, vec![true, false]);
    }

    #[test]
    fn empty_object_with_no_questions_is_ok() {
        let out = parse_inclusion_verdicts(r#"{}"#, &[]).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn duplicate_key_errors() {
        assert_validation_error(
            parse_inclusion_verdicts(r#"{"aaaa1111": true, "aaaa1111": false}"#, &["aaaa1111"]).unwrap_err(),
        );
    }

    #[test]
    fn unknown_key_errors() {
        assert_validation_error(parse_inclusion_verdicts(r#"{"zzzz9999": true}"#, &["aaaa1111"]).unwrap_err());
    }

    #[test]
    fn missing_key_errors() {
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
        assert_error_verbatim(
            parse_inclusion_verdicts(r#"{"aaaa1111": true} and that is all"#, &["aaaa1111"]).unwrap_err(),
            r#"{"aaaa1111": true} and that is all"#,
        );
    }

    #[test]
    fn non_boolean_value_errors() {
        assert_validation_error(parse_inclusion_verdicts(r#"{"aaaa1111": 1}"#, &["aaaa1111"]).unwrap_err());
        assert_validation_error(parse_inclusion_verdicts(r#"{"aaaa1111": "maybe"}"#, &["aaaa1111"]).unwrap_err());
        assert_validation_error(parse_inclusion_verdicts(r#"{"aaaa1111": "True"}"#, &["aaaa1111"]).unwrap_err());
    }

    #[test]
    fn empty_reply_errors() {
        assert_validation_error(parse_inclusion_verdicts("", &["aaaa1111"]).unwrap_err());
    }
}
