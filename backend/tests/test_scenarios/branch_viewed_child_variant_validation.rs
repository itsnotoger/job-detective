//! Tests for `branch_viewed_child_variant` request validation.
//!
//! SPEC:
//!   The frontend sends `branch_viewed_child_variant[parent_id]` in a
//!   chat or branch request, declaring which child it is viewing at each
//!   branching point. The backend validates that the declared view matches
//!   the actual variant of the target among its siblings, walking up the
//!   full path from target to root.
//!
//!   - Declared view != target's actual variant at any ancestor → rejected
//!   - Declared view == target's actual variant at all ancestors → accepted
//!   - No entry in map → accepted (default = 1)
//!
//! IMPORTANT: The validation reads bvcv from the **request body**, not from the DB.
//! The DB is only used to compute what the target's actual variant is.
//!
//! WARNING: Existing test logic may be wrong or test impossible scenarios.
//! The ground truth is the spec above. Compose test scenarios from first principles.
//! For each scenario, verify:
//!   1. The tree structure is constructible via the testkit
//!   2. The navigation state is settable via Forest.branch_viewed_child_variant
//!   3. The request body the testkit will send is the one you intend
//!   4. The validation outcome (accept/reject) follows from the rules above
//! If a test can't satisfy all four, it doesn't exist. Don't force it.

use crate::testkit::{Forest, ForestGrow, TreeSpec};

/// Sending a valid variant (matching the target's actual variant) must succeed.
///
/// Tests two scenarios:
/// 1. Default tree (root_user → root_assistant, no branches), empty bvcv map.
///    Empty map defaults to variant=1, which matches root_assistant's actual variant.
/// 2. Tree with branches (root_assistant v1 + alt_a v2), matching bvcv (root_user → 1).
#[tokio::test]
async fn test_valid_navigation_accepted() {
    // Scenario 1: default tree, empty bvcv (defaults to 1, matches root_assistant v1).
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await
        .grow(
            &TreeSpec::new("Default Tree")
                .root_user("hello")
                .root_assy("hi back"),
        )
        .await;
    let mut forest = forest;
    let result = forest
        .chat("$root_assistant", "valid navigation (default tree)")
        .await;
    assert!(
        result.is_ok(),
        "valid navigation should be accepted: {:?}",
        result
    );
    result.unwrap().assert_reply("valid navigation (default tree)");

    // Scenario 2: tree with branches, matching bvcv.
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await
        .grow(
            &TreeSpec::new("Tree With Branches")
                .root_user("hello")
                .root_assy("hi back")
                .branch("$root_assistant", |b| {
                    b.name("alt_a").assy("alt_a reply");
                }),
        )
        .await;
    let mut forest = forest;
    // Set navigation state to match: root_user → 1 (viewing root_assistant).
    let first_conv = forest.first_conv_id();
    let root_user_id = forest.branches[&first_conv].require_id("$root_user");
    forest
        .branch_viewed_child_variant
        .insert(root_user_id.clone(), 1);
    let result = forest
        .chat("$root_assistant", "valid navigation (with branches)")
        .await;
    assert!(
        result.is_ok(),
        "valid navigation should be accepted: {:?}",
        result
    );
    result.unwrap().assert_reply("valid navigation (with branches)");
}

/// Sending a stale navigation state must be rejected.
///
/// Tree: root_user → root_assistant (v1) + alt_a (v2).
/// Navigation state: root_user → 2 (viewing alt_a).
/// Target: root_assistant (v1).
/// Validation: root_assistant's actual variant is 1, request says 2 → rejected.
#[tokio::test]
async fn test_stale_navigation_rejected() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await
        .grow(
            &TreeSpec::new("Stale Navigation Test")
                .root_user("hello")
                .root_assy("hi back")
                .branch("$root_assistant", |b| {
                    b.name("alt_a").assy("alt_a reply");
                }),
        )
        .await;
    let mut forest = forest;
    let first_conv = forest.first_conv_id();
    let root_user_id = forest.branches[&first_conv].require_id("$root_user");

    // Set stale navigation: root_user says it's viewing variant 2 (alt_a).
    forest
        .branch_viewed_child_variant
        .insert(root_user_id, 2);

    // Target root_assistant (v1), but bvcv says 2 → rejected.
    let result = forest
        .chat("$root_assistant", "stale navigation test")
        .await;

    assert!(
        result.is_err(),
        "stale navigation should be rejected, but request succeeded"
    );

    let error = result.unwrap_err();
    assert!(
        error.to_lowercase().contains("does not match"),
        "error should mention 'does not match', got: {}",
        error
    );
}

/// Sending a valid variant at the sibling boundary must succeed.
///
/// Tree: root_user → root_assistant (v1) + alt_a (v2).
/// Navigation state: root_user → 1 (viewing root_assistant).
/// Target: root_assistant (v1).
/// Validation: root_assistant's actual variant is 1, request says 1 → accepted.
#[tokio::test]
async fn test_matching_navigation_accepted() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await
        .grow(
            &TreeSpec::new("Sibling Boundary Test")
                .root_user("hello")
                .root_assy("hi back")
                .branch("$root_assistant", |b| {
                    b.name("alt_a").assy("alt_a reply");
                }),
        )
        .await;
    let mut forest = forest;
    let first_conv = forest.first_conv_id();
    let root_user_id = forest.branches[&first_conv].require_id("$root_user");

    // Explicitly set navigation state to match: root_user → 1.
    forest
        .branch_viewed_child_variant
        .insert(root_user_id, 1);

    let result = forest
        .chat("$root_assistant", "matching navigation at boundary")
        .await;

    assert!(
        result.is_ok(),
        "matching navigation should be accepted: {:?}",
        result
    );
    result
        .unwrap()
        .assert_reply("matching navigation at boundary");
}

/// Sending an empty bvcv map must succeed when defaults match.
///
/// Tree: root_user → root_assistant (v1) + alt_a (v2).
/// Navigation state: empty map (defaults to 1 for all ancestors).
/// Target: root_assistant (v1).
/// Validation: root_assistant's actual variant is 1, default is 1 → accepted.
#[tokio::test]
async fn test_empty_navigation_map_accepted() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await
        .grow(
            &TreeSpec::new("Empty Map Test")
                .root_user("hello")
                .root_assy("hi back")
                .branch("$root_assistant", |b| {
                    b.name("alt_a").assy("alt_a reply");
                }),
        )
        .await;
    let mut forest = forest;

    // Do not modify branch_viewed_child_variant — use empty map (defaults to 1).
    let result = forest
        .chat("$root_assistant", "empty map test")
        .await;

    assert!(
        result.is_ok(),
        "empty map with matching defaults should be accepted: {:?}",
        result
    );
    result.unwrap().assert_reply("empty map test");
}
