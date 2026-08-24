//! Cross-Branch Persistence: verify that branch_viewed_child_variant (bvcv)
//! navigation state persists correctly when navigating across multiple
//! parallel branches, and that the backend's validation catches stale bvcv.
//!
//! SPEC (tree structure):
//!
//!   root_user (no parent — User)
//!     ├── root_assistant (v1, parent=root_user — Assistant)
//!     ├── alt_a (v2, parent=root_user — Assistant)
//!     │     └── alt_a_user (v1, parent=alt_a — User)
//!     │           ├── alt_a1 (v1, parent=alt_a_user — Assistant)
//!     │           └── alt_a2 (v2, parent=alt_a_user — Assistant) [Phase 2 branch]
//!     ├── alt_b (v3, parent=root_user — Assistant)
//!     │     └── alt_b_user (v1, parent=alt_b — User)
//!     │           ├── alt_b1 (v1, parent=alt_b_user — Assistant)
//!     │           └── alt_b2 (v2, parent=alt_b_user — Assistant) [Phase 2 branch]
//!     └── alt_c (v4, parent=root_user — Assistant)
//!           └── alt_c_user (v1, parent=alt_c — User)
//!                 ├── alt_c1 (v1, parent=alt_c_user — Assistant)
//!                 └── alt_c2 (v2, parent=alt_c_user — Assistant) [Phase 2 branch]
//!
//! Branching creates siblings (same parent as target). Chat creates user→assistant pairs.
//! Phase 2 branches from each Phase 1 leaf to create a second variant under each.

use crate::testkit::{BranchOp, ChatOp, Forest, ForestAssert, ForestGrow, TreeSpec};

/// Test that bvcv navigation state persists across multiple branches
/// and that the backend correctly validates accumulated navigation state.
#[tokio::test]
async fn test_cross_branch_persistence() {
    let forest = Forest::fresh().await;

    // ── Build entire tree in a single grow() call ──────────────────────
    // Each grow() creates a new conversation with root messages. All
    // navigation (switch_sibling) and chat operations for this test fit
    // into one spec — the testkit accumulates bvcv state during grow().
    //
    // Phase 2 branches from each Phase 1 leaf to create a second variant.
    // Navigation alternates: switch to a leaf, branch from it, repeat.
    // The visibility gate uses bvcv to determine reachability — each
    // switch_sibling must target a node reachable from current bvcv state.

    let forest = forest
        .grow(
            TreeSpec::new("Cross-Branch Persistence")
                .root_user("Analyze these applications")
                .root_assy("Here are my findings.")
                // Three first-level branches: all siblings under root_user.
                // Each branch moves the viewed child to the new sibling, so re-view
                // root_assistant (as a user would) before branching from it again.
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$alt_a",
                    content: "Candidate 1: Google, senior engineer",
                })
                .switch_sibling("$alt_a", 1)
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$alt_b",
                    content: "Candidate 2: Meta, staff engineer",
                })
                .switch_sibling("$alt_b", 1)
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$alt_c",
                    content: "Candidate 3: Apple, principal engineer",
                })
                // ── Phase 1: Navigate to each branch, chat there ────────
                .switch_sibling("$alt_c", 2)
                .chat(ChatOp {
                    target: "$alt_a",
                    message: "Tell me more about the Google candidate",
                    user: "$alt_a_user",
                    assy: "$alt_a1",
                })
                .switch_sibling("$alt_a", 3)
                .chat(ChatOp {
                    target: "$alt_b",
                    message: "Tell me more about the Meta candidate",
                    user: "$alt_b_user",
                    assy: "$alt_b1",
                })
                .switch_sibling("$alt_b", 4)
                .chat(ChatOp {
                    target: "$alt_c",
                    message: "Tell me more about the Apple candidate",
                    user: "$alt_c_user",
                    assy: "$alt_c1",
                })
                // ── Phase 2: Branch from each Phase 1 leaf ──────────────
                // Navigate to alt_a first (sibling of alt_c on active path),
                // then to alt_a1 (sibling of alt_c1).
                .switch_sibling("$alt_c", 2)
                // re-view of already-viewed sibling — dropped (noop under strict switch_sibling)
                .branch(BranchOp {
                    target: "$alt_a1",
                    assy: "$alt_a2",
                    content: "Comparison of Google to others.",
                })
                // Navigate to alt_c (sibling of alt_a), then to alt_c1.
                .switch_sibling("$alt_a", 4)
                // re-view of already-viewed sibling — dropped (noop under strict switch_sibling)
                .branch(BranchOp {
                    target: "$alt_c1",
                    assy: "$alt_c2",
                    content: "Comparison of Apple to others.",
                })
                // Navigate to alt_b (sibling of alt_c), then to alt_b1.
                .switch_sibling("$alt_c", 3)
                // re-view of already-viewed sibling — dropped (noop under strict switch_sibling)
                .branch(BranchOp {
                    target: "$alt_b1",
                    assy: "$alt_b2",
                    content: "Comparison of Meta to others.",
                }),
        )
        .await;

    // ── Phase 2 assertions ────────────────────────────────────────────────

    // 14 messages: 2 root + 3 branches + 6 from 3 Phase 1 chats (2 each)
    // + 3 Phase 2 branches (alt_a2, alt_c2, alt_b2)
    forest.assert_node_count(14);

    let tree = forest.first_tree();

    // After the final op (branch("$alt_b1") → alt_b2), the viewed child of
    // alt_b_user moves to alt_b2 (v2); root_user still views alt_b (v3) from
    // the last switch_sibling("$alt_c", 3). So the selected path is:
    // root_user(v1) → alt_b(v3) → alt_b_user(v1) → alt_b2(v2).
    // (alt_b and alt_a are siblings under root_user — they can't both appear
    // on one root→leaf path, so the depth is 4, not 5.)
    tree.assert_selected_path(&[1, 3, 1, 2]);

    // Variant numbers.
    forest.assert_variant("$root_assistant", 1);
    forest.assert_variant("$alt_a", 2);
    forest.assert_variant("$alt_b", 3);
    forest.assert_variant("$alt_c", 4);
    forest.assert_variant("$alt_a1", 1);
    forest.assert_variant("$alt_b1", 1);
    forest.assert_variant("$alt_c1", 1);
    forest.assert_variant("$alt_a2", 2);
    forest.assert_variant("$alt_b2", 2);
    forest.assert_variant("$alt_c2", 2);

    // Parent relationships — branching creates siblings (same parent as target).
    forest.assert_parent("$alt_a", "$root_user");
    forest.assert_parent("$alt_b", "$root_user");
    forest.assert_parent("$alt_c", "$root_user");
    forest.assert_parent("$alt_a_user", "$alt_a");
    forest.assert_parent("$alt_b_user", "$alt_b");
    forest.assert_parent("$alt_c_user", "$alt_c");
    forest.assert_parent("$alt_a1", "$alt_a_user");
    forest.assert_parent("$alt_b1", "$alt_b_user");
    forest.assert_parent("$alt_c1", "$alt_c_user");
    forest.assert_parent("$alt_a2", "$alt_a_user");
    forest.assert_parent("$alt_b2", "$alt_b_user");
    forest.assert_parent("$alt_c2", "$alt_c_user");

    // Sibling counts (children of each node).
    forest.assert_sibling_count("$root_user", 4); // root_assistant + alt_a + alt_b + alt_c
    forest.assert_sibling_count("$alt_a_user", 2); // alt_a1 + alt_a2
    forest.assert_sibling_count("$alt_b_user", 2); // alt_b1 + alt_b2
    forest.assert_sibling_count("$alt_c_user", 2); // alt_c1 + alt_c2
    // alt_a1/alt_b1/alt_c1 have no children — alt_a2/b2/c2 are their SIBLINGS
    // (branch() gives the new node the target's parent), not their children.
    forest.assert_sibling_count("$alt_a1", 0);
    forest.assert_sibling_count("$alt_b1", 0);
    forest.assert_sibling_count("$alt_c1", 0);

    // Content assertions — mock provider echoes user message in reply.
    forest.assert_reply_contains("$alt_a1", "Google");
    forest.assert_reply_contains("$alt_b1", "Meta");
    forest.assert_reply_contains("$alt_c1", "Apple");
    forest.assert_reply_contains("$alt_a2", "Google");
    forest.assert_reply_contains("$alt_b2", "Meta");
    forest.assert_reply_contains("$alt_c2", "Apple");

    // ── Persisted bvcv verification ─────────────────────────────────────

    // The persisted sparse map holds exactly the last-EDIT entries:
    // - root_user → 3 (alt_b): the last op touching root_user's children was
    //   the Phase-2 branch from alt_b1 (bvcv payload from the last
    //   switch_sibling("$alt_c", 3)).
    // - alt_a_user / alt_b_user / alt_c_user → 2: each Phase-2 branch
    //   (alt_a2, alt_c2, alt_b2) persisted bvcv[alt_X_user] = 2 as a side
    //   effect of branching from alt_X1.
    // Defaults (alt_a/alt_b/alt_c viewing their v1 children) are absent from
    // the sparse map.
    forest.assert_persisted_bvcv(&[
        ("$root_user", 3),
        ("$alt_a_user", 2),
        ("$alt_b_user", 2),
        ("$alt_c_user", 2),
    ]);
}
