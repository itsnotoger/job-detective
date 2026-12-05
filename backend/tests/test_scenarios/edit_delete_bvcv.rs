use crate::testkit::{BranchOp, ChatOp, DeleteMode, Forest, ForestAssert, ForestGrow, TreeSpec};

fn base_spec(name: &str) -> TreeSpec {
    TreeSpec::new(name)
        .root_user("We're planning the team offsite for October — what should it be?")
        .root_assy("First take: a working offsite — one retreat day, then a week of the roadmap work you can't do in the office.")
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

#[tokio::test]
async fn test_spec_edit() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Spec Edit")
                .root_user("We're planning the team offsite for October.")
                .root_assy("First take: a working offsite — one retreat day, then a week of the roadmap work you can't do in the office.")
                .edit(
                    "$root_user",
                    "We're planning the team offsite for October — what should it be?",
                )
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$second_take",
                    tools: vec![],
                }),
        )
        .await;

    forest.assert_node_count(3);
    let tree = forest.first_tree();

    tree.assert_content("$root_user", "what should it be?");

    tree.assert_parent("$second_take", "$root_user").assert_variant("$second_take", 2);
    forest.assert_reply_contains(
        "$second_take",
        "mock llm response for user message: We're planning the team offsite for October — what should it be?",
    );

    forest.assert_persisted_bvcv(&[("$root_user", 2)]);
}

#[tokio::test]
async fn test_edit_on_and_off_path() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Edit On And Off Path")
                .edit(
                    "$second_take",
                    "Second take, revised: I'd flip it — a real retreat, and the roadmap work can wait a week; the distance is the point, not the deliverable.",
                )
                .switch_sibling("$second_take", 1)
                .expect_edit_rejected(
                    "$second_take",
                    "Second take, revised: I'd flip it — a real retreat, and the roadmap work can wait a week; the distance is the point, not the deliverable.",
                    "does not match child's variant",
                ),
        )
        .await;

    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 6, "tree should still have 6 messages");
    tree.assert_content("$second_take", "Second take, revised: I'd flip it — a real retreat, and the roadmap work can wait a week; the distance is the point, not the deliverable.");

    forest.assert_persisted_bvcv(&[("$root_user", 2), ("$why_distance", 2)]);
}

#[tokio::test]
async fn test_delete_viewed_leaf_then_root_rejected() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Delete Viewed Leaf Then Root Rejected")
                .switch_sibling("$second_take", 1)
                .delete("$root_assistant", DeleteMode::Single)
                .expect_delete_rejected("$root_user", DeleteMode::Single, "cannot delete root message"),
        )
        .await;

    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 5, "one message should be deleted");
    forest.assert_absent("$root_assistant");

    tree.assert_parent("$second_take", "$root_user")
        .assert_variant("$second_take", 1)
        .assert_parent("$why_distance", "$second_take")
        .assert_variant("$why_distance", 0)
        .assert_parent("$why_distance_reply", "$why_distance")
        .assert_variant("$why_distance_reply", 1)
        .assert_parent("$distance_is_planning", "$why_distance")
        .assert_variant("$distance_is_planning", 2);

    forest.assert_persisted_bvcv(&[("$root_user", 1), ("$why_distance", 2)]);
}

#[tokio::test]
async fn test_delete_nonviewed_leaf() {
    let forest = Forest::fresh()
        .await
        .grow(base_spec("Delete Nonviewed Leaf").delete("$root_assistant", DeleteMode::Single))
        .await;

    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 5, "one message should be deleted");

    tree.assert_parent("$second_take", "$root_user")
        .assert_variant("$second_take", 1)
        .assert_parent("$why_distance", "$second_take")
        .assert_variant("$why_distance", 0)
        .assert_parent("$why_distance_reply", "$why_distance")
        .assert_variant("$why_distance_reply", 1)
        .assert_parent("$distance_is_planning", "$why_distance")
        .assert_variant("$distance_is_planning", 2);

    forest.assert_persisted_bvcv(&[("$root_user", 1), ("$why_distance", 2)]);
    forest.assert_absent("$root_assistant");
}

#[tokio::test]
async fn test_delete_subtree_then_continue() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Delete Subtree Then Continue")
                .chat(ChatOp {
                    target: "$distance_is_planning",
                    message: "So how do I frame it so it doesn't read as a vacation?",
                    user: "$how_to_frame",
                    assy: "$how_to_frame_reply",
                    tools: Vec::new(),
                })
                .delete("$distance_is_planning", DeleteMode::Single)
                .chat(ChatOp {
                    target: "$why_distance_reply",
                    message: "And what's the subject line of the invite?",
                    user: "$invite_line",
                    assy: "$invite_line_reply",
                    tools: Vec::new(),
                }),
        )
        .await;

    forest.assert_node_count(7);
    let tree = forest.first_tree();

    forest.assert_absent("$distance_is_planning").assert_absent("$how_to_frame").assert_absent("$how_to_frame_reply");

    tree.assert_parent("$why_distance_reply", "$why_distance")
        .assert_variant("$why_distance_reply", 1)
        .assert_parent("$invite_line", "$why_distance_reply")
        .assert_variant("$invite_line", 0)
        .assert_parent("$invite_line_reply", "$invite_line")
        .assert_variant("$invite_line_reply", 1);

    forest.assert_persisted_bvcv(&[("$root_user", 2), ("$why_distance", 1), ("$invite_line", 1)]);
}

#[tokio::test]
async fn test_chat_rejected_non_leaf() {
    let forest = Forest::fresh()
        .await
        .grow(base_spec("Chat Rejected Non Leaf").expect_chat_rejected(
            "$second_take",
            "What if the roadmap owners push back on a retreat?",
            "is not a leaf node",
        ))
        .await;

    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 6, "tree should be unchanged (6 messages)");

    forest.assert_persisted_bvcv(&[("$root_user", 2), ("$why_distance", 2)]);
}

#[tokio::test]
async fn test_chat_rejected_off_path() {
    let forest = Forest::fresh()
        .await
        .grow(base_spec("Chat Rejected Off Path").expect_chat_rejected(
            "$root_assistant",
            "What if the roadmap owners push back on a retreat?",
            "does not match child's variant",
        ))
        .await;

    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 6, "tree should be unchanged (6 messages)");

    forest.assert_persisted_bvcv(&[("$root_user", 2), ("$why_distance", 2)]);
}

#[tokio::test]
async fn test_branch_rejected_off_path() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Branch Rejected Off Path")
                .expect_branch_rejected_run("$root_assistant", "does not match child's variant"),
        )
        .await;

    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 6, "tree should be unchanged (6 messages)");

    forest.assert_persisted_bvcv(&[("$root_user", 2), ("$why_distance", 2)]);
}

#[tokio::test]
async fn test_branch_rejected_bare_node_id() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Branch Rejected Bare Node Id")
                .expect_branch_rejected("$root_user", "run_id must start with 'r_'"),
        )
        .await;

    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 6, "tree should be unchanged (6 messages)");

    forest.assert_persisted_bvcv(&[("$root_user", 2), ("$why_distance", 2)]);
}
