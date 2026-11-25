//! The branch handler builds its LLM history from the target's PARENT chain,
//! i.e. the path the payload's dense bvcv proved viewed — never from the DB's
//! stored bvcv, which lags client-only navigation (bvcv module doc: stored
//! values are the last edit's state).
//!
//! SPEC (spec text is narrative only — stored content is the mock echo of
//! root_user, and branch ops carry no content):
//!
//!   root_user "Pick a theme for the trip."
//!     ├── theme_a (v1) — root assistant
//!     ├── theme_b (v2) — branch
//!     └── theme_c (v3) — branch taken after navigating back to theme_a
//!
//! Viewed child of root_user, 1-based (DB vs testkit):
//!
//!   | step                         | DB | testkit |
//!   |------------------------------|----|---------|
//!   | root chat                    | 1  | 1       |
//!   | branch(theme_a -> theme_b)   | 2  | 2       |
//!   | switch_sibling("$theme_b",1) | 2  | 1       |
//!   | branch(theme_a -> theme_c)   | 3  | 3       |
//!
//! The last branch's payload {root_user: 1} is valid under
//! PathCheck::TargetViewed (theme_a.variant == 1) while the DB says 2.
//! The mock echo makes the LLM input visible in the reply: an assistant in
//! the input gains the reply a `[context: …]` suffix, so exact equality
//! against the no-suffix reply discriminates all three histories:
//!
//!   correct         : …user message: Pick a theme for the trip.
//!   target-included : …[context: theme_a's echo]   (walked up from the target, not its parent)
//!   db-bvcv-descend : …[context: theme_b's echo]   (followed the DB's lagging 2)

use crate::testkit::{BranchOp, Forest, ForestAssert, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_branch_history_follows_payload_not_db_bvcv() {
    let forest = Forest::fresh().await;

    let forest = forest
        .grow(
            TreeSpec::new("Branch History Source")
                .root_user("Pick a theme for the trip.")
                .root_assy("Theme A: city breaks — dense schedules, late dinners, early trains.")
                .branch(BranchOp { target: "$root_assistant", assy: "$theme_b", tools: vec![] })
                .switch_sibling("$theme_b", 1)
                .branch(BranchOp { target: "$root_assistant", assy: "$theme_c", tools: vec![] }),
        )
        .await;

    forest.assert_node_count(4);
    let tree = forest.first_tree();
    tree.assert_selected_path(&[0, 3]);

    forest.assert_variant("$theme_c", 3);
    forest.assert_parent("$theme_c", "$root_user");

    forest.assert_reply_eq("$theme_c", "mock llm response for user message: Pick a theme for the trip.");

    forest.assert_persisted_bvcv(&[("$root_user", 3)]);
}
