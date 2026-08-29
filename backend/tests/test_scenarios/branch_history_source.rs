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
//! 2. A handler that builds its LLM history from the DB would descend into
//! theme_b and feed it as context; the correct handler walks up from
//! theme_a and feeds theme_a. The mock's `[context:]` suffix makes the
//! walked path observable in theme_c's stored reply.
//!
//! The assertion must be EXACT, not a substring. Under the unmask, theme_b's
//! own stored reply ends with `[context: …root_user echo…]` — because
//! theme_b's branch input already contained theme_a as an assistant. So
//! pre-fix, the root_user fragment appears in theme_c's reply *nested*
//! inside theme_b's suffix (the reply ends `…trip.]]`), and a contains-
//! assertion would pass pre-fix. The post-fix reply ends with a single `]`
//! after the fragment — exact equality is the discriminator:
//!
//!   pre-fix  : …Theme C… [context: …Theme B… [context: …Pick a theme for
//!               the trip.]]
//!   post-fix : …Theme C… [context: …Pick a theme for the trip.]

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
                    content: "Theme B: slow coastal towns — one harbor per week, no itinerary.",
                })
                // Navigate back to theme_a (client-only — the DB keeps 2).
                .switch_sibling("$theme_b", 1)
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$theme_c",
                    content: "Theme C: mountain trails — base camps and ridgelines.",
                }),
        )
        .await;

    forest.assert_node_count(4);
    let tree = forest.first_tree();
    tree.assert_selected_path(&[1, 3]); // last edit: theme_c (v3)

    forest.assert_variant("$theme_c", 3);
    forest.assert_parent("$theme_c", "$root_user");

    // The discriminator: theme_c's LLM input must have ended at theme_a —
    // whose content is the echo of root_user — not theme_b (the DB's view).
    // Exact match: pre-fix the root_user fragment appears nested inside
    // theme_b's own suffix (ends `]]`), so contains would pass pre-fix.
    forest.assert_reply_eq(
        "$theme_c",
        "mock llm response for user message: Theme C: mountain trails — base camps and ridgelines. [context: mock llm response for user message: Pick a theme for the trip.]",
    );

    forest.assert_persisted_bvcv(&[("$root_user", 3)]);
}
