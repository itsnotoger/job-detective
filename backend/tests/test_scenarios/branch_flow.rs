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

use crate::testkit::{Forest, ForestAssert, ForestGrow, TreeSpec};

/// Mock LLM is enabled by starting the backend with `PROVIDER_TYPE=mock`.
///
/// Test workflow: kill backend → restart with PROVIDER_TYPE=mock → run tests → kill → restart normal.
#[tokio::test]
async fn test_branch_flow() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await
        .grow(&TreeSpec::new("Test Chat")
            .root_user("hello")
            .root_assy("mock: hello")
            .edit("$root_user", "hello 2"))
        .await;

    forest
        .assert_node_count(2)
        .assert_variant("$root_assistant", 1)
        .assert_reply_contains("$root_assistant", "hello");

    forest
        .branch("$root_assistant")
        .await
        .assert_reply("hello 2")
        .assert_variant(2);
}
