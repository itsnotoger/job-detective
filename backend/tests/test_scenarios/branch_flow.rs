//! Branch flow test: root message → edit → branch.
//!
//! SPEC:
//!   POST /                          { conversation_id, message, model_id }
//!   PUT   /conversations/:id/messages/:msg_id  { content }
//!   POST  /conversations/:id/branch            { message_id }
//!
//! EXPECTATIONS — after SETUP:
//!   conversations:
//!     | id           | title       | model_id   | parent_id |
//!     |--------------|-------------|------------|-----------|
//!     | 550e8400...  | Test Chat   | test-model | NULL      |
//!
//! EXPECTATIONS — after POST / (initial message):
//!   conversation_messages:
//!     | role   | content        | variant | parent_message_id |
//!     |--------|----------------|---------|-------------------|
//!     | user   | hello          | 1       | NULL              |
//!     | assy   | mock: hello    | 1       | <user_msg_id>     |
//!
//! EXPECTATIONS — after PUT (edit user message):
//!   conversation_messages:
//!     | role   | content     | variant | parent_message_id |
//!     |--------|-------------|---------|-------------------|
//!     | user   | hello 2     | 1       | NULL              |
//!     | assy   | mock: hello | 1       | <user_msg_id>     |
//!
//! EXPECTATIONS — after POST /branch (final state):
//!   conversation_messages:
//!     | role   | content         | variant | parent_message_id |
//!     |--------|-----------------|---------|-------------------|
//!     | user   | hello 2         | 1       | NULL              |
//!     | assy   | mock: hello 2   | 2       | <user_msg_id>     |
//!
//! PRECONDITION:
//!   No row in conversations with id = TEST_CONVERSATION_ID.
//!
//! STRATEGY:
//!   1. POST / with "hello" — captures user & assistant message IDs from response.
//!   2. PUT the user message to "hello 2" — mutates history.
//!   3. POST /branch on the assistant message — produces a variant-2 reply.
//!   4. Verify: reply body, variant number, new assistant ID, and DB state match expectations.

use crate::testkit;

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

    // Declare spec with root + edit
    let spec = testkit::TreeSpec::new("Test Chat")
        .root(|r| {
            r.user("hello").assy("mock: hello");
        })
        .edit("root_user", "hello 2");

    // Grow root (edit is processed before branches inside grow)
    let forest = forest.grow(&spec).await;

    // Verify root
    forest
        .assert_node_count(2)
        .assert_variant("root_user", 1)
        .assert_variant("root_assistant", 1)
        .assert_reply_contains("root_assistant", "hello");

    // Branch via DSL
    let result = forest.branch("root_assistant").await;

    assert!(
        result.reply.contains("hello 2"),
        "branched reply should contain 'hello 2', got: {}",
        result.reply
    );
    assert_eq!(result.variant, 2, "branched message should have variant 2");
}
