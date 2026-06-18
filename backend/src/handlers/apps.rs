use axum::{extract::State, Path, Json};
use crate::db::{AppState, validate_query};
use crate::models::*;
use sqlx::Row;
use sqlx::Column;
use uuid::Uuid;
use chrono::NaiveDateTime;

#[derive(serde::Deserialize)]
pub struct ApplicationInput {
    pub company: String,
    pub company_score: Option<i32>,
    pub llm_score: Option<i32>,
    pub source: Option<String>,
    pub resume_version: Option<String>,
    pub job_title: Option<String>,
    pub job_description: Option<String>,
    pub applicants: Option<i32>,
    pub cover_letter: Option<String>,
    pub response_delay: Option<i32>,
    pub initial_response: Option<String>,
    pub interview_invite: Option<bool>,
    pub code_challenge: Option<bool>,
    pub first_interview: Option<bool>,
    pub tech_interview: Option<bool>,
    pub declined_refereed: Option<bool>,
    pub score: Option<i32>,
    pub reasons: Option<String>,
    pub extra_stats: Option<String>,
}

pub async fn create_application(
    State(state): State<std::sync::Arc<AppState>>,
    Json(payload): Json<ApplicationInput>,
) -> Result<Json<serde_json::Value>, crate::error::AppError> {
    let app_id = Uuid::new_v4().to_string();

    sqlx::query(
        "INSERT INTO applications (id, company, company_score, llm_score, source, resume_version, job_title, job_description, applicants, cover_letter, response_delay, initial_response, interview_invite, code_challenge, first_interview, tech_interview, declined_refereed, score, reasons, extra_stats)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        app_id,
        payload.company,
        payload.company_score,
        payload.llm_score,
        payload.source,
        payload.resume_version,
        payload.job_title,
        payload.job_description,
        payload.applicants,
        payload.cover_letter,
        payload.response_delay,
        payload.initial_response,
        payload.interview_invite,
        payload.code_challenge,
        payload.first_interview,
        payload.tech_interview,
        payload.declined_refereed,
        payload.score,
        payload.reasons,
        payload.extra_stats.unwrap_or_default()
    )
    .execute(&state.db)
    .await
    .map_err(|e| crate::error::AppError::ValidationError(e.to_string()))?;

    Ok(Json(serde_json::json!({ "id": app_id })))
}

#[derive(serde::Deserialize)]
pub struct QueryToolRequest {
    pub query: String,
}

#[derive(serde::Serialize)]
pub struct QueryToolResponse {
    pub results: Vec<serde_json::Value>,
}

pub async fn execute_query(
    State(state): State<std::sync::Arc<AppState>>,
    Json(payload): Json<QueryToolRequest>,
) -> Result<Json<QueryToolResponse>, crate::error::AppError> {
    validate_query(&payload.query)?;

    let rows = sqlx::query(&payload.query)
        .fetch_all(&state.db)
        .await
        .map_err(|e| crate::error::AppError::ValidationError(e.to_string()))?;

    let results: Vec<serde_json::Value> = rows.into_iter().map(|row| {
        let mut map = serde_json::Map::new();
        for column in row.columns() {
            let name = column.name();
            let value: serde_json::Value = match column.type_info().column_type() {
                sqlx::types::SqlType::Integer => {
                    row.try_get::<i32, _>(name).ok().map(|v| serde_json::json!(v)).unwrap_or(serde_json::Value::Null)
                }
                sqlx::types::SqlType::Text => {
                    row.try_get::<String, _>(name).ok().map(|v| serde_json::json!(v)).unwrap_or(serde_json::Value::Null)
                }
                sqlx::types::SqlType::Float => {
                    row.try_get::<f64, _>(name).ok().map(|v| serde_json::json!(v)).unwrap_or(serde_json::Value::Null)
                }
                _ => serde_json::Value::Null,
            };
            map.insert(name.to_string(), value);
        }
        serde_json::json!({ "data": map })
    }).collect();

    Ok(Json(QueryToolResponse { results }))
}

pub async fn update_message(
    State(state): State<std::sync::Arc<AppState>>,
    Path(msg_id): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, crate::error::AppError> {
    sqlx::query("UPDATE conversation_messages SET content = ? WHERE id = ?")
        .bind(payload["content"].as_str())
        .bind(&msg_id)
        .execute(&state.db)
        .await
        .map_err(|e| crate::error::AppError::ValidationError(e.to_string()))?;

    Ok(Json(serde_json::json!({ "status": "success" })))
}
