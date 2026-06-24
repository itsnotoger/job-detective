use axum::{routing::{get, post, put}, Router, Json};
use tower_http::cors::{CorsLayer, Any};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use tracing::info;
use sqlx::sqlite::SqlitePool;
use dotenvy::dotenv;
use std::env;
use std::fs;

mod error;
mod models;
mod db;
mod llm;
mod handlers;

use crate::error::AppError;
use crate::models::*;
use crate::db::{AppState, validate_query};
use crate::handlers::{
    chat::handle_chat,
    apps::{create_application, execute_query, update_message},
    insights::generate_insight,
    branching::branch_conversation,
    models::get_models,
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

#[tokio::main]
async fn main() {
    dotenv().ok();
    tracing_subscriber::fmt::init();

    let database_url = env::var("DATABASE_URL").expect("DATABASE_URL must be set in .env");

    // Support both ANTHROPIC_AUTH_TOKEN (LMStudio) and ANTHROPIC_API_KEY (Anthropic)
    let api_key = env::var("ANTHROPIC_AUTH_TOKEN")
        .or_else(|_| env::var("ANTHROPIC_API_KEY"))
        .expect("Set ANTHROPIC_AUTH_TOKEN or ANTHROPIC_API_KEY in .env");

    let default_model = env::var("DEFAULT_MODEL").expect("DEFAULT_MODEL must be set in .env");

    // Load provider config (api_url + models) from data/provider_models.json
    let (api_url, default_models) = load_provider_config();

    let pool = SqlitePool::connect(&database_url)
        .await
        .expect("Failed to connect to SQLite database");

    let state = std::sync::Arc::new(AppState {
        db: pool,
        api_key,
        default_model,
        api_url,
        default_models,
        client: reqwest::Client::new(),
    });

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    let app = Router::new()
        .route("/", get(db::health_check))
        .route("/", post(handle_chat))
        .route("/applications", post(create_application))
        .route("/analyze", post(generate_insight))
        .route("/query", post(execute_query))
        .route("/conversations/:id/branch", post(branch_conversation))
        .route("/conversations/:id/messages/:msg_id", put(update_message))
        .route("/models", get(get_models))
        .layer(cors)
        .with_state(state);

    let port: u16 = env::var("BACKEND_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(3000);
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    info!("Backend server running on http://{}", addr);

    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    axum::serve(listener, app).await.unwrap();
}

/// Load provider config from data/provider_models.json.
/// Returns (api_url, models) tuple.
fn load_provider_config() -> (String, Vec<String>) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(|p| p.join("data/provider_models.json"));

    if let Some(path) = path {
        if let Ok(contents) = fs::read_to_string(&path) {
            if let Ok(config) = serde_json::from_str::<serde_json::Value>(&contents) {
                let api_url = config
                    .get("api_url")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let models = config
                    .get("models")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|v| v.as_str().map(String::from)).collect())
                    .unwrap_or_default();
                return (api_url, models);
            }
        }
    }
    panic!("Failed to load data/provider_models.json — check that the file exists and contains valid JSON");
}
