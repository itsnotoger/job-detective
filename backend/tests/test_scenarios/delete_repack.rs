use crate::testkit::{BranchOp, ChatOp, DeleteMode, Forest, ForestAssert, ForestGrow, TreeSpec};

fn base_spec(name: &str) -> TreeSpec {
    TreeSpec::new(name)
        .root_user("We're planning the team offsite for October — what should it be?")
        .root_assy(
            "First take: a working offsite — one retreat day, then a week of the roadmap work you can't do in the office.",
        )
        .chat(ChatOp {
            target: "$root_assistant",
            message: "Why a working offsite instead of a pure retreat?",
            user: "$why_working",
            assy: "$why_working_reply",
            tools: Vec::new(),
        })
        .branch(BranchOp {
            target: "$root_assistant",
            assy: "$second_take",
            tools: vec![],
        })
}

#[tokio::test]
async fn test_delete_repack_survivor_viewed() {
    let forest = Forest::fresh()
        .await
        .grow(base_spec("Delete Repack Survivor Viewed").delete("$root_assistant", DeleteMode::Single))
        .await;

    let tree = forest.first_tree();

    assert_eq!(tree.message_count(), 2, "root_assistant's whole subtree should be deleted");
    forest.assert_absent("$root_assistant");
    forest.assert_absent("$why_working");
    forest.assert_absent("$why_working_reply");

    tree.assert_parent("$second_take", "$root_user").assert_variant("$second_take", 1);

    forest.assert_persisted_bvcv(&[("$root_user", 1)]);
}

#[tokio::test]
async fn test_delete_repack_viewed_sibling_deleted() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Delete Repack Viewed Deleted")
                .switch_sibling("$second_take", 1)
                .delete("$root_assistant", DeleteMode::Single),
        )
        .await;

    let tree = forest.first_tree();

    assert_eq!(tree.message_count(), 2, "root_assistant's whole subtree should be deleted");
    forest.assert_absent("$root_assistant");
    forest.assert_absent("$why_working");
    forest.assert_absent("$why_working_reply");

    tree.assert_parent("$second_take", "$root_user").assert_variant("$second_take", 1);

    forest.assert_persisted_bvcv(&[("$root_user", 1)]);
}
