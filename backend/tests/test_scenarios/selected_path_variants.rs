//! selected_path_variants test: verify the new API field format and content.
//!
//! selected_path_variants is derived from the tree by walking from root
//! following branch_viewed_child_variant at each branching point (default=1).
//!
//! SPEC (tree structure):
//!   root_user (v1) — parent: NULL (User)
//!     ├── root_assistant (v1) — parent: root_user (Assistant)
//!     ├── alt_a (v2) — branch(root_assistant) → parent: root_user (Assistant)
//!     │     └── alt_a_user — chat(alt_a) → parent: alt_a (User)
//!     │           ├── alt_a1 (v1) — auto-reply → parent: alt_a_user (Assistant)
//!     │           └── alt_a1_branch (v2) — branch(alt_a1) → parent: alt_a_user (Assistant)
//!     └── alt_b (v3) — branch(root_assistant) → parent: root_user (Assistant)
//!
//! After the final branch("$alt_a1") creates alt_a1_branch (v2), the persisted
//! navigation state (the last edit) is:
//!   branch_viewed_child_variant[root_user]   = 2 (alt_a)
//!   branch_viewed_child_variant[alt_a]       = 1 (alt_a_user)
//!   branch_viewed_child_variant[alt_a_user]  = 2 (alt_a1_branch, the last edit)
//!   Tree path: root_user → alt_a → alt_a_user → alt_a1_branch
//!
//! PRECONDITION: No stale test conversation in DB.

use crate::testkit::{Forest, ForestAssert, ForestGrow, TreeSpec};

/// Comprehensive test for selected_path_variants: format, depth, variants,
/// and ID consistency with the messages map.
#[tokio::test]
async fn test_selected_path_variants() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await;

    // ── Grow main conversation with branches ───────────────────────────

    let forest = forest
        .grow(
            TreeSpec::new("Variants Test")
                .root_user("hello")
                .root_assy("hi back")
                .branch("$root_assistant", |b| {
                    b.name("alt_a").assy("first branch");
                })
                // Re-view root_assistant before branching again (each branch moves the viewed child).
                .switch_sibling("$alt_a", 1)
                .branch("$root_assistant", |b| {
                    b.name("alt_b").assy("second branch");
                })
                // Navigate to alt_a before chatting there.
                .switch_sibling("$alt_b", 2)
                .chat("$alt_a", "tell me more", |c| {
                    c.name_user("alt_a_user").name("alt_a1").take()
                })
                .branch("$alt_a1", |b| {
                    b.name("alt_a1_branch").assy("nested branch");
                }),
        )
        .await;

    // After the final branch("$alt_a1") → alt_a1_branch, the persisted
    // navigation state (the last edit) points alt_a_user at alt_a1_branch (v2)
    // and root_user at alt_a (v2). No navigation is forced here: a fresh GET
    // walks the last-edit path, so the deep path ends at alt_a1_branch — not at
    // alt_a1, which would only be the case if we navigated (and did not edit).

    // ── Assert tree structure ──────────────────────────────────────────

    forest
        .assert_node_count(7)
        .assert_variant("$root_assistant", 1)
        .assert_variant("$alt_a", 2)
        .assert_variant("$alt_a1", 1)
        .assert_variant("$alt_a1_branch", 2);

    // ── Assert selected_path_variants format and content ────────────────

    let first_conv = forest.trees.keys().next().cloned().expect("no conversations");
    let tree = forest.trees.get(&first_conv).expect("no tree found");

    // Depth = 4: tree walk from root following the persisted last-edit bvcv:
    //   root_user → alt_a → alt_a_user → alt_a1_branch
    // (alt_a is v2 among root_user's children; alt_a1_branch is the last edit)
    assert_eq!(
        tree.selected_path_variants.len(),
        4,
        "selected_path_variants depth should be 4, got {}",
        tree.selected_path_variants.len()
    );

    // Variant values: [root_user(v1), alt_a(v2), alt_a_user(v1), alt_a1_branch(v2)]
    let variants: Vec<i64> = tree.selected_path_variants.iter().map(|(_, v)| *v).collect();
    assert_eq!(
        variants,
        vec![1, 2, 1, 2],
        "variant values should be [1,2,1,2] (last edit created alt_a1_branch, v2), got {:?}",
        variants
    );

    // ID consistency: every pair's id must exist in the messages.
    for (id, _variant) in &tree.selected_path_variants {
        assert!(
            tree.messages.contains_key(id),
            "selected_path_variants ID ({}) not found in messages",
            id
        );
    }

    // ── Edge case: single-branch conversation ──────────────────────────

    let forest = forest
        .grow(
            TreeSpec::new("Simple Branch")
                .application_id("simple-branch")
                .root_user("simple test")
                .root_assy("simple reply"),
        )
        .await;

    let simple_conv = forest
        .name_to_id
        .get("Simple Branch")
        .expect("Simple Branch conversation not found");
    let simple_tree = forest.trees.get(simple_conv).expect("no tree for Simple Branch");

    assert_eq!(
        simple_tree.selected_path_variants.len(),
        2,
        "simple conversation selected_path_variants depth should be 2"
    );

    // IDs must exist in messages.
    for (id, _variant) in &simple_tree.selected_path_variants {
        assert!(
            simple_tree.messages.contains_key(id),
            "simple conversation selected_path_variants ID ({}) not found in messages",
            id
        );
    }
}
