//! Cross-session restore test (invariant I3 + P1).
//!
//! I3 — Persistence: a fresh session (hard refresh) restores the last-viewed path.
//! P1 — persisted bvcv = last EDIT, not last navigation (the testkit deliberately never calls the frontend-only view endpoint — see the FRONTEND-ONLY SURFACE doc on put_conversation_view in backend/src/handlers/conversations.rs).
//!
//! Why this test exists: bvcv lives in the DB so a user can leave a page and
//! come back later — the last edit-derived navigation state must survive the
//! round trip.
//!
//! SPEC (tree structure):
//!   root_user (v0)
//!     "I'm stuck on the billing refactor — what should I do next?"
//!     ├── root_assistant (v1)
//!     │     "Map the current billing flow first — it'll surface where the refactor actually needs to happen."
//!     ├── draft_spec (v2) — branch(root_assistant)
//!     │     "Or write the target-state spec first — defining where you want to be will unblock the mapping."
//!     └── talk_team (v3) — branch(root_assistant)
//!           "Or loop in the payments team — they'll tell you which parts of the flow you can't touch."
//!
//! Flow:
//!   1. root chat (root_user + root_assistant — see SPEC)
//!   2. branch("$root_assistant") → draft_spec (v2)     [EDIT: persisted bvcv[root_user]=2]
//!   3. switch_sibling("$draft_spec", 1)                 [NAV:  re-view root_assistant — ephemeral]
//!   4. branch("$root_assistant") → talk_team (v3)      [EDIT: persisted bvcv[root_user]=3]  ← last EDIT
//!   5. switch_sibling("$talk_team", 2)                 [NAV:  view draft_spec — EPHEMERAL, never persisted]
//!
//! Divergence under test:
//!   last-EDIT  path = root_user → talk_team   (persisted, what the DB holds)
//!   last-NAV   path = root_user → draft_spec   (ephemeral testkit state, NOT persisted)
//!
//! A hard refresh MUST restore the last-EDIT path: selected_path_variants =
//! [0, 3] (root_user is a U node → v0, talk_team v3) — NOT [0, 2] (which would
//! mean the ephemeral navigation persisted).
//!
//! NOTE on node identity: the mock LLM derives reply text from the last USER
//! message in the (re-)derived input, so a branch's echo reflects the last
//! user text of the re-derived history.

use crate::testkit::{BranchOp, Forest, ForestGrow, Tree, TreeSpec};

#[tokio::test]
async fn test_cross_session_restore() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Cross-Session Restore")
                .root_user("I'm stuck on the billing refactor — what should I do next?")
                .root_assy(
                    "Map the current billing flow first — it'll surface where the refactor actually needs to happen.",
                )
                .branch(BranchOp { target: "$root_assistant", assy: "$draft_spec", tools: vec![] })
                // Re-view root_assistant before branching from it again — each
                // branch moves the viewed child to the new sibling, so without
                // this the second branch would target an off-path node.
                .switch_sibling("$draft_spec", 1)
                .branch(BranchOp { target: "$root_assistant", assy: "$talk_team", tools: vec![] })
                .switch_sibling("$talk_team", 2),
        )
        .await;

    let conv_id = forest.name_to_id.get("Cross-Session Restore").expect("Cross-Session Restore conversation not found");

    let ctx = forest.branches.get(conv_id).cloned().expect("no branch context for the grown conversation");
    let restored = Tree::from_api(&forest.client, &forest.base_url, conv_id, ctx.clone()).await;

    restored.assert_selected_path(&[0, 3]);

    let expected: std::collections::HashMap<String, i64> =
        std::collections::HashMap::from([(ctx.require_id("$root_user"), 3)]);
    assert_eq!(
        &restored.branch_viewed_child_variant, &expected,
        "persisted bvcv should be exactly {{root_user: 3}}, got {:?}",
        restored.branch_viewed_child_variant
    );
}
