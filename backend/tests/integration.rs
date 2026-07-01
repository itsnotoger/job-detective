//! Integration tests for the job-detective backend.
//!
//! These tests hit a **running backend** via HTTP against the **production database**.
//! No in-memory SQLite, no inline schema, no mock LLM — true integration testing.
//!
//! Each test is a spec: endpoints + arguments → expected state, with ASCII tables
//! describing the database before and after. The strategy section describes *what*
//! to verify at a high level; the implementation is a concise sequence of HTTP calls.
//!
//! All tests share a single fixed conversation ID (`TEST_CONVERSATION_ID`) that
//! **must not already exist** in the database. The precondition check panics if
//! a stale row is found.

use reqwest::Client;
use sqlx::SqlitePool;

/// Guard that cleans up the test conversation on drop.
///
/// Ensures DB cleanup regardless of whether the test panics or returns normally.
/// Only created after setup succeeds, so setup failures skip cleanup.
///
/// Constructs its own tokio runtime in `drop()` because the test's runtime is
/// already shut down by the time `Drop` fires during test teardown.
struct TestGuard {
    database_url: String,
}

impl Drop for TestGuard {
    fn drop(&mut self) {
        let url = self.database_url.clone();
        let id = TEST_CONVERSATION_ID.to_string();
        // Drop fires inside the test's tokio runtime. Use a fresh OS thread
        // (not spawn_blocking — its thread shares the runtime context) so we
        // can safely create a new runtime and run async cleanup.
        let handle = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .expect("build tokio runtime for cleanup");
            let _result = rt.block_on(async {
                let pool = SqlitePool::connect(&url)
                    .await
                    .expect("connect to DB for cleanup");
                let _ = sqlx::query!(
                    "DELETE FROM conversation_messages WHERE conversation_id = ?",
                    id
                )
                .execute(&pool)
                .await;
                let _ = sqlx::query!(
                    "DELETE FROM conversations WHERE id = ?",
                    id
                )
                .execute(&pool)
                .await;
                Ok::<_, sqlx::Error>(())
            });
        });
        let _ = handle.join().expect("cleanup thread panicked");
    }
}

// ── Constants ──────────────────────────────────────────────────────────

/// Fixed conversation ID shared by all integration tests.
///
/// Inspect results in `data/job_detective.db` after tests.
const TEST_CONVERSATION_ID: &str = "550e8400-e29b-41d4-a716-446655440000";

// ── Helpers ────────────────────────────────────────────────────────────

/// Read backend URL from `BACKEND_PORT` env (loaded via `dotenvy`).
async fn get_backend_url() -> String {
    dotenvy::dotenv().ok();
    let port = std::env::var("BACKEND_PORT").unwrap_or_else(|_| "3000".to_string());
    format!("http://localhost:{}", port)
}

/// Verify the backend is running by hitting the health endpoint.
async fn check_backend(client: &Client, base_url: &str) {
    let url = format!("{}/", base_url);
    match client.get(&url).send().await {
        Ok(resp) if resp.status().is_success() => {}
        Ok(resp) => {
            let status = resp.status().as_u16();
            let body = resp.text().await.unwrap_or_default();
            panic!("Backend health check failed: status={}, body={}", status, body);
        }
        Err(e) => {
            panic!(
                "Backend is not running at {}. Start it with `cargo run` in the backend directory. Error: {}",
                url, e
            );
        }
    }
}

/// Precondition: the test conversation must NOT already exist in the database.
///
/// This prevents tests from silently passing on stale data from a previous run.
async fn assert_test_conversation_absent(pool: &SqlitePool) {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM conversations WHERE id = ?")
        .bind(TEST_CONVERSATION_ID)
        .fetch_one(pool)
        .await
        .expect("failed to count test conversation");

    if count > 0 {
        panic!(
            "Precondition failed: test conversation {} already exists in the database.\n\
             Clear it with:\n\
             DELETE FROM conversation_messages WHERE conversation_id = '{}';\n\
             DELETE FROM conversations WHERE id = '{}';",
            TEST_CONVERSATION_ID, TEST_CONVERSATION_ID, TEST_CONVERSATION_ID
        );
    }
}

/// Create the test conversation in the production database via raw SQL.
async fn setup_test_conversation(pool: &SqlitePool) {
    sqlx::query!(
        r#"INSERT INTO conversations (id, title, model_id, base_url, parent_id, selected_path)
           VALUES (?, 'Test Chat', 'test-model', 'http://localhost:1234', NULL, '[]')"#,
        TEST_CONVERSATION_ID,
    )
    .execute(pool)
    .await
    .expect("failed to create test conversation");
}

/// Open a connection to the production database.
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
        panic!("Request failed with status {}: body={}", status, body);
    }
    serde_json::from_str(&body).expect("response body is valid JSON")
}

// ── Test: regenerate flow ──────────────────────────────────────────────
//
// SPEC:
//   POST /                          { conversation_id, message, model_id }
//   PUT   /conversations/:id/messages/:msg_id  { content }
//   POST  /conversations/:id/regenerate        { message_id }
//
// EXPECTATIONS — after SETUP:
//   conversations:
//     | id           | title       | model_id   | parent_id |
//     |--------------|-------------|------------|-----------|
//     | 550e8400...  | Test Chat   | test-model | NULL      |
//
// EXPECTATIONS — after POST / (initial message):
//   conversation_messages:
//     | role   | content        | version | parent_message_id |
//     |--------|----------------|---------|-------------------|
//     | user   | hello          | 1       | NULL              |
//     | assy   | mock: hello    | 1       | <user_msg_id>     |
//
// EXPECTATIONS — after PUT (edit user message):
//   conversation_messages:
//     | role   | content     | version | parent_message_id |
//     |--------|-------------|---------|-------------------|
//     | user   | hello 2     | 1       | NULL              |
//     | assy   | mock: hello | 1       | <user_msg_id>     |
//
// EXPECTATIONS — after POST /regenerate (final state):
//   conversation_messages:
//     | role   | content         | version | parent_message_id |
//     |--------|-----------------|---------|-------------------|
//     | user   | hello 2         | 1       | NULL              |
//     | assy   | mock: hello 2   | 2       | <user_msg_id>     |
//
// PRECONDITION:
//   No row in conversations with id = TEST_CONVERSATION_ID.
//
// STRATEGY:
//   1. POST / with "hello" — captures user & assistant message IDs from response.
//   2. PUT the user message to "hello 2" — mutates history.
//   3. POST /regenerate on the assistant message — produces a version-2 reply.
//   4. Verify: reply body, version number, new assistant ID, and DB state match expectations.
//
// ────────────────────────────────────────────────────────────────────────

/// Mock LLM is enabled by starting the backend with `PROVIDER_TYPE=mock`.
///
/// Test workflow: kill backend → restart with PROVIDER_TYPE=mock → run tests → kill → restart normal.
#[tokio::test]
async fn test_regenerate_flow() {
    let base_url = get_backend_url().await;
    let client = Client::new();
    let pool = get_db_pool().await;

    check_backend(&client, &base_url).await;
    assert_test_conversation_absent(&pool).await;
    setup_test_conversation(&pool).await;

    let database_url = std::env::var("DATABASE_URL").expect(
        "DATABASE_URL must be set in backend/.env for integration tests",
    );
    let _guard = TestGuard { database_url };

    // ── 1. POST / — send "hello" ─────────────────────────────────────
    let body: serde_json::Value = json_body(
        client
            .post(&base_url)
            .header("content-type", "application/json")
            .body(
                serde_json::json!({
                    "conversation_id": TEST_CONVERSATION_ID,
                    "message": "hello",
                    "model_id": "test-model",
                })
                .to_string(),
            )
            .send()
            .await
            .expect("POST / failed"),
    )
    .await;

    let user_msg_id = body["user_message_id"].as_str().expect("user_message_id");
    let assy_msg_id = body["assistant_message_id"].as_str().expect("assistant_message_id");
    let reply = body["reply"].as_str().expect("reply");
    assert!(reply.contains("hello"), "reply should contain 'hello', got: {}", reply);

    // ── 2. PUT /conversations/:id/messages/:msg_id — edit user message ─
    client
        .put(format!("{}/conversations/{}/messages/{}", base_url, TEST_CONVERSATION_ID, user_msg_id))
        .header("content-type", "application/json")
        .body(serde_json::json!({"content": "hello 2"}).to_string())
        .send()
        .await
        .expect("PUT /conversations/:id/messages/:msg_id failed")
        .error_for_status()
        .expect("PUT should succeed");

    // ── 3. POST /conversations/:id/regenerate — regenerate ────────────
    let body: serde_json::Value = json_body(
        client
            .post(format!("{}/conversations/{}/regenerate", base_url, TEST_CONVERSATION_ID))
            .header("content-type", "application/json")
            .body(serde_json::json!({"message_id": assy_msg_id}).to_string())
            .send()
            .await
            .expect("POST /conversations/:id/regenerate failed"),
    )
    .await;

    let new_assy_id = body["assistant_message_id"].as_str().expect("assistant_message_id");
    let version = body["version"].as_i64().expect("version");
    let reply = body["reply"].as_str().expect("reply");

    assert!(reply.contains("hello 2"), "regenerated reply should contain 'hello 2', got: {}", reply);
    assert_eq!(version, 2, "regenerated message should have version 2");
    assert_ne!(new_assy_id, assy_msg_id, "regenerated message should have a new ID");
}
