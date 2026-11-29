use crate::testkit::{ChatOp, DeleteMode, Forest, ForestAssert, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_insight_delete_first_run() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Insight Run Delete")
                .root_user("hi")
                .root_assy("first take")
                .root_kind("insight")
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: "second turn",
                    user: "$second_user",
                    assy: "$second_reply",
                    tools: Vec::new(),
                })
                .delete("$root_assistant", DeleteMode::Single),
        )
        .await;

    let tree = forest.first_tree();

    assert_eq!(tree.message_count(), 2, "only the root user and the kind notice should remain");

    tree.assert_role("$root_user", "user");
    tree.assert_role("$root_notice", "synthetic");
    tree.assert_parent("$root_notice", "$root_user");

    forest.assert_absent("$root_assistant").assert_absent("$second_user").assert_absent("$second_reply");

    forest.assert_persisted_bvcv(&[("$root_user", 1)]);
}

#[tokio::test]
async fn test_insight_chat_rejected_notice_leaf() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Insight Chat Rejected Notice Leaf")
                .root_user("hi")
                .root_assy("first take")
                .root_kind("insight")
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: "second turn",
                    user: "$second_user",
                    assy: "$second_reply",
                    tools: Vec::new(),
                })
                .delete("$root_assistant", DeleteMode::Single)
                .expect_chat_rejected("$root_notice", "next turn", "synthetic"),
        )
        .await;

    let tree = forest.first_tree();

    assert_eq!(tree.message_count(), 2, "rejected chat leaves only the root user and the kind notice");
    tree.assert_role("$root_user", "user");
    tree.assert_role("$root_notice", "synthetic");
    tree.assert_parent("$root_notice", "$root_user");

    forest.assert_persisted_bvcv(&[("$root_user", 1)]);
}
