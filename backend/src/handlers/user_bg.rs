use axum::{
    extract::{Query, State},
    Json,
};
use serde::Deserialize;
use std::sync::Arc;
use tracing::info;

use crate::db::AppState;
use crate::error::AppResult;

#[derive(Deserialize)]
pub struct UpdateRequest {
    pub content: String,
    // The three fields below are the save-state inputs (plan 0128 Inc 3, D6)
    // that the PUT handler will READ in Inc 4 (the apply path of the save
    // state machine): which model produced the draft being applied, the model
    // the user explicitly chose, and whether the save should be validated
    // first. Inc 3 adds them to the request shape only — all `Option`, so
    // existing callers keep deserializing unchanged — and the handler ignores
    // them until Inc 4 reads them (Inc 4 removes the `expect`s).
    #[expect(dead_code)]
    pub applied_model: Option<String>,
    #[expect(dead_code)]
    pub model_id: Option<String>,
    #[expect(dead_code)]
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

/// PUT /user-background — upsert the stored user background for the keyed row
/// (`?key=`, defaulting to `'default'`). The response is the stored row's
/// full state (re-read after the write) — Inc 3 surfaces the provenance
/// columns read-only; Inc 4's save-state machine (the D6 apply path) is what
/// sets `derived_from_model` / `derived_at` from the request's
/// `applied_model` / `model_id` / `validate` fields.
pub async fn put_user_background(
    State(state): State<Arc<AppState>>,
    Query(q): Query<KeyQuery>,
    Json(req): Json<UpdateRequest>,
) -> AppResult<Json<UpdateResponse>> {
    let key = effective_key(&q);
    sqlx::query!(
        r#"INSERT INTO user_background(key, content) VALUES(?, ?)
           ON CONFLICT(key) DO UPDATE SET content = excluded.content, updated_at = datetime('now')"#,
        key,
        req.content
    )
    .execute(&state.db)
    .await?;

    info!("PUT /user-background key={} length={}", key, req.content.len());
    // Re-read the stored row: the response is the row's full state, not an
    // echo of the request.
    let row = sqlx::query_as!(
        BackgroundRow,
        r#"SELECT content, derived_from_model, derived_at, draft, draft_model
           FROM user_background WHERE key = ?"#,
        key
    )
    .fetch_one(&state.db)
    .await?;
    Ok(Json(row_to_response(Some(row))))
}
