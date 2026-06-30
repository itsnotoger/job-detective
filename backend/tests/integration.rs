//! Integration tests for the job-detective backend.
//!
//! Uses in-memory SQLite and `JD_TEST_MODE=1` to exercise the full
//! POST → PUT edit → POST regenerate flow without any external LLM.

use axum::{Router, body::Body, http::Request, routing::{post, put}};
use axum::http::StatusCode;
use http_body_util::BodyExt;
use sqlx::SqlitePool;
use std::sync::Arc;
use tower::ServiceExt; // for `oneshot()`

use job_detective_backend::db::{AppState, ProviderType};

// ── Helpers ──────────────────────────────────────────────────────────

/// Create an in-memory SQLite pool and run all schema migrations inline.
async fn make_state() -> Arc<AppState> {
    let pool = SqlitePool::connect("sqlite::memory:")
        .await
        .expect("in-memory SQLite connect");

    // applications
    sqlx::query!(
        r#"CREATE TABLE IF NOT EXISTS applications (
            id TEXT PRIMARY KEY,
            company TEXT NOT NULL,
            company_score INTEGER,
            llm_score INTEGER,
            apply_date DATETIME DEFAULT CURRENT_TIMESTAMP,
            source TEXT,
            resume_version TEXT,
            job_title TEXT,
            job_description TEXT,
            applicants INTEGER,
            cover_letter TEXT,
            response_delay INTEGER,
            initial_response TEXT,
            interview_invite BOOLEAN DEFAULT 0,
            code_challenge BOOLEAN DEFAULT 0,
            first_interview BOOLEAN DEFAULT 0,
            tech_interview BOOLEAN DEFAULT 0,
            declined_referred BOOLEAN DEFAULT 0,
            score INTEGER,
            reasons TEXT,
            job_type TEXT,
            extra_stats TEXT DEFAULT '{}',
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP
        )"#
    )
    .execute(&pool)
    .await
    .unwrap();

    // conversations (content column dropped by migration 0004)
    sqlx::query!(
        r#"CREATE TABLE IF NOT EXISTS conversations (
            id TEXT PRIMARY KEY,
            application_id TEXT,
            title TEXT NOT NULL,
            model_id TEXT,
            base_url TEXT,
            parent_id TEXT,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            selected_path TEXT NOT NULL DEFAULT '[]'
        )"#
    )
    .execute(&pool)
    .await
    .unwrap();

    // conversation_messages with tree columns
    sqlx::query!(
        r#"CREATE TABLE IF NOT EXISTS conversation_messages (
            id TEXT PRIMARY KEY,
            conversation_id TEXT,
            role TEXT NOT NULL,
            content TEXT NOT NULL,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            parent_message_id TEXT,
            version INTEGER NOT NULL DEFAULT 1
        )"#
    )
    .execute(&pool)
    .await
    .unwrap();

    // user_background
    sqlx::query!(
        r#"CREATE TABLE IF NOT EXISTS user_background (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            content TEXT NOT NULL DEFAULT '',
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        )"#
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query!("INSERT OR IGNORE INTO user_background(id) VALUES(1)")
        .execute(&pool)
        .await
        .unwrap();

    Arc::new(AppState {
        db: pool,
        api_key: "test-key".to_string(),
        api_url: "http://localhost:1234".to_string(),
        provider_type: ProviderType::OpenAiCompatible,
        client: reqwest::Client::new(),
        system_prompt: String::new(),
        models_dump: tokio::sync::OnceCell::new(),
    })
}

/// Build an Axum `Router` with only the routes needed for the test.
fn make_app(state: Arc<AppState>) -> Router {
    use job_detective_backend::handlers::{
        chat::handle_chat,
        apps::update_message,
        regenerate::regenerate_message,
    };

    Router::new()
        .route("/", post(handle_chat))
        .route("/conversations/:id/messages/:msg_id", put(update_message))
        .route("/conversations/:id/regenerate", post(regenerate_message))
        .with_state(state)
}

/// Extract response body bytes and assert 200 OK.
async fn json_response<T: serde::de::DeserializeOwned>(
    res: axum::http::Response<Body>,
) -> T {
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = res
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes();
    serde_json::from_slice(&bytes).expect("response body is valid JSON")
}

// ── Test ─────────────────────────────────────────────────────────────

/// Full regenerate flow: send message → edit user message → regenerate.
///
/// | Step | HTTP | Endpoint | Body | Assert |
/// |------|------|----------|------|--------|
/// | 1 | POST | `/` | `{ "message": "hello", "model_id": "test-model" }` | reply == "mock llm response for user message: hello" |
/// | 2 | PUT | `/conversations/:id/messages/:user_msg_id` | `{ "content": "hello 2" }` | Status 200 |
/// | 3 | POST | `/conversations/:id/regenerate` | `{ "message_id": <assistant_msg_id> }` | reply contains "hello 2", version == 2 |
#[tokio::test]
async fn test_regenerate_with_mock_llm() {
    // Ensure test mode is active.
    std::env::set_var("JD_TEST_MODE", "1");

    let state = make_state().await;
    let app = make_app(state.clone());

    // ── Step 1: POST / — send "hello" ────────────────────────────────
    let req = Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/json")
        .body(Body::from(
            serde_json::to_string(&serde_json::json!({
                "message": "hello",
                "model_id": "test-model"
            })).unwrap(),
        ))
        .unwrap();

    let res = app.clone().oneshot(req).await.unwrap();
    let body = json_response::<serde_json::Value>(res).await;

    let reply = body["reply"].as_str().expect("reply should be a string");
    assert_eq!(reply, "mock llm response for user message: hello");

    let conversation_id = body["conversation_id"]
        .as_str()
        .expect("conversation_id should be present")
        .to_string();
    let user_message_id = body["user_message_id"]
        .as_str()
        .expect("user_message_id should be present")
        .to_string();
    let assistant_message_id = body["assistant_message_id"]
        .as_str()
        .expect("assistant_message_id should be present")
        .to_string();

    // ── Step 2: PUT /conversations/:id/messages/:msg_id — edit user message ──
    let req = Request::builder()
        .method("PUT")
        .uri(&format!("/conversations/{}/messages/{}", conversation_id, user_message_id))
        .header("content-type", "application/json")
        .body(Body::from(
            serde_json::to_string(&serde_json::json!({
                "content": "hello 2"
            })).unwrap(),
        ))
        .unwrap();

    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // ── Step 3: POST /conversations/:id/regenerate — regenerate ───────
    let req = Request::builder()
        .method("POST")
        .uri(&format!("/conversations/{}/regenerate", conversation_id))
        .header("content-type", "application/json")
        .body(Body::from(
            serde_json::to_string(&serde_json::json!({
                "message_id": assistant_message_id
            })).unwrap(),
        ))
        .unwrap();

    let res = app.oneshot(req).await.unwrap();
    let body = json_response::<serde_json::Value>(res).await;

    let reply = body["reply"].as_str().expect("reply should be a string");
    assert!(
        reply.contains("hello 2"),
        "regenerated reply should contain edited user message 'hello 2', got: {}",
        reply
    );

    let version = body["version"].as_i64().expect("version should be a number");
    assert_eq!(version, 2, "regenerated message should have version 2");

    let new_assistant_id = body["assistant_message_id"]
        .as_str()
        .expect("assistant_message_id should be present");
    assert_ne!(
        new_assistant_id, assistant_message_id,
        "regenerated message should have a different ID than the original"
    );
}
