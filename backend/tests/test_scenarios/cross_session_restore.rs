//! Hard refresh (fresh `Tree::from_api` GET of the same conversation, no carried-over
//! testkit navigation state) restores the last-EDIT nav path [0, 3] — [0, 2] would mean the ephemeral navigation leaked into the DB.

use crate::testkit::{BranchOp, Forest, ForestGrow, Tree, TreeSpec};

#[tokio::test]
async fn test_cross_session_restore() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Cross-Session Restore")
                .root_user("I'm stuck on the billing refactor — what should I do next?")
                .root_assy(
                    "Map the current billing flow first — it'll surface where the refactor actually needs to happen.",
                )
                .branch(BranchOp { target: "$root_assistant", assy: "$draft_spec", tools: vec![] })
                .switch_sibling("$draft_spec", 1)
                .branch(BranchOp { target: "$root_assistant", assy: "$talk_team", tools: vec![] })
                .switch_sibling("$talk_team", 2),
        )
        .await;

    let conv_id = forest.name_to_id.get("Cross-Session Restore").expect("Cross-Session Restore conversation not found");

    let ctx = forest.branches.get(conv_id).cloned().expect("no branch context for the grown conversation");
    let restored = Tree::from_api(&forest.client, &forest.base_url, conv_id, ctx.clone()).await;

    restored.assert_selected_path(&[0, 3]);

    let expected: std::collections::HashMap<String, i64> =
        std::collections::HashMap::from([(ctx.require_id("$root_user"), 3)]);
    assert_eq!(
        &restored.branch_viewed_child_variant, &expected,
        "persisted bvcv should be exactly {{root_user: 3}}, got {:?}",
        restored.branch_viewed_child_variant
    );
}
