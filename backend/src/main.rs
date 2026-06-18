<<<<<<< HEAD
use axum::{routing::get, post, Router, Json, extract::State, path::Path};
=======
use axum::{routing::get, post, put, Router, Json, extract::State};
use serde::{Deserialize, Serialize};
>>>>>>> temp-cleanup-merge
use std::net::SocketAddr;
use tracing::info;
use sqlx::sqlite::SqlitePool;
use dotenvy::dotenv;
use std::env;
use reqwest::Client;
use std::time::Duration;

<<<<<<< HEAD
mod db;
mod models;
mod handlers;

use db::{AppState, SharedState};
use models::*;
use handlers::{
    chat::handle_chat,
    apps::create_application,
    insights::generate_insight,
    branching::branch_conversation,
};
=======
mod error;
mod models;
mod db;
mod handlers;

use crate::error::AppError;
use crate::models::*;
use crate::db::{AppState, validate_query};
use crate::handlers::{
    chat::handle_chat,
    apps::create_application,
    insights::generate_insight,
    branching::branch_conversation,
    apps::execute_query,
    apps::update_message,
};

#[derive(Serialize)]
pub struct ChatResponse {
    pub reply: String,
}

#[derive(Serialize)]
pub struct InsightResponse {
    pub insight: String,
}

#[derive(Deserialize)]
pub struct QueryToolRequest {
    pub query: String,
}

#[derive(Serialize)]
pub struct QueryToolResponse {
    pub results: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
pub struct BranchRequest {
    pub branching_point_id: String,
}
>>>>>>> temp-cleanup-merge

#[tokio::main]
async fn main() {
    dotenv().ok();
    tracing_subscriber::fmt::init();

    let database_url = env::var("DATABASE_URL").expect("DATABASE_URL must be set in .env");
    let api_key = env::var("ANTHROPIC_API_KEY").expect("ANTHROPIC_API_KEY must be set in .env");
    let default_model = env::var("DEFAULT_MODEL").unwrap_or_else(|| "claude-3-5-sonnet-20240620".to_string());
    let default_base_url = env::var("ANTHROPIC_BASE_URL").unwrap_or_else(|| "https://api.anthropic.com".to_string());
    let fallback_models = env::var("AVAILABLE_MODELS")
        .unwrap_or_else(|| "claude-3-5-sonnet-20240620,claude-3-opus-20240230,claude-3-haiku-20240307".to_string())
        .split(',')
        .map(|s| s.trim().to_string())
        .collect();

    let pool = SqlitePool::connect(&database_url)
        .await
        .expect("Failed to connect to SQLite database");

    sqlx::query(include_str!("../../migrations/0001_initial_schema_sqlite.sql"))
        .execute(&pool)
        .await
        .expect("Failed to run migrations");

    sqlx::query(include_str!("../../migrations/0002_add_model_config.sql"))
        .execute(&pool)
        .await
        .expect("Failed to run migrations");

    sqlx::query(include_str!("../../migrations/0003_add_parent_id_to_conversations.sql"))
        .execute(&pool)
        .await
        .expect("Failed to run migrations");

    let state = std::sync::Arc::new(AppState {
        db: pool,
        client: Client::builder().timeout(Duration::from_secs(60)).build().unwrap(),
        api_key,
        default_model,
        default_base_url,
        fallback_models,
    });

    let app = Router::new()
<<<<<<< HEAD
        .route("/", get(db::health_check))
        .route("/", post(handle_chat))
        .route("/applications", post(create_application))
        .route("/analyze", post(generate_insight))
        .route("/query", post(handlers::apps::execute_query))
        .route("/conversations/:id/branch", post(branch_conversation))
        .route("/conversations/:id/messages/:msg_id", put(handlers::apps::update_message))
=======
        .route("/", get(health_check))
        .route("/", post(handlers::chat::handle_chat))
        .route("/applications", post(handlers::apps::create_application))
        .route("/analyze", post(handlers::insights::generate_insight))
        .route("/query", post(execute_query))
        .route("/conversations/:id/branch", post(handlers::branching::branch_conversation))
        .route("/conversations/:id/messages/:msg_id", put(update_message))
>>>>>>> temp-cleanup-merge
        .with_state(state);

    let addr = SocketAddr::from(([0, 0, 0, 0], 3000));
    info!("Backend server running on http://{}", addr);

    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
<<<<<<< HEAD
=======

async fn health_check(State(state): State<std::sync::Arc<AppState>>) -> &'static str {
    let _ = sqlx::query("SELECT 1").execute(&state.db).await;
    "OK"
}
>>>>>>> temp-cleanup-merge
