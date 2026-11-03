use axum::{
    routing::{delete, get, post, put},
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
    conversations::{get_conversation, list_conversations, put_conversation_view, validate_conversation},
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

/// Resolve a relative SQLite path in a `sqlite:` DATABASE_URL against
/// `base_dir` (the directory containing the .env file, i.e. backend/), so
/// the binary works from any working directory. Absolute paths and
/// `sqlite::memory:` pass through unchanged.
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
    // Resolve .env relative to CARGO_MANIFEST_DIR (backend/, baked in at
    // compile time) so the binary works regardless of the working directory
    // it is invoked from — same pattern as system-prompt.txt below.
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    dotenvy::from_path(manifest_dir.join(".env")).ok();
    let filter = std::env::var("RUST_LOG")
        .ok()
        .map(tracing_subscriber::filter::EnvFilter::new)
        .unwrap_or_else(|| tracing_subscriber::filter::EnvFilter::new("warn"));
    tracing_subscriber::fmt::Subscriber::builder().with_env_filter(filter).init();

    let database_url = env::var("DATABASE_URL").expect("DATABASE_URL must be set in .env");
    // The .env may carry a path relative to its own directory (backend/);
    // anchor it there so the URL resolves identically from any cwd.
    let database_url = resolve_sqlite_url(&database_url, manifest_dir);

    // The API key for the configured provider.
    let api_key = env::var("API_KEY").expect("Set API_KEY in .env");

    // The base URL for the provider (e.g., http://localhost:1234/v1 or https://api.anthropic.com).
    let api_url: String = env::var("BASE_URL").expect("Set BASE_URL in .env");

    // The provider type determines auth headers, API paths, and model query behavior.
    let provider_type_str = env::var("PROVIDER_TYPE").ok().unwrap_or_else(|| "openai_compatible".to_string());
    // A typo must not silently switch the API shape — fail at startup.
    let provider_type = ProviderType::from_str(&provider_type_str).unwrap_or_else(|e| {
        panic!("invalid PROVIDER_TYPE: {e}");
    });

    // Optional fallback model id (plan 0052, inc 3, option (b)): explicit user
    // config for dialects whose `/models` endpoint doesn't work. Empty/unset →
    // `None` (the `/models` handler errors exactly as it always has).
    let default_model: Option<String> = env::var("DEFAULT_MODEL").ok().filter(|s| !s.is_empty());

    // Pin FK enforcement explicitly: sqlx 0.9 defaults to ON, but a URL or
    // library change must not be able to silently disable it.
    let pool = SqlitePool::connect_with(
        SqliteConnectOptions::from_str(&database_url).expect("invalid DATABASE_URL").foreign_keys(true),
    )
    .await
    .expect("Failed to connect to SQLite database");

    // Read-only pool for /query and the query_sql native tool: write
    // prevention is enforced by the storage engine. Opened AFTER the write
    // pool (order matters — rollback-journal recovery happens on a connection
    // that can write); no FK pin here, the write pool stays authoritative.
    let db_ro = SqlitePool::connect_with(
        SqliteConnectOptions::from_str(&database_url)
            .expect("failed to parse DATABASE_URL")
            .read_only(true)
            .create_if_missing(false),
    )
    .await
    .expect("failed to connect to read-only SQLite pool");

    // Startup sweep (plan 0123 Inc 4): a branch generation that died hard
    // (process killed, OOM, panic) leaves its provisional node behind — the
    // guard's drop never ran. Roll every leftover provisional node back to
    // pre-branch state before serving traffic. Per-row errors are logged and
    // do not abort startup (one corrupt row must not wedge the backend).
    match crate::handlers::provisional::sweep_provisional_nodes(&pool).await {
        Ok(n) if n > 0 => info!("startup sweep: rolled back {n} leftover provisional node(s)"),
        Ok(_) => {}
        Err(e) => error!("startup sweep failed: {e}"),
    }

    // Load the agent system prompt from disk.
    // Resolve relative to CARGO_MANIFEST_DIR (backend/, baked in at compile
    // time) so it works regardless of the working directory the binary is
    // invoked from.
    let system_prompt =
        std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".config/system-prompt.txt"))
            .unwrap_or_else(|_| {
                panic!(
            "system-prompt.txt not found; ensure the provisioner has run or create backend/.config/system-prompt.txt"
        );
            });

    // Load the calibration derive prompt (plan 0109 Inc 4) — the System
    // message for POST /calibration/derive. Same convention as the main
    // system prompt: CARGO_MANIFEST_DIR-relative, raw read (the file bytes
    // ARE the prompt — no trim), panic on missing (startup config).
    let derive_prompt =
        std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".config/derive-prompt.txt"))
            .unwrap_or_else(|_| {
                panic!(
            "derive-prompt.txt not found; ensure the provisioner has run or create backend/.config/derive-prompt.txt"
        );
            });

    // Load the inclusion-pass prompt (D11, plan 0128) — the System message
    // for the save-time inclusion pass (Inc 4). Same convention as the other
    // prompt files: CARGO_MANIFEST_DIR-relative, raw read (the file bytes ARE
    // the prompt — no trim), panic on missing (startup config).
    let inclusion_prompt =
        std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".config/inclusion-prompt.txt"))
            .unwrap_or_else(|_| {
                panic!(
            "inclusion-prompt.txt not found; ensure the provisioner has run or create backend/.config/inclusion-prompt.txt"
        );
            });

    // Validate required template variables (D11, plan 0128): each use site
    // declares the variables it requires; a required variable ABSENT from its
    // file is a startup panic (same convention as the missing-file panics).
    // system-prompt.txt carries {{user_background}} (messages.rs resolves it
    // from the DB background per generation); derive-prompt.txt and
    // inclusion-prompt.txt carry {{user_background}} + {{questions}}
    // (calibration.rs derive / the Inc 4 inclusion pass). An EXTRA placeholder
    // in a file that its use site does not resolve is caught at assembly time
    // (fail loud), not here — this check guarantees only the required ones.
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
        // A wedged provider must not block a handler indefinitely.
        client: reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .expect("failed to build LLM HTTP client"),
        system_prompt: system_prompt.clone(),
        derive_prompt,
        inclusion_prompt,
        default_model,
        // The in-memory generation registry (plan 0111 Inc 4, D6): one entry
        // per in-flight generation, removed unconditionally by each spawned
        // task's drop guard.
        generations: std::sync::Arc::new(crate::generation::GenerationRegistry::new()),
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
