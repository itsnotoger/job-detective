use crate::testkit::{BranchOp, ChatOp, Forest, ForestAssert, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_cross_branch_persistence() {
    let forest = Forest::fresh().await;

    let forest = forest
        .grow(
            TreeSpec::new("Cross-Branch Persistence")
                .root_user("We've got two weeks off in June — where should we go?")
                .root_assy("It comes down to what the trip is for — a new country, a slow pace, or the food.")
                .branch(BranchOp { target: "$root_assistant", assy: "$japan", tools: vec![] })
                .switch_sibling("$japan", 1)
                .branch(BranchOp { target: "$root_assistant", assy: "$portugal", tools: vec![] })
                .switch_sibling("$portugal", 1)
                .branch(BranchOp { target: "$root_assistant", assy: "$mexico", tools: vec![] })
                .switch_sibling("$mexico", 2)
                .chat(ChatOp {
                    target: "$japan",
                    message: "Why is two weeks enough for that loop?",
                    user: "$japan_why",
                    assy: "$japan_why_reply",
                    tools: Vec::new(),
                })
                .switch_sibling("$japan", 3)
                .chat(ChatOp {
                    target: "$portugal",
                    message: "What does a slow pace mean there, practically?",
                    user: "$portugal_pace",
                    assy: "$portugal_pace_reply",
                    tools: Vec::new(),
                })
                .switch_sibling("$portugal", 4)
                .chat(ChatOp {
                    target: "$mexico",
                    message: "Which city first, Oaxaca or the Yucatán?",
                    user: "$mexico_first",
                    assy: "$mexico_first_reply",
                    tools: Vec::new(),
                })
                .switch_sibling("$mexico", 2)
                .branch(BranchOp { target: "$japan_why_reply", assy: "$japan_shinkansen", tools: vec![] })
                .switch_sibling("$japan", 4)
                .branch(BranchOp { target: "$mexico_first_reply", assy: "$mexico_oaxaca", tools: vec![] })
                .switch_sibling("$mexico", 3)
                .branch(BranchOp { target: "$portugal_pace_reply", assy: "$portugal_stay", tools: vec![] }),
        )
        .await;

    forest.assert_node_count(14);

    let tree = forest.first_tree();

    tree.assert_selected_path(&[0, 3, 0, 2]);

    forest.assert_variant("$root_assistant", 1);
    forest.assert_variant("$japan", 2);
    forest.assert_variant("$portugal", 3);
    forest.assert_variant("$mexico", 4);
    forest.assert_variant("$japan_why_reply", 1);
    forest.assert_variant("$portugal_pace_reply", 1);
    forest.assert_variant("$mexico_first_reply", 1);
    forest.assert_variant("$japan_shinkansen", 2);
    forest.assert_variant("$portugal_stay", 2);
    forest.assert_variant("$mexico_oaxaca", 2);

    forest.assert_parent("$japan", "$root_user");
    forest.assert_parent("$portugal", "$root_user");
    forest.assert_parent("$mexico", "$root_user");
    forest.assert_parent("$japan_why", "$japan");
    forest.assert_parent("$portugal_pace", "$portugal");
    forest.assert_parent("$mexico_first", "$mexico");
    forest.assert_parent("$japan_why_reply", "$japan_why");
    forest.assert_parent("$portugal_pace_reply", "$portugal_pace");
    forest.assert_parent("$mexico_first_reply", "$mexico_first");
    forest.assert_parent("$japan_shinkansen", "$japan_why");
    forest.assert_parent("$portugal_stay", "$portugal_pace");
    forest.assert_parent("$mexico_oaxaca", "$mexico_first");

    forest.assert_child_count("$root_user", 4);
    forest.assert_child_count("$japan_why", 2);
    forest.assert_child_count("$portugal_pace", 2);
    forest.assert_child_count("$mexico_first", 2);
    forest.assert_child_count("$japan_why_reply", 0);
    forest.assert_child_count("$portugal_pace_reply", 0);
    forest.assert_child_count("$mexico_first_reply", 0);

    forest.assert_reply_contains("$japan_why_reply", "two weeks");
    forest.assert_reply_contains("$portugal_pace_reply", "slow pace");
    forest.assert_reply_contains("$mexico_first_reply", "Oaxaca");
    forest.assert_reply_eq(
        "$japan_shinkansen",
        "mock llm response for user message: Why is two weeks enough for that loop? [context: mock llm response for user message: We've got two weeks off in June — where should we go?]",
    );
    forest.assert_reply_eq(
        "$portugal_stay",
        "mock llm response for user message: What does a slow pace mean there, practically? [context: mock llm response for user message: We've got two weeks off in June — where should we go?]",
    );
    forest.assert_reply_contains("$mexico_oaxaca", "Oaxaca");

    forest.assert_persisted_bvcv(&[("$root_user", 3), ("$japan_why", 2), ("$portugal_pace", 2), ("$mexico_first", 2)]);
}
