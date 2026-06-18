use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;
use sqlx::sqlite::SqlitePool;
use crate::models::{AppState, ApplicationInput};

pub async fn create_application(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<ApplicationInput>,
) -> Json<serde_json::Value> {
    let app_id = Uuid::new_v4().to_string();

    sqlx::query!(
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
