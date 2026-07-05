//! Positive selected_path test: tree structure and selected_path management.
//!
//! SPEC:
//!   1. Create root conversation → root_user → root_assistant (v1)
//!   2. Branch off root_assistant → alt_a (v2)
//!   3. Branch off root_assistant → alt_b (v3)
//!   4. Verify tree structure is correct (parent, variant, sibling).
//!   5. Simulate navigation to alt_a and verify selected_path updates.
//!
//! EXPECTATIONS:
//!   - Tree structure: both branches are siblings of root_assistant (under root_user)
//!   - selected_path is set by the frontend, not auto-updated by the backend
//!   - After simulate_navigation("$alt_a"), depth = 2 (root_user → alt_a)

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

    // Verify tree structure is correct — branching creates siblings of the target
    forest.assert_parent("$alt_a", "$root_user");
    forest.assert_parent("$alt_b", "$root_user");
    forest.assert_variant("$root_assistant", 1);
    forest.assert_variant("$alt_a", 2);
    forest.assert_variant("$alt_b", 3);
    // After the parent fix, branches are siblings of root_assistant, not its children.
    forest.assert_sibling_count("$root_assistant", 0);

    // Simulate navigation to alt_a and verify selected_path updates
    // After the parent fix, alt_a's parent is root_user, so path = [root_user, alt_a] (depth 2)
    let forest = forest.simulate_navigation("$alt_a").await;
    forest.assert_selected_path_depth(2);
}
