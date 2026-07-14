//! Navigation divergence test: branch_viewed_child_variant vs parent_id mismatch.
//!
//! SPEC:
//!   1. Create root conversation → root_user → root_assistant (v1)
//!   2. Branch off root_assistant → alt_a (v2)
//!   3. Branch off root_assistant → alt_b (v3)
//!   4. Simulate navigation: set branch_viewed_child_variant to point at alt_a
//!   5. Send chat message with parent_id = alt_b (the *intended* parent)
//!
//! The backend should use the request's `parent_id` instead of the navigation
//! state. This test verifies by querying the DB directly —
//! the user message's `parent_message_id` column must equal `alt_b_id`
//! (the parent_id we sent in the request).
//!
//! With the fix (backend respects parent_id):
//!   The new user message gets parent_message_id = alt_b
//!   → test PASSES

use crate::testkit::{Forest, ForestAssert, ForestGrow, TreeSpec};

/// When the user navigates to a non-default sibling and sends a message,
/// the message must go to the node specified by `parent_id` in the request,
/// NOT the stale node from the old linear path state.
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
    // branch_viewed_child_variant[root_user] = 2 (alt_a)
    let mut forest = forest.simulate_navigation("$alt_a").await;

    // Now the user sends a message from the alt_b view (parent_id = alt_b).
    // The backend should use parent_id from the request, not the navigation state.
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
         and falls back to old linear path state instead",
        actual_parent
    );

    // Also verify the reply content matches what we sent.
    result.assert_reply("divergence test message");
}
