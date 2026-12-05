use crate::testkit::{BranchOp, Forest, ForestAssert, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_fork_reachability() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Fork Reachability")
                .root_user("We're naming the new product line — Atlas or Beacon?")
                .root_assy("Go with Atlas — it scales to a family of products, and the name reads the same in every language you're shipping in.")
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$beacon",
                    tools: vec![],
                })
                .fork("$beacon", "Fork Clone")
                .expect_fork_rejected("$root_assistant", "does not match child's variant"),
        )
        .await;

    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 3, "source tree should be unchanged");

    let new_conv = forest.name_to_id.get("Fork Clone").expect("Fork Clone conversation not found");
    let clone = forest.trees.get(new_conv).expect("forked conversation not registered");
    assert_eq!(clone.message_count(), 2, "clone should have 2 messages");
    assert_eq!(
        clone.title,
        format!("{} (fork)", tree.title),
        "fork clone title must be the source title plus ' (fork)'"
    );
    let clone_parents: std::collections::HashSet<&str> =
        clone.messages.values().filter_map(|m| m.parent_message_id.as_deref()).collect();
    assert_eq!(clone_parents.len(), 1, "a 2-node linear clone has exactly one node with a child");
    for (id, variant) in &clone.branch_viewed_child_variant {
        assert!(clone_parents.contains(id.as_str()), "clone bvcv key {id} is not a clone node with a child");
        assert_eq!(*variant, 1, "clone bvcv[{}] must be 1, got {}", &id[..8], variant);
    }
    assert_eq!(
        clone.branch_viewed_child_variant.len(),
        clone_parents.len(),
        "clone bvcv must carry an entry for every U clone node with ≥1 child, got {:?}",
        clone.branch_viewed_child_variant
    );
    clone.assert_selected_path(&[0, 1]);
    let mut roots = 0;
    let mut child_links = 0;
    for m in clone.messages.values() {
        if m.parent_message_id.is_none() {
            roots += 1;
        } else {
            child_links += 1;
        }
        let expected_variant = if m.parent_message_id.is_none() { 0 } else { 1 };
        assert_eq!(m.variant, expected_variant, "clone message {} should be variant {}", &m.id[..8], expected_variant);
    }
    assert_eq!(roots, 1, "clone should have exactly one root");
    assert_eq!(child_links, 1, "clone should be a linear chain (one child link)");

    forest.assert_persisted_bvcv(&[("$root_user", 2)]);
}
