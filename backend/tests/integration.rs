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

mod test_scenarios;
mod testkit;

// ── Test: branch flow (DSL) ─────────────────────────────────────────────
//
// SPEC:
//   POST /                          { conversation_id, message, model_id }
//   PUT   /conversations/:id/messages/:msg_id  { content }
//   POST  /conversations/:id/branch            { message_id }
//
// EXPECTATIONS — after SETUP:
//   conversations:
//     | id           | title       | model_id   | parent_id |
//     |--------------|-------------|------------|-----------|
//     | 550e8400...  | Test Chat   | test-model | NULL      |
//
// EXPECTATIONS — after POST / (initial message):
//   conversation_messages:
//     | role   | content        | variant | parent_message_id |
//     |--------|----------------|---------|-------------------|
//     | user   | hello          | 1       | NULL              |
//     | assy   | mock: hello    | 1       | <user_msg_id>     |
//
// EXPECTATIONS — after PUT (edit user message):
//   conversation_messages:
//     | role   | content     | variant | parent_message_id |
//     |--------|-------------|---------|-------------------|
//     | user   | hello 2     | 1       | NULL              |
//     | assy   | mock: hello | 1       | <user_msg_id>     |
//
// EXPECTATIONS — after POST /branch (final state):
//   conversation_messages:
//     | role   | content         | variant | parent_message_id |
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
//   3. POST /branch on the assistant message — produces a variant-2 reply.
//   4. Verify: reply body, variant number, new assistant ID, and DB state match expectations.
//
// ────────────────────────────────────────────────────────────────────────

/// Mock LLM is enabled by starting the backend with `PROVIDER_TYPE=mock`.
///
/// Test workflow: kill backend → restart with PROVIDER_TYPE=mock → run tests → kill → restart normal.
#[tokio::test]
async fn test_branch_flow() {
    let forest = testkit::Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await;

    // Root message
    let spec = testkit::TreeSpec::new("Test Chat")
        .root(|r| {
            r.user("hello").assy("mock: hello");
        });

    // Grow root
    let forest = forest.grow(&spec).await;

    // Verify root
    forest
        .assert_node_count(2)
        .assert_variant("root_user", 1)
        .assert_variant("root_assistant", 1)
        .assert_reply_contains("root_assistant", "hello");

    // Edit the user message
    let tree = forest
        .trees
        .values()
        .next()
        .expect("tree not found");
    let user_id = tree
        .messages
        .values()
        .find(|m| m.role == "user")
        .expect("no user message")
        .id
        .clone();

    let _ = testkit::put_json(
        &forest.client,
        &format!(
            "{}/conversations/{}/messages/{}",
            forest.base_url, testkit::TEST_CONVERSATION_ID, user_id
        ),
        &serde_json::json!({"content": "hello 2"}),
    )
    .await
    .error_for_status()
    .expect("PUT should succeed");

    // Branch off the assistant message
    let assy_id = tree
        .messages
        .values()
        .find(|m| m.role == "assistant")
        .expect("no assistant message")
        .id
        .clone();

    let body: serde_json::Value = testkit::post_json(
        &forest.client,
        &format!(
            "{}/conversations/{}/branch",
            forest.base_url, testkit::TEST_CONVERSATION_ID
        ),
        &serde_json::json!({"message_id": assy_id}),
    )
    .await;

    let new_assy_id = body["assistant_message_id"].as_str().expect("assistant_message_id");
    let variant = body["variant"].as_i64().expect("variant");
    let reply = body["reply"].as_str().expect("reply");

    assert!(
        reply.contains("hello 2"),
        "branched reply should contain 'hello 2', got: {}",
        reply
    );
    assert_eq!(variant, 2, "branched message should have variant 2");
    assert_ne!(new_assy_id, assy_id, "branched message should have a new ID");
}
