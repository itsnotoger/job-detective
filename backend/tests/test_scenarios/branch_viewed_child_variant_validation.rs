//! Tests for `branch_viewed_child_variant` request validation.
//!
//! SPEC:
//!   The frontend sends `branch_viewed_child_variant[parent_id]` in a
//!   chat or branch request, declaring which child it is viewing at each
//!   branching point. The backend validates that each ancestor's declared
//!   bvcv points to a child that is an ancestor of (or is) the target.
//!   This ensures the declared navigation path is consistent with the
//!   target's location in the tree.
//!
//!   - Ancestor's bvcv points to a branch not containing target → rejected
//!   - All ancestors' bvcv point to children on the path to target → accepted
//!   - No entry in map → accepted (default = 1, first child)
//!
//! IMPORTANT: The validation reads bvcv from the **request body**, not from the DB.
//! The DB is used to walk parent chains and find children by variant.
//!
//! IMPORTANT: Tests use the clean DSL — a single `TreeSpec` builder chain
//! with interleaved `switch_sibling` calls. No `let mut forest` mutations
//! between `grow()` and `chat()`.

use crate::testkit::{Forest, ForestGrow, TreeSpec};

/// Sending a valid variant (matching the target's actual variant) must succeed.
///
/// Tests two scenarios:
/// 1. Default tree (root_user → root_assistant, no branches), empty bvcv map.
///    Empty map defaults to variant=1, which matches root_assistant's actual variant.
/// 2. Tree with branches (root_assistant v1 + alt_a v2), navigate to root_assistant
///    via switch_sibling (variant=1), then chat. bvcv says root_user → 1, which
///    points to root_assistant (the target) → accepted.
#[tokio::test]
async fn test_valid_navigation_accepted() {
    // Scenario 1: default tree, empty bvcv (defaults to 1, matches root_assistant v1).
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await
        .grow(
            TreeSpec::new("Default Tree")
                .root_user("hello")
                .root_assy("hi back"),
        )
        .await
        .chat("$root_assistant", "valid navigation (default tree)")
        .await;
    assert!(
        forest.is_ok(),
        "valid navigation should be accepted: {:?}",
        forest
    );
    forest.unwrap().assert_reply("valid navigation (default tree)");

    // Scenario 2: tree with branches, navigate to root_assistant (variant=1) via
    // switch_sibling, then chat. The bvcv says root_user → 1, which points to
    // root_assistant (the target) → accepted.
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await
        .grow(
            TreeSpec::new("Tree With Branches")
                .root_user("hello")
                .root_assy("hi back")
                .branch("$root_assistant", |b| {
                    b.name("alt_a").assy("alt_a reply");
                })
                // Navigate to root_assistant (variant=1): sets bvcv root_user → 1.
                .switch_sibling("$alt_a", 1),
        )
        .await
        .chat("$root_assistant", "valid navigation (with branches)")
        .await;
    assert!(
        forest.is_ok(),
        "valid navigation should be accepted: {:?}",
        forest
    );
    forest.unwrap().assert_reply("valid navigation (with branches)");
}

