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

use crate::testkit::{Forest, ForestGrow, Tree, TreeSpec};

#[tokio::test]
async fn test_cross_session_restore() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await;

    let forest = forest
        .grow(
            TreeSpec::new("Cross-Session Restore")
                .root_user("hello")
                .root_assy("hi back")
                .branch("$root_assistant", |b| {
                    b.name("alt_a").assy("branch A reply");
                })
                // Re-view root_assistant before branching from it again — each
                // branch moves the viewed child to the new sibling, so without
                // this the second branch would target an off-path node.
                .switch_sibling("$alt_a", 1)
                .branch("$root_assistant", |b| {
                    b.name("alt_b").assy("branch B reply");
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
    // Depth 2: [root_user(v1), alt_b(v3)].
    assert_eq!(
        restored.selected_path_variants.len(),
        2,
        "hard refresh should restore a path of depth 2 (root_user → alt_b), got {}",
        restored.selected_path_variants.len()
    );

    let variants: Vec<i64> = restored.selected_path_variants.iter().map(|(_, v)| *v).collect();
    assert_eq!(
        variants,
        vec![1, 3],
        "hard refresh should restore the LAST-EDIT path (root_user → alt_b, v3); \
         got {:?} — if this is [1,2] the ephemeral navigation was wrongly persisted",
        variants
    );

    // The leaf of the restored path must be alt_b (v3), the last-edit node —
    // not alt_a (v2), which the ephemeral step-4 navigation had viewed.
    // v3 uniquely identifies alt_b (alt_a is v2) among root_user's children.
    let leaf_id = restored
        .selected_path_variants
        .last()
        .expect("non-empty path")
        .0
        .clone();
    let expected_alt_b_id = ctx
        .node_id("$alt_b")
        .cloned()
        .expect("alt_b must be in the branch context");
    assert_eq!(
        leaf_id, expected_alt_b_id,
        "restored leaf should be alt_b (the last edit), got id {} (alt_b is {})",
        leaf_id, expected_alt_b_id
    );

    // Sanity: both siblings exist in the restored tree with their real variants.
    let alt_a_id = ctx
        .node_id("$alt_a")
        .cloned()
        .expect("alt_a must be in the branch context");
    let alt_a = restored
        .messages
        .get(&alt_a_id)
        .expect("alt_a must exist in the restored tree");
    let alt_b = restored
        .messages
        .get(&expected_alt_b_id)
        .expect("alt_b must exist in the restored tree");
    assert_eq!(alt_a.variant, 2, "alt_a should be v2, got {}", alt_a.variant);
    assert_eq!(alt_b.variant, 3, "alt_b should be v3, got {}", alt_b.variant);
}
