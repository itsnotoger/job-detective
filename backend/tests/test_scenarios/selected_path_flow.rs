//! Positive selected_path test: tree structure and selected_path management.
//!
//! SPEC:
//!   1. Create root conversation → root_user → root_assistant (v1)
//!   2. Branch off root_assistant → alt_a (v2)
//!   3. Branch off root_assistant → alt_b (v2)
//!   4. Verify tree structure is correct (parent, variant, sibling).
//!   5. Simulate navigation to alt_a and verify selected_path updates.
//!
//! EXPECTATIONS:
//!   - Tree structure: both branches are siblings under root_assistant
//!   - selected_path is set by the frontend, not auto-updated by the backend
//!   - After simulate_navigation("$alt_a"), depth = 3

use crate::testkit::{Forest, ForestAssert, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_selected_path_after_branch() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await;

    // Root conversation → two branches
    let forest = forest
        .grow(
            &TreeSpec::new("SelectedPath Test")
                .root_user("hello")
                .root_assy("hi back")
                .branch("$root_assistant", |b| {
                    b.name("alt_a").assy("first branch");
                })
                .branch("$root_assistant", |b| {
                    b.name("alt_b").assy("second branch");
                }),
        )
        .await;

    // Verify tree structure is correct
    forest.assert_parent("$alt_a", "$root_assistant");
    forest.assert_parent("$alt_b", "$root_assistant");
    forest.assert_variant("$root_assistant", 1);
    forest.assert_variant("$alt_a", 2);
    forest.assert_variant("$alt_b", 2);
    forest.assert_sibling_count("$root_assistant", 2);

    // Simulate navigation to alt_a and verify selected_path updates
    let forest = forest.simulate_navigation("$alt_a").await;
    forest.assert_selected_path_depth(3);
}
