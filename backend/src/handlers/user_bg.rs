use axum::{extract::{Query, State}, Json};
use serde::Deserialize;
use std::sync::Arc;
use tracing::info;

use crate::db::AppState;
use crate::error::AppResult;

#[derive(Deserialize)]
pub struct UpdateRequest {
    pub content: String,
}

#[derive(serde::Serialize)]
pub struct UpdateResponse {
    pub content: String,
}

/// The keyed user-background table has one row per `key`. The production
/// frontend sends no `?key=` param and always addresses the real background
/// stored under `key = 'default'`; tests send `key=test` so they can
/// structurally never clobber the real row.
#[derive(Deserialize)]
pub struct KeyQuery {
    pub key: Option<String>,
}

/// The effective key for a request: the explicit `?key=` param, or `'default'`
/// when the caller sends none (the production/frontend path).
fn effective_key(q: &KeyQuery) -> String {
    q.key
        .clone()
        .unwrap_or_else(|| "default".to_string())
}

/// GET /user-background — return the stored user background for the keyed row
/// (`?key=`, defaulting to `'default'`). A missing row returns empty content,
/// preserving the pre-keyed "no row → empty" contract.
pub async fn get_user_background(
    State(state): State<Arc<AppState>>,
    Query(q): Query<KeyQuery>,
) -> AppResult<Json<UpdateResponse>> {
    let key = effective_key(&q);
    let content = match sqlx::query!(
        r#"SELECT content FROM user_background WHERE key = ?"#,
        key
    )
    .fetch_optional(&state.db)
    .await?
    {
        Some(r) => r.content,
        None => String::new(),
    };

    info!("GET /user-background key={} length={}", key, content.len());
    Ok(Json(UpdateResponse { content }))
}

/// PUT /user-background — upsert the stored user background for the keyed row
/// (`?key=`, defaulting to `'default'`).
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
    Ok(Json(UpdateResponse {
        content: req.content,
    }))
}
