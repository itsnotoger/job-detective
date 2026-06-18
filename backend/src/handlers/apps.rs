<<<<<<< HEAD
use axum::{extract::State, Path, Json};
use crate::db::{SharedState};
use crate::models::*;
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
    State(state): State<SharedState>,
=======
use axum::{extract::State, Json, Path};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;
use sqlx::sqlite::SqlitePool;
use crate::models::{AppState, ApplicationInput};

pub async fn create_application(
    State(state): State<Arc<AppState>>,
>>>>>>> temp-cleanup-merge
    Json(payload): Json<ApplicationInput>,
) -> Json<serde_json::Value> {
    let app_id = Uuid::new_v4().to_string();

<<<<<<< HEAD
    sqlx::query(
=======
    sqlx::query!(
>>>>>>> temp-cleanup-merge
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
    .expect("Failed to insert application");

    Json(serde_json::json!({ "id": app_id }))
}

<<<<<<< HEAD
#[derive(serde::Deserialize)]
=======
#[derive(Deserialize)]
>>>>>>> temp-cleanup-merge
pub struct QueryToolRequest {
    pub query: String,
}

<<<<<<< HEAD
#[derive(serde::Serialize)]
=======
#[derive(Serialize)]
>>>>>>> temp-cleanup-merge
pub struct QueryToolResponse {
    pub results: Vec<serde_json::Value>,
}

<<<<<<< HEAD
pub async fn execute_query(State(state): State<SharedState>, Json(payload): Json<QueryToolRequest>) -> Json<QueryToolResponse> {
    let results = sqlx::query(&payload.query)
        .fetch_all(&state.db)
        .await
        .map(|rows| {
            let mut res_vec = Vec::new();
            for row in rows {
                let mut map = serde_json::Map::new();
                if let Ok(json) = serde_json::to_value(&row) {
                    map.insert("data".to_string(), json);
                }
                res_vec.push(serde_json::json!(map));
            }
            res_vec
        })
        .unwrap_or_default();
=======
pub async fn execute_query(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<QueryToolRequest>,
) -> Json<QueryToolResponse> {
    validate_query(&payload.query);

    let rows = sqlx::query(&payload.query)
        .fetch_all(&state.db)
        .await
        .expect("Failed to execute query");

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
>>>>>>> temp-cleanup-merge

    Json(QueryToolResponse { results })
}

pub async fn update_message(
<<<<<<< HEAD
    State(state): State<SharedState>,
    Path((id, msg_id)): Path<(String, String)>,
=======
    State(state): State<Arc<AppState>>,
    Path(msg_id): Path<String>,
>>>>>>> temp-cleanup-merge
    Json(payload): Json<serde_json::Value>,
) -> Json<serde_json::Value> {
    sqlx::query("UPDATE conversation_messages SET content = ? WHERE id = ?")
        .bind(payload["content"].as_str())
<<<<<<< HEAD
        .bind(msg_id)
=======
        .bind(&msg_id)
>>>>>>> temp-cleanup-merge
        .execute(&state.db)
        .await
        .expect("Failed to update message");

    Json(serde_json::json!({ "status": "success" }))
}
