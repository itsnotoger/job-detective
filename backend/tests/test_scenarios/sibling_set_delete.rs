use crate::testkit::{BranchOp, ChatOp, DeleteMode, Forest, ForestAssert, ForestGrow, TreeSpec};

fn base_spec(name: &str) -> TreeSpec {
    TreeSpec::new(name)
        .root_user("We're planning the team offsite for October — what should it be?")
        .root_assy("First take: a working offsite — one retreat day, then a week of the roadmap work you can't do in the office.")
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
        .chat(ChatOp {
            target: "$second_take",
            message: "Why the distance when the roadmap owners need the offsite to plan?",
            user: "$why_distance",
            assy: "$why_distance_reply",
            tools: Vec::new(),
        })
        .branch(BranchOp {
            target: "$why_distance_reply",
            assy: "$distance_is_planning",
            tools: vec![],
        })
}

fn assert_all_children_deleted(forest: &Forest) {
    let tree = forest.first_tree();

    assert_eq!(tree.message_count(), 1, "all of root_user's children and their subtrees should be deleted");

    forest.assert_absent("$root_assistant").assert_absent("$second_take");

    forest.assert_persisted_bvcv(&[]);
}

#[tokio::test]
async fn test_sibling_set_delete_all_children() {
    let forest = Forest::fresh()
        .await
        .grow(base_spec("Sibling Set Delete All Children").delete("$second_take", DeleteMode::SiblingSet))
        .await;

    assert_all_children_deleted(&forest);
}

#[tokio::test]
async fn test_sibling_set_target_not_viewed() {
    let forest = Forest::fresh()
        .await
        .grow(base_spec("Sibling Set Target Not Viewed").delete("$root_assistant", DeleteMode::SiblingSet))
        .await;

    assert_all_children_deleted(&forest);
}

#[tokio::test]
async fn test_sibling_set_viewed_leaf_succeeds() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Sibling Set Viewed Leaf Succeeds")
                .switch_sibling("$distance_is_planning", 1)
                .delete("$why_distance_reply", DeleteMode::SiblingSet),
        )
        .await;

    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 6, "both of why_distance's children should be deleted");
    forest.assert_absent("$why_distance_reply").assert_absent("$distance_is_planning");

    forest.assert_persisted_bvcv(&[("$root_user", 2), ("$why_working", 1)]);
}

#[tokio::test]
async fn test_sibling_set_nonroot_parent() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Sibling Set Nonroot Parent")
                .chat(ChatOp {
                    target: "$distance_is_planning",
                    message: "So how do I frame it so it doesn't read as a vacation?",
                    user: "$how_to_frame",
                    assy: "$how_to_frame_reply",
                    tools: Vec::new(),
                })
                .delete("$distance_is_planning", DeleteMode::SiblingSet),
        )
        .await;

    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 6, "both of why_distance's children and their subtrees should be deleted");
    forest
        .assert_absent("$why_distance_reply")
        .assert_absent("$distance_is_planning")
        .assert_absent("$how_to_frame")
        .assert_absent("$how_to_frame_reply");

    forest.assert_persisted_bvcv(&[("$root_user", 2), ("$why_working", 1)]);
}
