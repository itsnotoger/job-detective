//! Cross-Branch Persistence: verify that branch_viewed_child_variant (bvcv)
//! navigation state persists correctly when navigating across multiple
//! parallel branches, and that the backend's validation catches stale bvcv.
//!
//! SPEC (tree structure):
//!
//!   root_user (no parent — User)
//!     "We've got two weeks off in June — where should we go?"
//!     ├── root_assistant (v1, parent=root_user — Assistant)
//!     │     "It comes down to what the trip is for — a new country, a slow pace, or the food."
//!     ├── japan (v2, parent=root_user — Assistant)
//!     │     "Japan if you want a new country — two weeks is just enough to do the Tokyo–Kyoto–Osaka loop without rushing."
//!     │     └── japan_why (v0, parent=japan — User)
//!     │           "Why is two weeks enough for that loop?"
//!     │           ├── japan_why_reply (v1, parent=japan_why — Assistant)
//!     │           └── japan_shinkansen (v2, parent=japan_why — Assistant) [Phase 2 branch]
//!     │                 "Because the Shinkansen compresses the distances — Tokyo to Kyoto is two hours, so a week on each end works without a wasted transit day."
//!     ├── portugal (v3, parent=root_user — Assistant)
//!     │     "Portugal if you want a slow pace — the Algarve and the Douro valley trade big-city density for coastline and wine country."
//!     │     └── portugal_pace (v0, parent=portugal — User)
//!     │           "What does a slow pace mean there, practically?"
//!     │           ├── portugal_pace_reply (v1, parent=portugal_pace — Assistant)
//!     │           └── portugal_stay (v2, parent=portugal_pace — Assistant) [Phase 2 branch]
//!     │                 "It means staying in one region per stretch — a week in the Algarve, a week in the Douro — so the trip is places, not airports."
//!     └── mexico (v4, parent=root_user — Assistant)
//!           "Mexico if it's about the food — Oaxaca and the Yucatán are a month of eating you'll talk about for a year."
//!           └── mexico_first (v0, parent=mexico — User)
//!                 "Which city first, Oaxaca or the Yucatán?"
//!                 ├── mexico_first_reply (v1, parent=mexico_first — Assistant)
//!                 └── mexico_oaxaca (v2, parent=mexico_first — Assistant) [Phase 2 branch]
//!                       "Oaxaca first — the markets set the baseline, and the Yucatán's seafood reads as an upgrade after that."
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
                .root_user("We've got two weeks off in June — where should we go?")
                .root_assy("It comes down to what the trip is for — a new country, a slow pace, or the food.")
                // Three first-level branches: all siblings under root_user.
                // Each branch moves the viewed child to the new sibling, so re-view
                // root_assistant (as a user would) before branching from it again.
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$japan",
                    tools: vec![],
                })
                .switch_sibling("$japan", 1)
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$portugal",
                    tools: vec![],
                })
                .switch_sibling("$portugal", 1)
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$mexico",
                    tools: vec![],
                })
                // ── Phase 1: Navigate to each branch, chat there ────────
                .switch_sibling("$mexico", 2)
                .chat(ChatOp {
                    target: "$japan",
                    message: "Why is two weeks enough for that loop?",
                    user: "$japan_why",
                    assy: "$japan_why_reply",
                    tools: Vec::new(),
                })
                .switch_sibling("$japan", 3)
                .chat(ChatOp {
                    target: "$portugal",
                    message: "What does a slow pace mean there, practically?",
                    user: "$portugal_pace",
                    assy: "$portugal_pace_reply",
                    tools: Vec::new(),
                })
                .switch_sibling("$portugal", 4)
                .chat(ChatOp {
                    target: "$mexico",
                    message: "Which city first, Oaxaca or the Yucatán?",
                    user: "$mexico_first",
                    assy: "$mexico_first_reply",
                    tools: Vec::new(),
                })
                // ── Phase 2: Branch from each Phase 1 leaf ──────────────
                // Navigate to japan first (sibling of mexico on active path),
                // then to japan_why_reply (sibling of mexico_first_reply).
                .switch_sibling("$mexico", 2)
                // Moves the viewed child of root_user from mexico to japan,
                // putting japan_why_reply on the visible path for the branch below.
                .branch(BranchOp {
                    target: "$japan_why_reply",
                    assy: "$japan_shinkansen",
                    tools: vec![],
                })
                // Navigate to mexico (sibling of japan), then to mexico_first_reply.
                .switch_sibling("$japan", 4)
                // Moves the viewed child of root_user from japan to mexico,
                // putting mexico_first_reply on the visible path for the branch below.
                .branch(BranchOp {
                    target: "$mexico_first_reply",
                    assy: "$mexico_oaxaca",
                    tools: vec![],
                })
                // Navigate to portugal (sibling of mexico), then to portugal_pace_reply.
                .switch_sibling("$mexico", 3)
                // Moves the viewed child of root_user from mexico to portugal,
                // putting portugal_pace_reply on the visible path for the branch below.
                .branch(BranchOp {
                    target: "$portugal_pace_reply",
                    assy: "$portugal_stay",
                    tools: vec![],
                }),
        )
        .await;

    // ── Phase 2 assertions ────────────────────────────────────────────────

    // 14 messages: 2 root + 3 branches + 6 from 3 Phase 1 chats (2 each)
    // + 3 Phase 2 branches (japan_shinkansen, mexico_oaxaca, portugal_stay)
    forest.assert_node_count(14);

    let tree = forest.first_tree();

    // After the final op (branch("$portugal_pace_reply") → portugal_stay), the viewed child of
    // portugal_pace moves to portugal_stay (v2); root_user still views portugal (v3) from
    // the last switch_sibling("$mexico", 3). So the selected path is:
    // root_user(v0) → portugal(v3) → portugal_pace(v0) → portugal_stay(v2).
    // (U nodes contribute their own variant 0; run heads contribute 1..M.)
    // (portugal and japan are siblings under root_user — they can't both appear
    // on one root→leaf path, so the depth is 4, not 5.)
    tree.assert_selected_path(&[0, 3, 0, 2]);

    // Variant numbers.
    forest.assert_variant("$root_assistant", 1);
    forest.assert_variant("$japan", 2);
    forest.assert_variant("$portugal", 3);
    forest.assert_variant("$mexico", 4);
    forest.assert_variant("$japan_why_reply", 1);
    forest.assert_variant("$portugal_pace_reply", 1);
    forest.assert_variant("$mexico_first_reply", 1);
    forest.assert_variant("$japan_shinkansen", 2);
    forest.assert_variant("$portugal_stay", 2);
    forest.assert_variant("$mexico_oaxaca", 2);

    // Parent relationships — branching creates siblings (same parent as target).
    forest.assert_parent("$japan", "$root_user");
    forest.assert_parent("$portugal", "$root_user");
    forest.assert_parent("$mexico", "$root_user");
    forest.assert_parent("$japan_why", "$japan");
    forest.assert_parent("$portugal_pace", "$portugal");
    forest.assert_parent("$mexico_first", "$mexico");
    forest.assert_parent("$japan_why_reply", "$japan_why");
    forest.assert_parent("$portugal_pace_reply", "$portugal_pace");
    forest.assert_parent("$mexico_first_reply", "$mexico_first");
    forest.assert_parent("$japan_shinkansen", "$japan_why");
    forest.assert_parent("$portugal_stay", "$portugal_pace");
    forest.assert_parent("$mexico_oaxaca", "$mexico_first");

    // Child counts.
    forest.assert_child_count("$root_user", 4); // root_assistant + japan + portugal + mexico
    forest.assert_child_count("$japan_why", 2); // japan_why_reply + japan_shinkansen
    forest.assert_child_count("$portugal_pace", 2); // portugal_pace_reply + portugal_stay
    forest.assert_child_count("$mexico_first", 2); // mexico_first_reply + mexico_oaxaca
    // japan_why_reply/portugal_pace_reply/mexico_first_reply have no children —
    // japan_shinkansen/portugal_stay/mexico_oaxaca are their SIBLINGS
    // (branch() gives the new node the target's parent), not their children.
    forest.assert_child_count("$japan_why_reply", 0);
    forest.assert_child_count("$portugal_pace_reply", 0);
    forest.assert_child_count("$mexico_first_reply", 0);

    // Content assertions. The mock provider echoes the re-derived run's last
    // user text; when the input path carries a trailing assistant it appends
    // a `[context:]` suffix naming that assistant. Every node here sits under
    // a first-level branch (japan / portugal / mexico), so every reply carries
    // the suffix, and the inner assistant text is that first-level branch's
    // own echo of root_user. The two Phase-2 branches are pinned to the EXACT
    // full composition — the re-derivation is the point being tested; the
    // Oaxaca pair is checked by substring only (unchanged).
    forest.assert_reply_contains("$japan_why_reply", "two weeks");
    forest.assert_reply_contains("$portugal_pace_reply", "slow pace");
    forest.assert_reply_contains("$mexico_first_reply", "Oaxaca");
    forest.assert_reply_eq(
        "$japan_shinkansen",
        "mock llm response for user message: Why is two weeks enough for that loop? [context: mock llm response for user message: We've got two weeks off in June — where should we go?]",
    );
    forest.assert_reply_eq(
        "$portugal_stay",
        "mock llm response for user message: What does a slow pace mean there, practically? [context: mock llm response for user message: We've got two weeks off in June — where should we go?]",
    );
    forest.assert_reply_contains("$mexico_oaxaca", "Oaxaca");

    // ── Persisted bvcv verification ─────────────────────────────────────

    // The persisted dense map holds exactly the last-EDIT entries — every U
    // node (role=user) with ≥1 child, including the =1 entries:
    // - root_user → 3 (portugal): the last op touching root_user's children was
    //   the Phase-2 branch from portugal_pace_reply (bvcv payload from the last
    //   switch_sibling("$mexico", 3)).
    // - japan_why / portugal_pace / mexico_first → 2: each Phase-2 branch
    //   (japan_shinkansen, mexico_oaxaca, portugal_stay) persisted
    //   bvcv[<user message>] = 2 as a side effect of branching from the
    //   Phase-1 reply under it.
    // (japan / portugal / mexico are assistant run heads — never bvcv keys;
    // their viewed child is not persisted, only U nodes carry entries.)
    forest.assert_persisted_bvcv(&[
        ("$root_user", 3),
        ("$japan_why", 2),
        ("$portugal_pace", 2),
        ("$mexico_first", 2),
    ]);
}
