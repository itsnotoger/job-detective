use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;
use sqlx::sqlite::SqlitePool;
use reqwest::Client;
use std::time::Duration;

// Models
#[derive(Deserialize)]
pub struct ChatRequest {
    pub conversation_id: Option<String>,
    pub message: String,
    pub model_id: Option<String>,
    pub base_url: Option<String>,
}

#[derive(Serialize)]
pub struct ChatResponse {
    pub reply: String,
    pub conversation_id: String,
}

#[derive(Deserialize)]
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

#[derive(Serialize)]
pub struct InsightResponse {
    pub insight: String,
}

#[derive(Deserialize)]
pub struct BranchRequest {
    pub branching_point_id: String,
}

#[derive(Deserialize)]
pub struct InsightRequest {
    pub prompt: String,
}

pub struct AppState {
    pub db: SqlitePool,
    pub client: Client,
    pub api_key: String,
    pub default_model: String,
    pub default_base_url: String,
    pub fallback_models: Vec<String>,
}

pub type AppResult<T> = Result<T, axum::response::IntoResponse>;

// Database Models
#[derive(sqlx::FromRow, Serialize, Deserialize)]
pub struct Conversation {
    pub id: String,
    pub application_id: Option<String>,
    pub title: String,
    pub content: String,
    pub model_id: String,
    pub base_url: String,
}

#[derive(sqlx::FromRow)]
pub struct ConversationMessage {
    pub id: String,
    pub conversation_id: String,
    pub role: String,
    pub content: String,
    pub created_at: chrono::NaiveDateTime,
}
