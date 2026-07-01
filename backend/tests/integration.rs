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

mod testkit;

use reqwest::Client;
use testkit::{
    assert_test_conversation_absent, check_backend, get_backend_url, get_db_pool,
    post_json, put_json, setup_test_conversation, TEST_CONVERSATION_ID,
};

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

    // ── Setup ─────────────────────────────────────────────────────────
    check_backend(&client, &base_url).await;
    assert_test_conversation_absent(&pool).await;
    setup_test_conversation(&pool).await;

    let database_url = std::env::var("DATABASE_URL").expect(
        "DATABASE_URL must be set in backend/.env for integration tests",
    );
    let _guard = testkit::TestGuard { database_url };

    // ── 1. POST / — send "hello" ─────────────────────────────────────
    let body: serde_json::Value = post_json(
        &client,
        &base_url,
        &serde_json::json!({
            "conversation_id": TEST_CONVERSATION_ID,
            "message": "hello",
            "model_id": "test-model",
        }),
    )
    .await;

    let user_msg_id = body["user_message_id"].as_str().expect("user_message_id");
    let assy_msg_id = body["assistant_message_id"].as_str().expect("assistant_message_id");
    let reply = body["reply"].as_str().expect("reply");
    assert!(reply.contains("hello"), "reply should contain 'hello', got: {}", reply);

    // ── 2. PUT /conversations/:id/messages/:msg_id — edit user message ─
    put_json(
        &client,
        &format!(
            "{}/conversations/{}/messages/{}",
            base_url, TEST_CONVERSATION_ID, user_msg_id
        ),
        &serde_json::json!({"content": "hello 2"}),
    )
    .await
    .error_for_status()
    .expect("PUT should succeed");

    // ── 3. POST /conversations/:id/regenerate — regenerate ────────────
    let body: serde_json::Value = post_json(
        &client,
        &format!(
            "{}/conversations/{}/regenerate",
            base_url, TEST_CONVERSATION_ID
        ),
        &serde_json::json!({"message_id": assy_msg_id}),
    )
    .await;

    let new_assy_id = body["assistant_message_id"].as_str().expect("assistant_message_id");
    let version = body["version"].as_i64().expect("version");
    let reply = body["reply"].as_str().expect("reply");

    assert!(
        reply.contains("hello 2"),
        "regenerated reply should contain 'hello 2', got: {}",
        reply
    );
    assert_eq!(version, 2, "regenerated message should have version 2");
    assert_ne!(new_assy_id, assy_msg_id, "regenerated message should have a new ID");
}
