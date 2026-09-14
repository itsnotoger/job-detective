//! Branch Input Shape: the branch handler's LLM input must be exactly
//! [System, User] — the system prompt plus the branch-point user message, and
//! nothing else. The source run (the assistant turn being branched FROM) must
//! NOT be part of the history, and the user message must NOT be duplicated.
//!
//! The `[MOCK_SHAPE]` marker (see backend/src/llm.rs) makes the input's
//! per-message role:kind sequence observable, so the exact transcript the LLM
//! receives is pinned to the byte:
//!   - a correct [System, User] input echoes `shape: S:t U:t`
//!   - any included run member (a tool_use/tool_result/assistant-text node)
//!     adds a C/R/A entry; a duplicated user adds a second U entry
//!
//! RED against the current handler, which has no run-based branch target and
//! builds the branch input from the pre-run tree walk (including the source
//! assistant) — yielding a longer role:kind sequence than `S:t U:t`.

use crate::testkit::{BranchOp, Forest, ForestAssert, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_branch_input_shape_single_user_no_target() {
    let forest = Forest::fresh().await;

    let forest = forest
        .grow(
            TreeSpec::new("Branch Input Shape")
                .root_user("hi [MOCK_SHAPE]")
                .root_assy("mock llm response for user message: hi")
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$branch_shape",
                    tools: vec![],
                }),
        )
        .await;

    // Exactly [System, User] in the LLM input: system (text) + the branch
    // point's user message (text). The source run is excluded and the user
    // message is not duplicated — both defects would extend the role:kind
    // sequence past `S:t U:t`.
    forest.assert_reply_eq("$branch_shape", "shape: S:t U:t");
}
