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
//! IMPORTANT: Tests use the clean DSL — a single `TreeSpec` builder chain
//! with interleaved `switch_sibling` calls. No `let mut forest` mutations
//! between `grow()` and `chat()`.

use crate::testkit::{Forest, ForestGrow, TreeSpec, ROOT_USER_LABEL};

/// Sending a valid variant (matching the target's actual variant) must succeed.
///
/// Tests two scenarios:
/// 1. Default tree (root_user → root_assistant, no branches), empty bvcv map.
///    Empty map defaults to variant=1, which matches root_assistant's actual variant.
/// 2. Tree with branches (root_assistant v1 + alt_a v2), navigate to root_assistant
///    via switch_sibling (variant=1), then chat. bvcv says root_assistant → 1, matches.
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
    // switch_sibling, then chat. The forest's bvcv says root_assistant → 1, which matches.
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
                })
                // Navigate to root_assistant (variant=1): sets bvcv root_assistant → 1.
                .switch_sibling("$root_assistant", 1),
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

/// Sending a stale navigation state must be rejected.
///
/// Tree: root_user → root_assistant (v1) + alt_a (v2).
/// Navigate to alt_a (variant=2) via switch_sibling.
/// Then target root_assistant (v1) with a stale bvcv that says root_user → 2.
/// Validation: root_user's bvcv is 2, but root_assistant's actual variant is 1 → rejected.
#[tokio::test]
async fn test_stale_navigation_rejected() {
    use std::collections::HashMap;

    // Build the tree first.
    let mut forest = Forest::new()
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
                })
                // Navigate to alt_a (variant=2).
                .switch_sibling("$alt_a", 2),
        )
        .await;

    // Inject a stale bvcv: root_user's viewed child is 2 (alt_a), but we're
    // chatting to root_assistant (v1). The backend will detect that
    // root_user's bvcv (2) != root_assistant's variant (1).
    let mut stale = HashMap::new();
    let first_conv = forest.first_conv_id();
    let root_user_id = forest.trees[&first_conv].ctx.require_id(ROOT_USER_LABEL);
    stale.insert(root_user_id, 2);
    forest.stale_bvcv = Some(stale);

    // Target root_assistant (v1), with stale bvcv saying root_user → 2 → rejected.
    let forest = forest.chat("$root_assistant", "stale navigation test").await;

    assert!(
        forest.is_err(),
        "stale navigation should be rejected, but request succeeded"
    );

    let error = forest.unwrap_err();
    assert!(
        error.to_lowercase().contains("does not match"),
        "error should mention 'does not match', got: {}",
        error
    );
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
        .await
        // Do not modify branch_viewed_child_variant — use empty map (defaults to 1).
        .chat("$root_assistant", "empty map test")
        .await;

    assert!(
        forest.is_ok(),
        "empty map with matching defaults should be accepted: {:?}",
        forest
    );
    forest.unwrap().assert_reply("empty map test");
}
