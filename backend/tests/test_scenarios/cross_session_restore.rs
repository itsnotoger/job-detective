//! Cross-session restore test (invariant I3 + P1).
//!
//! I3 — Persistence: a fresh session (hard refresh) restores the last-viewed path.
//! P1 — persisted bvcv = last EDIT, not last navigation (no navigate endpoint exists).
//!
//! This is the single biggest coverage gap the audit named: every other test
//! reads the tree through the `grow()` flow, but the whole reason bvcv lives in
//! the DB is that a user can leave a page and come back later, and the last
//! *edit*-derived navigation state must survive that round trip.
//!
//! SPEC (tree structure):
//!   root_user (v1)
//!     ├── root_assistant (v1)
//!     ├── alt_a (v2) — branch(root_assistant)
//!     └── alt_b (v3) — branch(root_assistant)
//!
//! Flow:
//!   1. root_user("hello") + root_assy("hi back")
//!   2. branch("$root_assistant") → alt_a (v2)     [EDIT: persisted bvcv[root_user]=2]
//!   3. switch_sibling("$alt_a", 1)                 [NAV:  re-view root_assistant — ephemeral]
//!   4. branch("$root_assistant") → alt_b (v3)      [EDIT: persisted bvcv[root_user]=3]  ← last EDIT
//!   5. switch_sibling("$alt_b", 2)                 [NAV:  view alt_a — EPHEMERAL, never persisted]
//!
//! Divergence under test:
//!   last-EDIT  path = root_user → alt_b   (persisted, what the DB holds)
//!   last-NAV   path = root_user → alt_a   (ephemeral testkit state, NOT persisted)
//!
//! A hard refresh (fresh `Tree::from_api` GET of the SAME conversation by ID,
//! in a fresh `Tree` with no carried-over testkit navigation state) MUST restore
//! the last-EDIT path, i.e. selected_path_variants = [1, 3] (root_user v1,
//! alt_b v3) — NOT [1, 2] (which would mean the ephemeral navigation persisted).
//!
//! NOTE on node identity: the mock LLM derives reply text from the last USER
//! message, so sibling assistant messages are NOT distinguished by content.
//! Nodes are keyed by their ctx label→ID mapping and variant number (unique
//! per parent), which is how the rest of the testkit identifies them too.

use crate::testkit::{BranchOp, Forest, ForestGrow, Tree, TreeSpec};

#[tokio::test]
async fn test_cross_session_restore() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Cross-Session Restore")
                .root_user("hello")
                .root_assy("hi back")
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$alt_a",
                    content: "branch A reply",
                })
                // Re-view root_assistant before branching from it again — each
                // branch moves the viewed child to the new sibling, so without
                // this the second branch would target an off-path node.
                .switch_sibling("$alt_a", 1)
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$alt_b",
                    content: "branch B reply",
                })
                // Ephemeral navigation: view alt_a. This updates only the
                // testkit's in-memory bvcv — per P1 there is no navigate
                // endpoint, so it is NEVER written to the DB.
                .switch_sibling("$alt_b", 2),
        )
        .await;

    let conv_id = forest
        .name_to_id
        .get("Cross-Session Restore")
        .expect("Cross-Session Restore conversation not found");

    // ── Hard refresh ──────────────────────────────────────────────────
    //
    // Simulate a user reloading the page: a fresh `Tree::from_api` GET of the
    // SAME conversation by ID, with NO testkit navigation state carried over.
    // This mirrors the real frontend's hard-refresh behavior and is the
    // faithful public-API surface (GET /conversations/:id), not a shortcut.
    let ctx = forest
        .branches
        .get(conv_id)
        .cloned()
        .expect("no branch context for the grown conversation");
    let restored = Tree::from_api(&forest.client, &forest.base_url, conv_id, ctx.clone()).await;

    // The restored path must be the last-EDIT path: root_user → alt_b (v3).
    // If the ephemeral step-5 navigation had been persisted this would be [1, 2].
    restored.assert_selected_path(&[1, 3]);

    // The persisted sparse bvcv holds exactly the last-EDIT entry
    // (root_user → 3): alt_a/alt_b are leaves, so there are no other
    // non-default entries.
    let expected: std::collections::HashMap<String, i64> =
        std::collections::HashMap::from([(ctx.require_id("$root_user"), 3)]);
    assert_eq!(
        &restored.branch_viewed_child_variant, &expected,
        "persisted bvcv should be exactly {{root_user: 3}}, got {:?}",
        restored.branch_viewed_child_variant
    );
}
