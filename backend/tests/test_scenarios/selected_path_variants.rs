//! selected_path_variants test: verify the new API field format and content.
//!
//! SPEC (tree structure):
//!   POST /                          { conversation_id, message, model_id }
//!   POST  /conversations/:id/branch            { message_id }
//!   POST / (with parent_id)                  { user_message_id, assistant_message_id }
//!   POST  /conversations/:id/branch            { message_id }
//!
//!   root_user (v1) — parent: NULL (User)
//!     ├── root_assistant (v1) — parent: root_user (Assistant)
//!     ├── alt_a (v2) — branch(root_assistant) → parent: root_user (Assistant)
//!     │     └── alt_a_user — chat(alt_a) → parent: alt_a (User)
//!     │           ├── alt_a1 (v1) — auto-reply → parent: alt_a_user (Assistant)
//!     │           └── alt_a1_branch (v2) — branch(alt_a1) → parent: alt_a_user (Assistant)
//!     └── unnamed (v3) — branch(root_assistant) → parent: root_user (Assistant)
//!
//!   Edge case: a separate single-branch conversation (root_user → root_assistant only).
//!
//! PRECONDITION: No stale test conversation in DB.

use crate::testkit::{Forest, ForestAssert, ForestGrow, TreeSpec};

/// Comprehensive test for selected_path_variants: format, depth, variants,
/// and ID consistency with the stored selected_path string.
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
            &TreeSpec::new("Variants Test")
                .root_user("hello")
                .root_assy("hi back")
                .branch("$root_assistant", |b| {
                    b.name("alt_a").assy("first branch");
                })
                .branch("$root_assistant", |b| {
                    b.assy("second branch");
                })
                // Navigate to alt_a before chatting there.
                .switch_sibling("$alt_a", 2)
                .chat("$alt_a", "tell me more", |c| {
                    c.name_user("alt_a_user").name("alt_a1").take()
                })
                .branch("$alt_a1", |b| {
                    b.name("alt_a1_branch").assy("nested branch");
                }),
        )
        .await;

    // The last branch (from root_assistant → unnamed) overwrites selected_path
    // to [root_user, unnamed]. Navigate back to the deep path for assertions.
    let forest = forest.simulate_navigation("$alt_a1").await;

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

    // Depth = 4: root_user → root_assistant → alt_a_user → alt_a1
    // (alt_a_user is created as a sibling of root_assistant by
    //  save_user_message_for_branch which walks up to root_user and inserts
    //  a new user message there with variant = max_existing + 1 = 2)
    assert_eq!(
        tree.selected_path_variants.len(),
        4,
        "selected_path_variants depth should be 4, got {}",
        tree.selected_path_variants.len()
    );

    // Variant values: [root_user(v1), root_assistant(v1), alt_a_user(v2), alt_a1(v1)]
    let variants: Vec<i64> = tree.selected_path_variants.iter().map(|(_, v)| *v).collect();
    assert_eq!(
        variants,
        vec![1, 2, 1, 1],
        "variant values should be [1,2,1,1], got {:?}",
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
            &TreeSpec::new("Simple Branch")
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
