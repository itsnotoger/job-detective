//! Tree-derived selected_path_variants flow test.
//!
//! Verifies that selected_path_variants is computed by walking the tree
//! following branch_viewed_child_variant at each branching point.
//!
//! SPEC:
//!   1. Create root conversation → root_user → root_assistant (v1)
//!   2. Branch off root_assistant → alt_a (v2)
//!   3. Branch off root_assistant → alt_b (v3)
//!   4. Verify tree structure is correct (parent, variant, sibling).
//!   5. Simulate navigation to alt_a and verify tree path updates.
//!
//! EXPECTATIONS:
//!   - Tree structure: both branches are siblings of root_assistant (under root_user)
//!   - branch_viewed_child_variant[root_user] = 2 after navigating to alt_a
//!   - Tree path: root_user → alt_a (depth 2, variants [1, 2])

use crate::testkit::{Forest, ForestAssert, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_tree_path_after_branch() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await;

    // Root conversation → two branches
    let forest = forest
        .grow(
            &TreeSpec::new("TreePath Test")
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

    // Simulate navigation to alt_a
    let forest = forest.simulate_navigation("$alt_a").await;

    // Tree path: root_user → alt_a (depth 2)
    let first_conv = forest.trees.keys().next().cloned().expect("no conversations");
    let tree = forest.trees.get(&first_conv).expect("no tree found");

    assert_eq!(
        tree.selected_path_variants.len(),
        2,
        "tree path depth should be 2, got {}",
        tree.selected_path_variants.len()
    );

    let variants: Vec<i64> = tree.selected_path_variants.iter().map(|(_, v)| *v).collect();
    assert_eq!(
        variants,
        vec![1, 2],
        "variant values should be [1,2], got {:?}",
        variants
    );
}
