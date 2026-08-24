//! Cross-Branch Persistence: verify that branch_viewed_child_variant (bvcv)
//! navigation state persists correctly when navigating across multiple
//! parallel branches, and that the backend's validation catches stale bvcv.
//!
//! SPEC (tree structure):
//!
//!   root_user (no parent — User)
//!     "I'm tracking three applications: a senior SWE role at Google, a staff SWE role at Meta, and a principal SWE role at Apple. Which one should I focus on?"
//!     ├── root_assistant (v1, parent=root_user — Assistant)
//!     │     "Let's look at all three before deciding — the Google role is the strongest cultural fit, but the level of the Apple role is worth more in the long run."
//!     ├── google (v2, parent=root_user — Assistant)
//!     │     "Start with Google: the senior SWE role fits your distributed-systems background, and that team is actively interviewing this quarter."
//!     │     └── google_why_fit (v1, parent=google — User)
//!     │           "Why does the distributed-systems fit matter so much for the Google role?"
//!     │           ├── google_why_fit_reply (v1, parent=google_why_fit — Assistant)
//!     │           └── google_compare (v2, parent=google_why_fit — Assistant) [Phase 2 branch]
//!     │                 "It's the one fit all three roles share — but Google is the only one hiring for it at your level, which is what makes it the strongest offer."
//!     ├── meta (v3, parent=root_user — Assistant)
//!     │     "Meta is the safer play: the staff SWE role rewards the team-lead experience you've been building, even if the title is a step down from what you want."
//!     │     └── meta_title (v1, parent=meta — User)
//!     │           "What do you mean the Meta title is a step down?"
//!     │           ├── meta_title_reply (v1, parent=meta_title — Assistant)
//!     │           └── meta_title_gap (v2, parent=meta_title — Assistant) [Phase 2 branch]
//!     │                 "Staff at Meta is below the principal you're targeting, but it's the same seniority band — the title gap is the price of the team-lead credibility you'd gain there."
//!     └── apple (v4, parent=root_user — Assistant)
//!           "Apple's principal SWE role is the stretch: it's the hardest to land, but it's the only one that puts you at principal level."
//!           └── apple_hardest (v1, parent=apple — User)
//!                 "Why is the Apple principal role the hardest to land?"
//!                 ├── apple_hardest_reply (v1, parent=apple_hardest — Assistant)
//!                 └── apple_principal_gap (v2, parent=apple_hardest — Assistant) [Phase 2 branch]
//!                       "Because Apple isn't hiring for your current level — the principal bar assumes an org you haven't led yet, so every interview probes that gap."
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
                .root_user("I'm tracking three applications: a senior SWE role at Google, a staff SWE role at Meta, and a principal SWE role at Apple. Which one should I focus on?")
                .root_assy("Let's look at all three before deciding — the Google role is the strongest cultural fit, but the level of the Apple role is worth more in the long run.")
                // Three first-level branches: all siblings under root_user.
                // Each branch moves the viewed child to the new sibling, so re-view
                // root_assistant (as a user would) before branching from it again.
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$google",
                    content: "Start with Google: the senior SWE role fits your distributed-systems background, and that team is actively interviewing this quarter.",
                })
                .switch_sibling("$google", 1)
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$meta",
                    content: "Meta is the safer play: the staff SWE role rewards the team-lead experience you've been building, even if the title is a step down from what you want.",
                })
                .switch_sibling("$meta", 1)
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$apple",
                    content: "Apple's principal SWE role is the stretch: it's the hardest to land, but it's the only one that puts you at principal level.",
                })
                // ── Phase 1: Navigate to each branch, chat there ────────
                .switch_sibling("$apple", 2)
                .chat(ChatOp {
                    target: "$google",
                    message: "Why does the distributed-systems fit matter so much for the Google role?",
                    user: "$google_why_fit",
                    assy: "$google_why_fit_reply",
                })
                .switch_sibling("$google", 3)
                .chat(ChatOp {
                    target: "$meta",
                    message: "What do you mean the Meta title is a step down?",
                    user: "$meta_title",
                    assy: "$meta_title_reply",
                })
                .switch_sibling("$meta", 4)
                .chat(ChatOp {
                    target: "$apple",
                    message: "Why is the Apple principal role the hardest to land?",
                    user: "$apple_hardest",
                    assy: "$apple_hardest_reply",
                })
                // ── Phase 2: Branch from each Phase 1 leaf ──────────────
                // Navigate to google first (sibling of apple on active path),
                // then to google_why_fit_reply (sibling of apple_hardest_reply).
                .switch_sibling("$apple", 2)
                // re-view of already-viewed sibling — dropped (noop under strict switch_sibling)
                .branch(BranchOp {
                    target: "$google_why_fit_reply",
                    assy: "$google_compare",
                    content: "It's the one fit all three roles share — but Google is the only one hiring for it at your level, which is what makes it the strongest offer.",
                })
                // Navigate to apple (sibling of google), then to apple_hardest_reply.
                .switch_sibling("$google", 4)
                // re-view of already-viewed sibling — dropped (noop under strict switch_sibling)
                .branch(BranchOp {
                    target: "$apple_hardest_reply",
                    assy: "$apple_principal_gap",
                    content: "Because Apple isn't hiring for your current level — the principal bar assumes an org you haven't led yet, so every interview probes that gap.",
                })
                // Navigate to meta (sibling of apple), then to meta_title_reply.
                .switch_sibling("$apple", 3)
                // re-view of already-viewed sibling — dropped (noop under strict switch_sibling)
                .branch(BranchOp {
                    target: "$meta_title_reply",
                    assy: "$meta_title_gap",
                    content: "Staff at Meta is below the principal you're targeting, but it's the same seniority band — the title gap is the price of the team-lead credibility you'd gain there.",
                }),
        )
        .await;

    // ── Phase 2 assertions ────────────────────────────────────────────────

    // 14 messages: 2 root + 3 branches + 6 from 3 Phase 1 chats (2 each)
    // + 3 Phase 2 branches (google_compare, apple_principal_gap, meta_title_gap)
    forest.assert_node_count(14);

    let tree = forest.first_tree();

    // After the final op (branch("$meta_title_reply") → meta_title_gap), the viewed child of
    // meta_title moves to meta_title_gap (v2); root_user still views meta (v3) from
    // the last switch_sibling("$apple", 3). So the selected path is:
    // root_user(v1) → meta(v3) → meta_title(v1) → meta_title_gap(v2).
    // (meta and google are siblings under root_user — they can't both appear
    // on one root→leaf path, so the depth is 4, not 5.)
    tree.assert_selected_path(&[1, 3, 1, 2]);

    // Variant numbers.
    forest.assert_variant("$root_assistant", 1);
    forest.assert_variant("$google", 2);
    forest.assert_variant("$meta", 3);
    forest.assert_variant("$apple", 4);
    forest.assert_variant("$google_why_fit_reply", 1);
    forest.assert_variant("$meta_title_reply", 1);
    forest.assert_variant("$apple_hardest_reply", 1);
    forest.assert_variant("$google_compare", 2);
    forest.assert_variant("$meta_title_gap", 2);
    forest.assert_variant("$apple_principal_gap", 2);

    // Parent relationships — branching creates siblings (same parent as target).
    forest.assert_parent("$google", "$root_user");
    forest.assert_parent("$meta", "$root_user");
    forest.assert_parent("$apple", "$root_user");
    forest.assert_parent("$google_why_fit", "$google");
    forest.assert_parent("$meta_title", "$meta");
    forest.assert_parent("$apple_hardest", "$apple");
    forest.assert_parent("$google_why_fit_reply", "$google_why_fit");
    forest.assert_parent("$meta_title_reply", "$meta_title");
    forest.assert_parent("$apple_hardest_reply", "$apple_hardest");
    forest.assert_parent("$google_compare", "$google_why_fit");
    forest.assert_parent("$meta_title_gap", "$meta_title");
    forest.assert_parent("$apple_principal_gap", "$apple_hardest");

    // Sibling counts (children of each node).
    forest.assert_sibling_count("$root_user", 4); // root_assistant + google + meta + apple
    forest.assert_sibling_count("$google_why_fit", 2); // google_why_fit_reply + google_compare
    forest.assert_sibling_count("$meta_title", 2); // meta_title_reply + meta_title_gap
    forest.assert_sibling_count("$apple_hardest", 2); // apple_hardest_reply + apple_principal_gap
    // google_why_fit_reply/meta_title_reply/apple_hardest_reply have no children —
    // google_compare/meta_title_gap/apple_principal_gap are their SIBLINGS
    // (branch() gives the new node the target's parent), not their children.
    forest.assert_sibling_count("$google_why_fit_reply", 0);
    forest.assert_sibling_count("$meta_title_reply", 0);
    forest.assert_sibling_count("$apple_hardest_reply", 0);

    // Content assertions — mock provider echoes user message in reply.
    forest.assert_reply_contains("$google_why_fit_reply", "Google");
    forest.assert_reply_contains("$meta_title_reply", "Meta");
    forest.assert_reply_contains("$apple_hardest_reply", "Apple");
    forest.assert_reply_contains("$google_compare", "Google");
    forest.assert_reply_contains("$meta_title_gap", "Meta");
    forest.assert_reply_contains("$apple_principal_gap", "Apple");

    // ── Persisted bvcv verification ─────────────────────────────────────

    // The persisted sparse map holds exactly the last-EDIT entries:
    // - root_user → 3 (meta): the last op touching root_user's children was
    //   the Phase-2 branch from meta_title_reply (bvcv payload from the last
    //   switch_sibling("$apple", 3)).
    // - google_why_fit / meta_title / apple_hardest → 2: each Phase-2 branch
    //   (google_compare, apple_principal_gap, meta_title_gap) persisted
    //   bvcv[<user message>] = 2 as a side effect of branching from the
    //   Phase-1 reply under it.
    // Defaults (google/meta/apple viewing their v1 children) are absent from
    // the sparse map.
    forest.assert_persisted_bvcv(&[
        ("$root_user", 3),
        ("$google_why_fit", 2),
        ("$meta_title", 2),
        ("$apple_hardest", 2),
    ]);
}
