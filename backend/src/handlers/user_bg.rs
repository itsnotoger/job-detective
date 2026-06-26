use axum::{extract::State, Json};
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

/// GET /user-background — return the current user background.
pub async fn get_user_background(
    State(state): State<Arc<AppState>>,
) -> AppResult<Json<UpdateResponse>> {
    let row = sqlx::query!(
        r#"SELECT content FROM user_background WHERE id = 1"#
    )
    .fetch_one(&state.db)
    .await;

    let content = match row {
        Ok(r) => r.content,
        Err(sqlx::Error::RowNotFound) => String::new(),
        Err(e) => return Err(e.into()),
    };

    info!("GET /user-background length={}", content.len());
    Ok(Json(UpdateResponse { content }))
}

/// PUT /user-background — store the user background.
pub async fn put_user_background(
    State(state): State<Arc<AppState>>,
    Json(req): Json<UpdateRequest>,
) -> AppResult<Json<UpdateResponse>> {
    sqlx::query!(
        r#"INSERT OR REPLACE INTO user_background(id, content) VALUES(1, ?)"#,
        req.content
    )
    .execute(&state.db)
    .await?;

    info!("PUT /user-background length={}", req.content.len());
    Ok(Json(UpdateResponse {
        content: req.content,
    }))
}
