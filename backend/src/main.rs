use axum::{routing::{get, post, put}, Router, Json};
use tower_http::cors::{CorsLayer, Any};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use tracing::info;
use sqlx::sqlite::SqlitePool;
use dotenvy::dotenv;
use std::env;
use tokio::sync::OnceCell;

mod error;
mod models;
mod db;
mod llm;
mod handlers;

use crate::error::AppError;
use crate::models::*;
use crate::db::{AppState, ProviderType, validate_query};
use crate::handlers::{
    chat::handle_chat,
    apps::{create_application, execute_query, update_message},
    insights::generate_insight,
    branching::branch_conversation,
    models::get_models,
    conversations::{list_conversations, get_conversation},
    user_bg::{get_user_background, put_user_background},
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

    // The API key for the configured provider.
    let api_key = env::var("API_KEY").expect("Set API_KEY in .env");

    // The base URL for the provider (e.g., http://localhost:1234/v1 or https://api.anthropic.com).
    let api_url: String = env::var("BASE_URL")
        .expect("Set BASE_URL in .env");

    // The provider type determines auth headers, API paths, and model query behavior.
    let provider_type_str = env::var("PROVIDER_TYPE")
        .ok()
        .unwrap_or_else(|| "openai_compatible".to_string());
    let provider_type = ProviderType::from_str(&provider_type_str);

    let pool = SqlitePool::connect(&database_url)
        .await
        .expect("Failed to connect to SQLite database");

    // Load the agent system prompt from disk.
    // Resolve relative to CARGO_MANIFEST_DIR (backend/) so it works
    // regardless of the working directory the binary is invoked from.
    let system_prompt = std::env::var("CARGO_MANIFEST_DIR")
        .ok()
        .and_then(|dir| {
            std::fs::read_to_string(std::path::Path::new(&dir).join(".config/system-prompt.txt")).ok()
        })
        .unwrap_or_else(|| {
            tracing::warn!("system-prompt.txt not found; using empty");
            String::new()
        });

    let state = std::sync::Arc::new(AppState {
        db: pool,
        api_key,
        api_url,
        provider_type,
        client: reqwest::Client::new(),
        system_prompt: system_prompt.clone(),
        models_dump: OnceCell::new(),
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
        .route("/conversations", get(list_conversations))
        .route("/conversations/:id", get(get_conversation))
        .route("/conversations/:id/branch", post(branch_conversation))
        .route("/conversations/:id/messages/:msg_id", put(update_message))
        .route("/models", get(get_models))
        .route("/user-background", get(get_user_background))
        .route("/user-background", put(put_user_background))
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
