//! Tests for `branch_viewed_child_variant` request validation.
//!
//! SPEC:
//!   When the frontend sends `branch_viewed_child_variant[parent_id]` in a
//!   chat or branch request, the backend validates that the declared view
//!   matches the actual variant of the target among its siblings.
//!
//!   - Declared view != target's actual variant → rejected (user navigated away)
//!   - Declared view == target's actual variant → accepted
//!   - No entry in map → accepted (no view to validate)
//!   - No parent_id → accepted (no siblings to validate against)

use crate::testkit::{Forest, ForestAssert, ForestGrow, TreeSpec};

/// Sending a valid variant (matching the target's actual variant) must succeed.
///
/// Tree: root_user → root_assistant with 2 branches + 1 leaf_child.
/// root_assistant's children: leaf_target (variant=1).
/// Target: leaf_target (variant=1). variant_key = root_assistant's ID.
/// Send variant=1 under root_assistant's ID (matches).
#[tokio::test]
async fn test_valid_variant_matching_target() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await;

    let forest = forest
        .grow(
            &TreeSpec::new("Valid Variant Test")
                .root_user("hello")
                .root_assy("hi back")
                .branch("$root_assistant", |b| {
                    b.name("alt_a").assy("alt_a reply");
                })
                .branch("$root_assistant", |b| {
                    b.name("alt_b").assy("alt_b reply");
                })
                .leaf_child("$root_assistant", "leaf_target"),
        )
        .await;

    let mut forest = forest;
    let first_conv = forest.branches.keys().next().cloned().expect("no conversations");
    let root_assistant_id = forest.branches[&first_conv].require_id("$root_assistant");
    let leaf_id = forest.branches[&first_conv].require_id("$leaf_target");

    // leaf_target has variant=1 among root_assistant's children (first child).
    // Send variant=1 (matches) — should be accepted.
    let result = forest
        .chat_with_variant("$leaf_target", "valid variant test", &[(&root_assistant_id, 1i64)])
        .await;

    if result.is_err() {
        eprintln!("ERROR: chat_with_variant failed: {}", result.as_ref().unwrap_err());
    }
    assert!(result.is_ok(), "variant matching target should be accepted");

    // Verify the message was attached to leaf_target (the chat target).
    let actual_parent = forest
        .last_user_parent_message_id()
        .await
        .expect("no user message found in DB");
    assert_eq!(
        actual_parent, leaf_id,
        "user message should be attached to $leaf_target (the chat target)",
    );

    result.unwrap().assert_reply("valid variant test");
}

/// Sending a variant that doesn't match the target's actual variant must be rejected.
///
/// Tree: root_user → root_assistant with 2 branches.
/// root_user's children: root_assistant (v1), alt_a (v2), alt_b (v3).
/// Target: alt_a (variant=2). Send variant=0 (doesn't match).
#[tokio::test]
async fn test_variant_zero_rejected() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await;

    let forest = forest
        .grow(
            &TreeSpec::new("Zero Variant Test")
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

    let mut forest = forest;
    let first_conv = forest.branches.keys().next().cloned().expect("no conversations");
    let root_user_id = forest.branches[&first_conv].require_id("$root_user");

    // alt_a has variant=2 among root_user's children.
    // variant_key = root_user's ID (alt_a's parent).
    // Send variant=0 (doesn't match) — should be rejected.
    let resp = forest
        .chat_with_variant("$alt_a", "zero variant test", &[(&root_user_id, 0i64)])
        .await;

    assert!(
        resp.is_err(),
        "variant != target's actual variant should be rejected, but request succeeded",
    );

    let status = resp.unwrap_err();
    assert!(
        status.to_lowercase().contains("does not match"),
        "error should mention 'does not match', got: {}",
        status,
    );
}

/// Sending a variant that doesn't match the target's actual variant must be rejected.
///
/// Tree: root_user → root_assistant with 2 branches.
/// root_user's children: root_assistant (v1), alt_a (v2), alt_b (v3).
/// Target: alt_a (variant=2). Send variant=4 (doesn't match).
#[tokio::test]
async fn test_variant_mismatch_rejected() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await;

    let forest = forest
        .grow(
            &TreeSpec::new("Mismatch Test")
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

    let mut forest = forest;
    let first_conv = forest.branches.keys().next().cloned().expect("no conversations");
    let root_user_id = forest.branches[&first_conv].require_id("$root_user");

    // alt_a has variant=2 among root_user's children.
    // variant_key = root_user's ID (alt_a's parent).
    // Send variant=4 (doesn't match) — should be rejected.
    let resp = forest
        .chat_with_variant("$alt_a", "mismatch test", &[(&root_user_id, 4i64)])
        .await;

    assert!(
        resp.is_err(),
        "variant != target's actual variant should be rejected, but request succeeded",
    );

    let status = resp.unwrap_err();
    assert!(
        status.to_lowercase().contains("does not match"),
        "error should mention 'does not match', got: {}",
        status,
    );
}

/// Sending a variant matching the target's actual variant must succeed even
/// when the target is at the upper boundary of siblings.
///
/// Tree: root_user → root_assistant with 2 branches + 1 leaf_child.
/// root_assistant's children: leaf_target (variant=1).
/// Target: leaf_target (variant=1). Send variant=1 (matches).
#[tokio::test]
async fn test_variant_equals_sibling_count_accepted() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await;

    let forest = forest
        .grow(
            &TreeSpec::new("Sibling Count Test")
                .root_user("hello")
                .root_assy("hi back")
                .branch("$root_assistant", |b| {
                    b.name("alt_a").assy("alt_a reply");
                })
                .branch("$root_assistant", |b| {
                    b.name("alt_b").assy("alt_b reply");
                })
                .leaf_child("$root_assistant", "leaf_target"),
        )
        .await;

    let mut forest = forest;
    let first_conv = forest.branches.keys().next().cloned().expect("no conversations");
    let root_assistant_id = forest.branches[&first_conv].require_id("$root_assistant");
    let leaf_id = forest.branches[&first_conv].require_id("$leaf_target");

    // leaf_target has variant=1 among root_assistant's children (first child).
    // Send variant=1 (matches) — should be accepted.
    let result = forest
        .chat_with_variant("$leaf_target", "sibling count test", &[(&root_assistant_id, 1i64)])
        .await;

    assert!(
        result.is_ok(),
        "variant matching target should be accepted",
    );

    // Verify the message was attached to leaf_target (the chat target).
    let actual_parent = forest
        .last_user_parent_message_id()
        .await
        .expect("no user message found in DB");
    assert_eq!(
        actual_parent, leaf_id,
        "user message should be attached to $leaf_target (the chat target)",
    );
}

/// Sending no branch_viewed_child_variant (empty map) must succeed.
///
/// When the frontend has not navigated away from default, it sends an empty map.
/// This should be accepted without validation.
#[tokio::test]
async fn test_empty_variant_map_accepted() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await;

    let forest = forest
        .grow(
            &TreeSpec::new("Empty Map Test")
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

    let mut forest = forest;
    // Chat to alt_a (a leaf) — should succeed.
    let result = forest.chat("$alt_a", "default view test").await;

    result.assert_reply("default view test");
}

/// Sending branch_viewed_child_variant for a node whose parent has only
/// the default child must succeed when the declared view matches.
///
/// Tree: root_user → root_assistant (no branches, only 1 child).
/// root_assistant has variant=1 among root_user's children.
/// Send variant=1 (matches) — should be accepted.
#[tokio::test]
async fn test_variant_match_accepted() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await;

    let forest = forest
        .grow(
            &TreeSpec::new("Variant Match Test")
                .root_user("hello")
                .root_assy("hi back"),
        )
        .await;

    let first_conv = forest.branches.keys().next().cloned().expect("no conversations");
    let root_user_id = forest.branches[&first_conv].require_id("$root_user");

    // root_assistant has variant=1 among root_user's children.
    // Send variant=1 (matches) — should be accepted.
    let mut forest = forest;
    let result = forest
        .chat_with_variant("$root_assistant", "variant match test", &[(&root_user_id, 1i64)])
        .await;

    assert!(
        result.is_ok(),
        "variant matching target should be accepted",
    );
}
