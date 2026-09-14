//! Fork Reachability: verify the public fork API validates navigation state
//! (rejecting a forking point off the viewed path) and produces a structurally
//! linear clone (U root at v0, its run head at v1) in a new conversation.
//!
//! SPEC (tree structure):
//!
//!   root_user (no parent — User)
//!     "We're naming the new product line — Atlas or Beacon?"
//!     ├── root_assistant (v1, parent=root_user — Assistant)
//!     │     "Go with Atlas — it scales to a family of products, and the name reads the same in every language you're shipping in."
//!     └── beacon (v2, parent=root_user — Assistant) [branch]
//!           "Beacon is the safer bet — it's short, it's a word people already say, and there are three other Atlas brands in the category."
//!
//! Both forks are SPEC steps replayed over the public API during grow: the
//! positive `fork("$beacon", "Fork Clone")` and the negative
//! `expect_fork_rejected("$root_assistant", "does not match child's variant")`
//! (off-path forking point → 400; the rejected attempt leaves no trace, so
//! the final refetch verifies the source is unchanged).
//!
//! After the branch op, the viewed child under root_user is beacon, so the
//! testkit's tracked bvcv is { root_user → 2 }.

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
                // Negative: tracked bvcv[root_user] = 2 (viewing beacon);
                // root_assistant is v1 → mismatch → 400.
                .expect_fork_rejected("$root_assistant", "does not match child's variant"),
        )
        .await;

    // Source conversation is untouched: still 3 messages.
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 3, "source tree should be unchanged");

    // ── Clone: linear (U root v0, run head v1), dense all-1 bvcv ────────
    let new_conv = forest
        .name_to_id
        .get("Fork Clone")
        .expect("Fork Clone conversation not found");
    let clone = forest.trees.get(new_conv).expect("forked conversation not registered");
    assert_eq!(clone.message_count(), 2, "clone should have 2 messages");
    // The clone's title is the source's title plus the " (fork)" suffix
    // (forking.rs) — pinned via the titles captured from the GET responses.
    assert_eq!(
        clone.title,
        format!("{} (fork)", tree.title),
        "fork clone title must be the source title plus ' (fork)'"
    );
    // The clone's dense bvcv: the clone is a linear chain, so every clone
    // node except the last has exactly one child. Only U clones are keyed
    // (each U clone's single child is its run head at variant 1, so it maps
    // to 1). Checked label-independently against the clone's own parent
    // links — in this 2-node clone the sole clone parent IS the U root, so
    // the distinct parent_message_id set equals the keyed U set.
    let clone_parents: std::collections::HashSet<&str> =
        clone.messages.values().filter_map(|m| m.parent_message_id.as_deref()).collect();
    assert_eq!(clone_parents.len(), 1, "a 2-node linear clone has exactly one node with a child");
    for (id, variant) in &clone.branch_viewed_child_variant {
        assert!(
            clone_parents.contains(id.as_str()),
            "clone bvcv key {id} is not a clone node with a child"
        );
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
        // Two-axis model: the U root is variant 0; its run head (the sole
        // child) is variant 1.
        let expected_variant = if m.parent_message_id.is_none() { 0 } else { 1 };
        assert_eq!(m.variant, expected_variant, "clone message {} should be variant {}", &m.id[..8], expected_variant);
    }
    assert_eq!(roots, 1, "clone should have exactly one root");
    assert_eq!(child_links, 1, "clone should be a linear chain (one child link)");

    // Source persistence: the fork's bvcv (root_user → 2) is persisted in the
    // source conversation — the source tree has exactly one node with ≥1 child
    // (root_user), so the dense map is exactly one entry.
    forest.assert_persisted_bvcv(&[("$root_user", 2)]);
}
