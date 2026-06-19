use axum::{extract::State, Json, extract::Path};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use sqlx::Row;
use sqlx::Column;
use crate::models::ApplicationInput;
use crate::db::{AppState, validate_query};
use crate::error::AppResult;

#[derive(Deserialize)]
pub struct QueryToolRequest {
    pub query: String,
}

#[derive(Serialize)]
pub struct QueryToolResponse {
    pub results: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
pub struct UpdateMessageParams {
    pub id: String,
    pub msg_id: String,
}

pub async fn create_application(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<ApplicationInput>,
) -> AppResult<Json<serde_json::Value>> {
    let app_id = uuid::Uuid::new_v4().to_string();

    sqlx::query(
        "INSERT INTO applications (id, company, company_score, llm_score, source, resume_version, job_title, job_description, applicants, cover_letter, response_delay, initial_response, interview_invite, code_challenge, first_interview, tech_interview, declined_refereed, score, reasons, extra_stats)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
    )
    .bind(&app_id)
    .bind(&payload.company)
    .bind(payload.company_score)
    .bind(payload.llm_score)
    .bind(&payload.source)
    .bind(&payload.resume_version)
    .bind(&payload.job_title)
    .bind(&payload.job_description)
    .bind(&payload.applicants)
    .bind(&payload.cover_letter)
    .bind(payload.response_delay)
    .bind(&payload.initial_response)
    .bind(&payload.interview_invite)
    .bind(&payload.code_challenge)
    .bind(&payload.first_interview)
    .bind(&payload.tech_interview)
    .bind(&payload.declined_refereed)
    .bind(payload.score)
    .bind(&payload.reasons)
    .bind(&payload.extra_stats.unwrap_or_default())
    .execute(&state.db)
    .await?;

    Ok(Json(serde_json::json!({ "id": app_id })))
}

pub async fn execute_query(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<QueryToolRequest>,
) -> AppResult<Json<QueryToolResponse>> {
    validate_query(&payload.query)?;

    let rows = sqlx::query(&payload.query)
        .fetch_all(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    let results: Vec<serde_json::Value> = rows.into_iter().map(|row| {
        let mut map = serde_json::Map::new();
        for column in row.columns() {
            let name = column.name();
            let value = match row.try_get::<i32, _>(name) {
                Ok(v) => serde_json::json!(v),
                Err(_) => match row.try_get::<String, _>(name) {
                    Ok(v) => serde_json::json!(v),
                    Err(_) => match row.try_get::<f64, _>(name) {
                        Ok(v) => serde_json::json!(v),
                        Err(_) => serde_json::Value::Null,
                    },
                },
            };
            map.insert(name.to_string(), value);
        }
        serde_json::json!({ "data": map })
    }).collect();

    Ok(Json(QueryToolResponse { results }))
}

pub async fn update_message(
    State(state): State<Arc<AppState>>,
    Path(params): Path<UpdateMessageParams>,
    Json(payload): Json<serde_json::Value>,
) -> AppResult<Json<serde_json::Value>> {
    sqlx::query("UPDATE conversation_messages SET content = ? WHERE id = ?")
        .bind(payload["content"].as_str())
        .bind(&params.msg_id)
        .execute(&state.db)
        .await?;

    Ok(Json(serde_json::json!({ "status": "success" })))
}
