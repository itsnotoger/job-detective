use axum::{
    routing::{delete, get, patch, post, put},
    Router,
};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};
use std::env;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use tower_http::cors::{Any, CorsLayer};
use tracing::{error, info};

mod content;
mod db;
mod error;
mod generation;
mod handlers;
mod llm;
mod models;
mod staleness;
mod tools;
mod tree;

use crate::db::{AppState, ProviderType};
use crate::handlers::{
    apps::{
        create_application, delete_application, delete_message, delete_run, execute_query, get_application,
        list_applications, update_application, update_message,
    },
    branching::branch_message,
    calibration::{
        delete_all_calibration_questions, delete_calibration_question, derive_background, list_calibration_questions,
        record_calibration_question, resolve_background_draft, update_calibration_answer,
    },
    chat::handle_chat,
    continuation::continue_run,
    conversations::{
        delete_conversation, get_conversation, list_conversations, put_conversation_view, rename_conversation,
        validate_conversation,
    },
    forking::fork_conversation,
    generations::{attach_stream, list_generations, stop_generation},
    job_links::{
        get_most_recent_conversation, link_application, list_application_conversations, list_conversation_applications,
        unlink_application,
    },
    models::get_models,
    tools::get_tools,
    user_bg::{get_user_background, put_user_background},
};

fn resolve_sqlite_url(database_url: &str, base_dir: &Path) -> String {
    const PREFIX: &str = "sqlite:";
    let Some(rest) = database_url.strip_prefix(PREFIX) else {
        return database_url.to_string();
    };
    let (path_part, query) = match rest.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (rest, None),
    };
    if path_part == ":memory:" {
        return database_url.to_string();
    }
    let path = Path::new(path_part);
    if path.is_absolute() {
        return database_url.to_string();
    }
    let resolved: PathBuf = base_dir.join(path);
    match query {
        Some(q) => format!("{PREFIX}{}?{}", resolved.display(), q),
        None => format!("{PREFIX}{}", resolved.display()),
    }
}

#[tokio::main]
async fn main() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    dotenvy::from_path(manifest_dir.join(".env")).ok();
    let filter = std::env::var("RUST_LOG")
        .ok()
        .map(tracing_subscriber::filter::EnvFilter::new)
        .unwrap_or_else(|| tracing_subscriber::filter::EnvFilter::new("warn"));
    tracing_subscriber::fmt::Subscriber::builder().with_env_filter(filter).init();

    let database_url = env::var("DATABASE_URL").expect("DATABASE_URL must be set in .env");
    let database_url = resolve_sqlite_url(&database_url, manifest_dir);

    let api_key = env::var("API_KEY").expect("Set API_KEY in .env");

    let api_url: String = env::var("BASE_URL").expect("Set BASE_URL in .env");

    // The LLM HTTP client's wall-clock request timeout, in seconds. Mirrors the
    // DATABASE_URL loud-fail: a missing/malformed value aborts startup rather
    // than silently defaulting (no silent fallbacks).
    let llm_timeout_secs: u64 = env::var("LLM_TIMEOUT_SECS")
        .expect("LLM_TIMEOUT_SECS must be set in .env")
        .parse()
        .expect("LLM_TIMEOUT_SECS must be a positive integer (seconds)");

    let provider_type_str = env::var("PROVIDER_TYPE").ok().unwrap_or_else(|| "openai_compatible".to_string());
    let provider_type = ProviderType::from_str(&provider_type_str).unwrap_or_else(|e| {
        panic!("invalid PROVIDER_TYPE: {e}");
    });

    let default_model: Option<String> = env::var("DEFAULT_MODEL").ok().filter(|s| !s.is_empty());

    let pool = SqlitePool::connect_with(
        SqliteConnectOptions::from_str(&database_url).expect("invalid DATABASE_URL").foreign_keys(true),
    )
    .await
    .expect("Failed to connect to SQLite database");

    // Opened after the write pool: rollback-journal recovery needs a writable connection.
    let db_ro = SqlitePool::connect_with(
        SqliteConnectOptions::from_str(&database_url)
            .expect("failed to parse DATABASE_URL")
            .read_only(true)
            .create_if_missing(false),
    )
    .await
    .expect("failed to connect to read-only SQLite pool");

    match crate::handlers::provisional::sweep_provisional_nodes(&pool).await {
        Ok(n) if n > 0 => info!("startup sweep: rolled back {n} leftover provisional node(s)"),
        Ok(_) => {}
        Err(e) => error!("startup sweep failed: {e}"),
    }

    // Prompt files are read raw: the file bytes ARE the prompt (no trim) — the derive
    // and inclusion prompts below follow the same convention.
    let system_prompt =
        std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".config/system-prompt.txt"))
            .unwrap_or_else(|_| {
                panic!(
            "system-prompt.txt not found; ensure the provisioner has run or create backend/.config/system-prompt.txt"
        );
            });

    let derive_prompt =
        std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".config/derive-prompt.txt"))
            .unwrap_or_else(|_| {
                panic!(
            "derive-prompt.txt not found; ensure the provisioner has run or create backend/.config/derive-prompt.txt"
        );
            });

    let inclusion_prompt =
        std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".config/inclusion-prompt.txt"))
            .unwrap_or_else(|_| {
                panic!(
            "inclusion-prompt.txt not found; ensure the provisioner has run or create backend/.config/inclusion-prompt.txt"
        );
            });

    // Tool registry is loaded from backend/.config/tools/ (one subdirectory per bag, one
    // .json per tool). Every file the loader looks for must be present and well-formed, or
    // startup panics — mirroring the prompt-file loads above (no fallback, no partial load).
    let tools = crate::tools::load_tools(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".config"));

    let missing = crate::llm::template::missing_required(&system_prompt, &["user_background"]);
    if !missing.is_empty() {
        panic!("system-prompt.txt is missing required template variable(s): {}", missing.join(", "));
    }
    let missing = crate::llm::template::missing_required(&derive_prompt, &["user_background", "questions"]);
    if !missing.is_empty() {
        panic!("derive-prompt.txt is missing required template variable(s): {}", missing.join(", "));
    }
    let missing = crate::llm::template::missing_required(&inclusion_prompt, &["user_background", "questions"]);
    if !missing.is_empty() {
        panic!("inclusion-prompt.txt is missing required template variable(s): {}", missing.join(", "));
    }

    let state = std::sync::Arc::new(AppState {
        db: pool,
        db_ro,
        api_key,
        api_url,
        provider_type,
        client: reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(llm_timeout_secs))
            .build()
            .expect("failed to build LLM HTTP client"),
        system_prompt: system_prompt.clone(),
        derive_prompt,
        inclusion_prompt,
        default_model,
        generations: std::sync::Arc::new(crate::generation::GenerationRegistry::new()),
        tools,
    });

    let cors = CorsLayer::new().allow_origin(Any).allow_methods(Any).allow_headers(Any);

    let app = Router::new()
        .route("/", get(db::health_check))
        .route("/", post(handle_chat))
        .route("/applications", post(create_application))
        .route("/applications", get(list_applications))
        .route("/applications/:id", get(get_application))
        .route("/applications/:id", put(update_application))
        .route("/applications/:id", delete(delete_application))
        .route("/query", post(execute_query))
        .route("/conversations", get(list_conversations))
        .route("/conversations/:id", get(get_conversation))
        .route("/conversations/:id", patch(rename_conversation))
        .route("/conversations/:id", delete(delete_conversation))
        .route("/conversations/:id/validate", get(validate_conversation))
        .route("/conversations/:id/view", put(put_conversation_view))
        .route("/conversations/:parent_id/fork", post(fork_conversation))
        .route("/conversations/:id/branch", post(branch_message))
        .route("/conversations/:id/continue", post(continue_run))
        .route("/generations", get(list_generations))
        .route("/conversations/:id/stop", post(stop_generation))
        .route("/conversations/:id/stream", get(attach_stream))
        .route("/conversations/:id/messages/:msg_id", put(update_message))
        .route("/conversations/:id/messages/:msg_id", delete(delete_message))
        .route("/conversations/:id/runs/:run_id", delete(delete_run))
        .route("/models", get(get_models))
        .route("/tools", get(get_tools))
        .route("/user-background", get(get_user_background))
        .route("/user-background", put(put_user_background))
        .route(
            "/calibration/questions",
            get(list_calibration_questions).post(record_calibration_question).delete(delete_all_calibration_questions),
        )
        .route("/calibration/questions/:id", delete(delete_calibration_question).patch(update_calibration_answer))
        .route("/calibration/derive", post(derive_background))
        .route("/calibration/derive/resolve", post(resolve_background_draft))
        .route("/conversations/:id/applications", get(list_conversation_applications))
        .route("/conversations/:id/applications/:application_id", post(link_application).delete(unlink_application))
        .route("/applications/:id/conversations", get(list_application_conversations))
        .route("/applications/:id/conversations/most-recent", get(get_most_recent_conversation))
        .layer(cors)
        .with_state(state);

    let port: u16 = env::var("BACKEND_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(3000);
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    info!("Backend server running on http://{}", addr);

    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
