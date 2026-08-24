//! Fork Reachability: verify the public fork API validates navigation state
//! (rejecting a forking point off the viewed path) and produces a structurally
//! linear, all-variant-1 clone in a new conversation.
//!
//! SPEC (tree structure):
//!
//!   root_user (no parent — User)
//!     "I'm tracking three applications: a senior SWE role at Google, a staff SWE role at Meta, and a principal SWE role at Apple. Which one should I focus on?"
//!     ├── root_assistant (v1, parent=root_user — Assistant)
//!     │     "Let's look at all three before deciding — the Google role is the strongest cultural fit, but the level of the Apple role is worth more in the long run."
//!     └── google (v2, parent=root_user — Assistant) [branch]
//!           "Start with Google: the senior SWE role fits your distributed-systems background, and that team is actively interviewing this quarter."
//!
//! Both forks are SPEC steps replayed over the public API during grow: the
//! positive `fork("$google", "Fork Clone")` and the negative
//! `expect_fork_rejected("$root_assistant", "does not match child's variant")`
//! (off-path forking point → 400; the rejected attempt leaves no trace, so
//! the final refetch verifies the source is unchanged).
//!
//! After the branch op, the viewed child under root_user is google, so the
//! testkit's tracked bvcv is { root_user → 2 }.

use crate::testkit::{BranchOp, Forest, ForestAssert, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_fork_reachability() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Fork Reachability")
                .root_user("I'm tracking three applications: a senior SWE role at Google, a staff SWE role at Meta, and a principal SWE role at Apple. Which one should I focus on?")
                .root_assy("Let's look at all three before deciding — the Google role is the strongest cultural fit, but the level of the Apple role is worth more in the long run.")
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$google",
                    content: "Start with Google: the senior SWE role fits your distributed-systems background, and that team is actively interviewing this quarter.",
                })
                .fork("$google", "Fork Clone")
                // Negative: tracked bvcv[root_user] = 2 (viewing google);
                // root_assistant is v1 → mismatch → 400.
                .expect_fork_rejected("$root_assistant", "does not match child's variant"),
        )
        .await;

    // Source conversation is untouched: still 3 messages.
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 3, "source tree should be unchanged");

    // ── Clone: linear, all-variant-1, empty bvcv ────────────────────────
    let new_conv = forest
        .name_to_id
        .get("Fork Clone")
        .expect("Fork Clone conversation not found");
    let clone = forest.trees.get(new_conv).expect("forked conversation not registered");
    assert_eq!(clone.message_count(), 2, "clone should have 2 messages");
    assert!(
        clone.branch_viewed_child_variant.is_empty(),
        "clone bvcv should be empty, got {:?}",
        clone.branch_viewed_child_variant
    );
    clone.assert_selected_path(&[1, 1]);
    let mut roots = 0;
    let mut child_links = 0;
    for m in clone.messages.values() {
        if m.parent_message_id.is_none() {
            roots += 1;
        } else {
            child_links += 1;
        }
        assert_eq!(m.variant, 1, "clone message {} should be variant 1", &m.id[..8]);
    }
    assert_eq!(roots, 1, "clone should have exactly one root");
    assert_eq!(child_links, 1, "clone should be a linear chain (one child link)");

    // Source persistence: the fork's bvcv (root_user → 2) is persisted in the
    // source conversation — exactly one sparse entry.
    forest.assert_persisted_bvcv(&[("$root_user", 2)]);
}
