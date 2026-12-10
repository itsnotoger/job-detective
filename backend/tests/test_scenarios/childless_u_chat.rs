//! Regression test: before the generation gate in handlers/chat.rs, chatting under a
//! childless U was accepted (200), inserting a U→U edge and leaving the old U out of
//! the post-op bvcv map — a dense-invariant violation that 400'd the next edit op.
//! The gate now 400s: a U parent is not a valid generation point.

use crate::testkit::{ChatOp, DeleteMode, Forest, ForestAssert, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_chat_under_childless_u_rejected() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Chat Under Childless U")
                .root_user("What is the plan for this project?")
                .root_assy("Here is the plan: first scope the MVP, then pick the data source, then build the scraper.")
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: "Can you elaborate on the first step?",
                    user: "$run_u",
                    assy: "$run_a",
                    tools: Vec::new(),
                })
                .delete("$run_a", DeleteMode::Single)
                .expect_chat_rejected("$run_u", "Any other details?", "not a valid generation point"),
        )
        .await;

    let tree = forest.first_tree();

    assert_eq!(
        tree.message_count(),
        3,
        "only $root_user, $root_assistant, and the childless $run_u should remain after the rejected chat"
    );
    tree.assert_child_count("$run_u", 0);

    forest.assert_persisted_bvcv(&[("$root_user", 1)]);
}
