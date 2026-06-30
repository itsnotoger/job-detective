//! Integration tests for the job-detective backend.
//!
//! These tests hit a **running backend** via HTTP against the **production database**.
//! No in-memory SQLite, no inline schema, no mock LLM — true integration testing.
//!
//! All tests share a single fixed conversation ID (`TEST_CONVERSATION_ID`) that is
//! cleared between runs so each test starts with a clean slate.

use reqwest::Client;
use sqlx::SqlitePool;

// ── Constants ──────────────────────────────────────────────────────────

/// Fixed conversation ID shared by all integration tests.
///
/// Inspect results in `data/job_detective.db` after tests.
const TEST_CONVERSATION_ID: &str = "550e8400-e29b-41d4-a716-446655440000";

// ── Helpers ────────────────────────────────────────────────────────────

/// Read backend URL from `.env` via `dotenvy`.
///
/// Falls back to `http://localhost:3000` if `.env` is unreadable or
/// `BACKEND_PORT` is missing — the backend must be running on that port.
async fn get_backend_url() -> String {
    dotenvy::dotenv().ok();
    let port = std::env::var("BACKEND_PORT").unwrap_or_else(|_| "3000".to_string());
    format!("http://localhost:{}", port)
}

/// Verify the backend is running by hitting the health endpoint.
///
/// Panics with a clear diagnostic message if the backend is unreachable.
async fn check_backend(client: &Client, base_url: &str) {
    let url = format!("{}/", base_url);
    match client.get(&url).send().await {
        Ok(resp) if resp.status().is_success() => {}
        Ok(resp) => {
            let status = resp.status().as_u16();
            let body = resp.text().await.unwrap_or_default();
            panic!(
                "Backend health check failed: status={}, body={}",
                status, body
            );
        }
        Err(e) => {
            panic!(
                "Backend is not running at {}. Start it with `cargo run` in the backend directory. Error: {}",
                url, e
            );
        }
    }
}

/// Create the test conversation in the production database via raw SQL.
///
/// The backend doesn't support creating a conversation with a fixed ID via HTTP,
/// so raw SQL is the simplest approach.
async fn setup_test_conversation(pool: &SqlitePool) {
    sqlx::query!(
        r#"INSERT OR REPLACE INTO conversations (id, title, model_id, base_url, parent_id, selected_path)
           VALUES (?, 'Test Chat', 'test-model', 'http://localhost:1234', NULL, '[]')"#,
        TEST_CONVERSATION_ID,
    )
    .execute(pool)
    .await
    .expect("failed to create test conversation");
}

/// Clear all test data from the production database via raw SQL.
///
/// Deletes all messages for the test conversation and resets `selected_path`.
async fn clear_test_conversation(pool: &SqlitePool) {
    sqlx::query!(
        "DELETE FROM conversation_messages WHERE conversation_id = ?",
        TEST_CONVERSATION_ID
    )
    .execute(pool)
    .await
    .ok();

    sqlx::query!(
        "UPDATE conversations SET selected_path = '[]' WHERE id = ?",
        TEST_CONVERSATION_ID
    )
    .execute(pool)
    .await
    .ok();
}

/// Open a connection to the production database.
///
/// Reads `DATABASE_URL` from `.env`. Panics if the URL is missing or the
/// connection fails — the production DB must exist for these tests.
async fn get_db_pool() -> SqlitePool {
    let database_url = std::env::var("DATABASE_URL").expect(
        "DATABASE_URL must be set in backend/.env for integration tests",
    );
    SqlitePool::connect(&database_url)
        .await
        .expect("failed to connect to production database for integration tests")
}

/// Helper: send a JSON body and return the parsed response.
async fn json_body<T: serde::de::DeserializeOwned>(res: reqwest::Response) -> T {
    let status = res.status();
    let body = res.text().await.expect("failed to read response body");
    if !status.is_success() {
        panic!(
            "Request failed with status {}: body={}",
            status, body
        );
    }
    serde_json::from_str(&body).expect("response body is valid JSON")
}

// ── Test ───────────────────────────────────────────────────────────────

/// Mock LLM is enabled by starting the backend with `PROVIDER_TYPE=mock`.
/// Test workflow: kill backend → restart with PROVIDER_TYPE=mock → run tests → kill → restart normal.

/// Full regenerate flow: send message → edit user message → regenerate.
///
/// | Step | HTTP | Endpoint | Body | Assert |
/// |------|------|----------|------|--------|
/// | 1 | POST | `/` | `{ "conversation_id": "...", "message": "hello", "model_id": "test-model" }` | reply contains "hello", conversation_id == TEST_CONVERSATION_ID |
/// | 2 | PUT | `/conversations/:id/messages/:user_msg_id` | `{ "content": "hello 2" }` | Status 200 |
/// | 3 | POST | `/conversations/:id/regenerate` | `{ "message_id": <assistant_msg_id> }` | reply contains "hello 2", version == 2 |
#[tokio::test]
async fn test_regenerate_flow() {
    let base_url = get_backend_url().await;
    let client = Client::new();
    let pool = get_db_pool().await;

    // Verify backend is running and set up the test conversation.
    check_backend(&client, &base_url).await;
    setup_test_conversation(&pool).await;

    // ── Step 1: POST / — send "hello" ────────────────────────────────
    let chat_req = serde_json::json!({
        "conversation_id": TEST_CONVERSATION_ID,
        "message": "hello",
        "model_id": "test-model"
    });

    let res = client
        .post(format!("{}/", base_url))
        .header("content-type", "application/json")
        .body(chat_req.to_string())
        .send()
        .await
        .expect("POST / failed");

    let body: serde_json::Value = json_body(res).await;

    let reply = body["reply"]
        .as_str()
        .expect("reply should be a string");
    assert!(
        reply.contains("hello"),
        "reply should contain the user message 'hello', got: {}",
        reply
    );

    let conversation_id = body["conversation_id"]
        .as_str()
        .expect("conversation_id should be present")
        .to_string();
    assert_eq!(
        conversation_id, TEST_CONVERSATION_ID,
        "conversation_id should match TEST_CONVERSATION_ID"
    );

    let user_message_id = body["user_message_id"]
        .as_str()
        .expect("user_message_id should be present")
        .to_string();
    let assistant_message_id = body["assistant_message_id"]
        .as_str()
        .expect("assistant_message_id should be present")
        .to_string();

    // ── Step 2: PUT /conversations/:id/messages/:msg_id — edit user message ──
    let edit_req = serde_json::json!({
        "content": "hello 2"
    });

    let res = client
        .put(format!(
            "{}/conversations/{}/messages/{}",
            base_url, conversation_id, user_message_id
        ))
        .header("content-type", "application/json")
        .body(edit_req.to_string())
        .send()
        .await
        .expect("PUT /conversations/:id/messages/:msg_id failed");

    assert!(
        res.status().is_success(),
        "PUT should return success, got: {}",
        res.status()
    );

    // ── Step 3: POST /conversations/:id/regenerate — regenerate ───────
    let regen_req = serde_json::json!({
        "message_id": assistant_message_id
    });

    let res = client
        .post(format!(
            "{}/conversations/{}/regenerate",
            base_url, conversation_id
        ))
        .header("content-type", "application/json")
        .body(regen_req.to_string())
        .send()
        .await
        .expect("POST /conversations/:id/regenerate failed");

    let body: serde_json::Value = json_body(res).await;

    let reply = body["reply"]
        .as_str()
        .expect("reply should be a string");
    assert!(
        reply.contains("hello 2"),
        "regenerated reply should contain edited user message 'hello 2', got: {}",
        reply
    );

    let version = body["version"]
        .as_i64()
        .expect("version should be a number");
    assert_eq!(
        version, 2,
        "regenerated message should have version 2"
    );

    let new_assistant_id = body["assistant_message_id"]
        .as_str()
        .expect("assistant_message_id should be present");
    assert_ne!(
        new_assistant_id, assistant_message_id,
        "regenerated message should have a different ID than the original"
    );

    // ── Cleanup ───────────────────────────────────────────────────────
    clear_test_conversation(&pool).await;
}
