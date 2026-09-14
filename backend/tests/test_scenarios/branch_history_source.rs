//! Branch History Source: the branch handler's LLM history must follow the
//! target's parent chain — the path the payload's dense bvcv proved viewed —
//! never the DB's stored bvcv, which lags client-only navigation (there is no
//! sync endpoint; the stored values are the last edit's state).
//!
//! SPEC:
//!
//!   root_user "Pick a theme for the trip."
//!     ├── theme_a (v1) — root assistant; stored content is the mock echo of
//!     │                   root_user (the spec text is narrative only)
//!     ├── theme_b (v2) — branch, "Theme B: slow coastal towns…"
//!     └── theme_c (v3) — branch taken after navigating back to theme_a
//!
//! Sequence and state (root_user's viewed child, 1-based):
//!
//!   | Step                              | DB bvcv | Testkit bvcv |
//!   |-----------------------------------|---------|--------------|
//!   | root chat                         | 1       | 1            |
//!   | branch(theme_a -> theme_b)        | 2       | 2            |
//!   | switch_sibling("$theme_b", 1)     | 2       | 1            |
//!   | branch(theme_a -> theme_c)        | 3       | 3            |
//!
//! At the last step the request payload is {root_user: 1} — valid under
//! PathCheck::TargetViewed (theme_a.variant == 1) — while the DB still says
//! 2. A handler that built its LLM history from the DB would descend into
//! theme_b; the correct handler walks up from the target's PARENT
//! (root_user) and feeds only the branch-point user — never the target
//! assistant (theme_a), never a duplicated trailing user. With no assistant
//! in the input the mock reply carries no `[context:]` suffix at all.
//!
//! The assertion must be EXACT, not a substring. Any regression re-introduces
//! an assistant into the input, and thus a `[context:]` suffix. The re-derived
//! input is [System, U("Pick a theme for the trip.")], so the correct reply
//! carries no suffix at all. Walking up from the target (theme_a) instead of
//! its parent would add theme_a as the trailing assistant (`[context:
//! …Theme A…]`); following the DB bvcv to theme_b would add theme_b instead
//! (`[context: …Theme B…}`). Exact equality against the no-suffix reply is
//! the discriminator:
//!
//!   correct         : mock llm response for user message: Pick a theme for the trip.
//!   target-included : …Pick a theme for the trip. [context: …Theme A…]
//!   db-bvcv-descend : …Pick a theme for the trip. [context: …Theme B…]

use crate::testkit::{BranchOp, Forest, ForestAssert, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_branch_history_follows_payload_not_db_bvcv() {
    let forest = Forest::fresh().await;

    let forest = forest
        .grow(
            TreeSpec::new("Branch History Source")
                .root_user("Pick a theme for the trip.")
                .root_assy("Theme A: city breaks — dense schedules, late dinners, early trains.")
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$theme_b",
                    tools: vec![],
                })
                // Navigate back to theme_a (client-only — the DB keeps 2).
                .switch_sibling("$theme_b", 1)
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$theme_c",
                    tools: vec![],
                }),
        )
        .await;

    forest.assert_node_count(4);
    let tree = forest.first_tree();
    tree.assert_selected_path(&[0, 3]); // last edit: theme_c (v3); root_user is a U node (v0)

    forest.assert_variant("$theme_c", 3);
    forest.assert_parent("$theme_c", "$root_user");

    // The discriminator: theme_c re-derives a fresh run whose LLM input is
    // [System, U("Pick a theme for the trip.")] — walk_up_to_root ends at the
    // branch point's parent (root_user), excluding theme_a (the target being
    // re-generated) and theme_b (the DB's lagging view). With no assistant in
    // the input the mock reply carries no `[context:]` suffix; the exact
    // no-suffix reply is the net.
    forest.assert_reply_eq(
        "$theme_c",
        "mock llm response for user message: Pick a theme for the trip.",
    );

    forest.assert_persisted_bvcv(&[("$root_user", 3)]);
}
