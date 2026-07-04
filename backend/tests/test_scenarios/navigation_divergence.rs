//! Navigation divergence test: selected_path vs parent_id mismatch.
//!
//! SPEC:
//!   1. Create root conversation → root_user → root_assistant (v1)
//!   2. Branch off root_assistant → alt_a (v2)
//!   3. Branch off root_assistant → alt_b (v2)  (alt_b is the "default" path)
//!   4. Simulate navigation: set selected_path to point at alt_a
//!   5. Send chat message with parent_id = alt_b (the *intended* parent)
//!
//! The backend currently reads `selected_path.last()` instead of the request
//! `parent_id`. This test verifies the bug by querying the DB directly —
//! the user message's `parent_message_id` column must equal `alt_b_id`
//! (the parent_id we sent in the request).
//!
//! With the bug (backend ignores parent_id):
//!   The new user message gets parent_message_id = alt_a (from selected_path)
//!   → test FAILS (message went to wrong parent)
//!
//! With the fix (backend respects parent_id):
//!   The new user message gets parent_message_id = alt_b
//!   → test PASSES

use crate::testkit::{Forest, TreeSpec};

/// When the user navigates to a non-default sibling and sends a message,
/// the message must go to the node specified by `parent_id` in the request,
/// NOT the stale node from the DB's `selected_path`.
#[tokio::test]
async fn test_navigation_divergence() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await;

    // Root conversation → two branches (alt_a and alt_b)
    let forest = forest
        .grow(
            &TreeSpec::new("Divergence Test")
                .root_user("hello")
                .root_assy("hi back")
                .branch("$root_assistant", |b| {
                    b.name("alt_a").assy("alt_a reply");
                })
                .branch("$root_assistant", |b| {
                    b.name("alt_b").assy("alt_b reply");
                }),
        )
        .await;

    // Simulate the user clicking on alt_a in the UI:
    // selected_path becomes [root_user, root_assistant, alt_a]
    let mut forest = forest.simulate_navigation("$alt_a").await;

    // Now the user sends a message from the alt_b view (parent_id = alt_b).
    // The backend currently reads selected_path.last() = alt_a and ignores parent_id.
    //
    // This is a negative test: it expects to FAIL with the current buggy backend.
    // The assertion below will panic when the backend ignores parent_id.
    let first_conv = forest.branches.keys().next().cloned().expect("no conversations");
    let alt_b_id = forest.branches[&first_conv].require_id("$alt_b");

    let result = forest.chat("$alt_b", "divergence test message").await;

    // Verify the backend respected parent_id by querying the DB directly —
    // the backend's ChatResponse does not include parent_id.
    let actual_parent = forest
        .last_user_parent_message_id()
        .await
        .expect("no user message found in DB");

    assert_eq!(
        actual_parent, alt_b_id,
        "user message parent_message_id should be alt_b (the parent_id we \
         sent in the request), but was '{}' — the backend ignores parent_id \
         and uses selected_path.last() instead",
        actual_parent
    );

    // Also verify the reply content matches what we sent.
    assert!(
        result.reply.contains("divergence test message"),
        "LLM reply should reference the input message content"
    );
}
