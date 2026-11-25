//! Chat under a childless U: regression test for a pre-fix bug, now fixed by
//! the generation gate in handlers/chat.rs (144-156), which 400s on a
//! non-assistant parent.
//!
//! Before the fix, `chat()` under a childless U was accepted with a 200: it
//! inserted a new U under the old U (a U→U edge) and built the post-op
//! `branch_viewed_child_variant` as `payload + {new_U → 1}` only. The old U
//! then had ≥1 child but gained no bvcv entry, so the response violated the
//! dense invariant (one key per branching point with ≥1 child) and the NEXT
//! edit op 400s. With the fix in place, the chat under a childless U returns
//! a 400 naming that the parent is not a valid generation point.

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
    // The rejected chat added no child under $run_u.
    tree.assert_child_count("$run_u", 0);

    forest.assert_persisted_bvcv(&[("$root_user", 1)]);
}
