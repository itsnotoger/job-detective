//! The mid-branch re-view is required by the strict switch_sibling source gate: after branch 1 the viewed child of the U node is that just-created head, so the original target is off the active path until re-viewed — switch source = branch 0's head (its auto-labeled tool_use node), variant 1 = the original run head.

use crate::testkit::mock;
use crate::testkit::{BranchOp, Forest, ForestAssert, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_branch_tool_labels_unique_per_branch() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Branch Tool Label Uniqueness")
                .root_user(format!("Check the weather in Paris. {}", mock::native_tool(None)))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_sql"])
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$branch_one",
                    tools: vec!["query_sql".to_string()],
                })
                .switch_sibling("$root_assistant_branch_0_tool_use_1", 1)
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$branch_two",
                    tools: vec!["query_sql".to_string()],
                }),
        )
        .await;

    let tree = forest.first_tree();

    assert_eq!(tree.message_count(), 10, "root run + two branched tool runs");

    tree.assert_child_count("$root_user", 3)
        .assert_variant("$root_assistant_branch_0_tool_use_1", 2)
        .assert_variant("$root_assistant_branch_1_tool_use_1", 3);

    // Pre-fix these labels do not exist at all: both branches registered
    // under the colliding `$root_assistant_branch_tool_use_1` (last
    // registration won), so `require_id` panics with "label not found".
    let c1_id = tree.ctx.require_id("$root_assistant_branch_0_tool_use_1");
    let c2_id = tree.ctx.require_id("$root_assistant_branch_1_tool_use_1");
    assert_ne!(
        c1_id, c2_id,
        "the two branches' tool_use labels must resolve to distinct node ids — \
         a shared (colliding) label would have silently clobbered the first \
         branch's id mapping"
    );
    let r1_id = tree.ctx.require_id("$root_assistant_branch_0_tool_result_1");
    let r2_id = tree.ctx.require_id("$root_assistant_branch_1_tool_result_1");
    assert_ne!(r1_id, r2_id, "the two branches' tool_result labels must resolve to distinct node ids");

    tree.assert_same_run(
        "$root_assistant_branch_0_tool_use_1",
        &["$root_assistant_branch_0_tool_result_1", "$branch_one"],
    );
    tree.assert_same_run(
        "$root_assistant_branch_1_tool_use_1",
        &["$root_assistant_branch_1_tool_result_1", "$branch_two"],
    );

    tree.assert_same_run("$root_tool_use_1", &["$root_tool_result_1", "$root_assistant"]);

    tree.assert_content_eq("$branch_one", "poc final: []");
    tree.assert_content_eq("$branch_two", "poc final: []");

    forest.assert_persisted_bvcv(&[("$root_user", 3)]);
    tree.assert_selected_path(&[0, 3, 0, 0]);
}
