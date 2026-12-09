//! Branch Input Shape: for a single-user conversation, the branch input
//! must be exactly [System, User] and end at the branch point.
//! `[MOCK_SHAPE]` echoes the input's per-message role:kind sequence, so
//! both regressions extend it past `S:t U:t`: a leaked source-run member
//! adds a C/R/A entry; a duplicated branch-point user adds a second U.

use crate::testkit::mock;
use crate::testkit::{BranchOp, Forest, ForestAssert, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_branch_input_shape_single_user_no_target() {
    let forest = Forest::fresh().await;

    let forest = forest
        .grow(
            TreeSpec::new("Branch Input Shape")
                .root_user(format!("hi {}", mock::shape()))
                .root_assy("mock llm response for user message: hi")
                .branch(BranchOp { target: "$root_assistant", assy: "$branch_shape", tools: vec![] }),
        )
        .await;

    forest.assert_reply_eq("$branch_shape", "shape: S:t U:t");
}
