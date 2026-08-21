//! Branch flow test: root message → edit → branch.
//!
//! SPEC (tree structure):
//!   POST /                          { conversation_id, message, model_id }
//!   PUT   /conversations/:id/messages/:msg_id  { content }
//!   POST  /conversations/:id/branch            { message_id }
//!
//!   root_user (v1) — parent: NULL
//!     ├── root_assistant (v1) — parent: root_user
//!     └── root_assistant (v2) — branch(root_assistant) → parent: root_user
//!
//!   Note: branching creates a SIBLING of the target (same parent),
//!   not a child of the target. The new assistant message has
//!   parent_message_id = root_user (the target's parent), not root_assistant.
//!
//! PRECONDITION:
//!   No row in conversations with id = TEST_CONVERSATION_ID.

use crate::testkit::{Forest, ForestAssert, ForestGrow, TreeSpec};

/// Mock LLM is enabled by starting the backend with `PROVIDER_TYPE=mock`.
///
/// Test workflow: kill backend → restart with PROVIDER_TYPE=mock → run tests → kill → restart normal.
#[tokio::test]
async fn test_branch_flow() {
    let spec = TreeSpec::new("Test Chat")
        .root_user("hello")
        .root_assy("mock: hello")
        .edit("$root_user", "hello 2");
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await
        .grow(spec)
        .await;

    forest
        .assert_node_count(2)
        .assert_variant("$root_assistant", 1)
        .assert_reply_contains("$root_assistant", "hello");

    // Capture root_user ID before branching so we can assert the parent invariant.
    let root_user_id = forest.branches[&forest.trees.keys().next().unwrap().clone()]
        .require_id("$root_user");

    forest
        .branch("$root_assistant")
        .await
        .assert_reply("hello 2")
        .assert_variant(2)
        .assert_parent(&root_user_id);
}

