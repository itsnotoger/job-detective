//! Branch Input Shape: the branch handler's LLM input must be exactly
//! [System, User] — the branch-point user message, and nothing else. The
//! target assistant (the message being branched FROM) must NOT be part of the
//! history, and the user message must NOT be duplicated as a trailing entry.
//!
//! The `[MOCK_SHAPE]` marker (see backend/src/llm.rs) makes the input's role
//! sequence observable, exposing both facets of the defect at once:
//!   - target-inclusion: an extra Assistant (A) in the history
//!   - user-duplication: an extra User (U) appended though already the
//!     path's last entry
//!
//! RED against the current handler, which builds [System, User, Assistant,
//! User] -> `shape: S U A U`. A [System, User, User] regression (target
//! fixed, user still duplicated) is also caught — the echo-only mock is blind
//! to the duplicate because it reveals only last-user + last-assistant.

use crate::testkit::{BranchOp, Forest, ForestAssert, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_branch_input_shape_single_user_no_target() {
    let forest = Forest::fresh().await;

    let forest = forest
        .grow(
            TreeSpec::new("Branch Input Shape")
                .root_user("hi")
                .root_assy("mock llm response for user message: hi")
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$branch_shape",
                    content: "[MOCK_SHAPE]",
                }),
        )
        .await;

    // Exactly one user message, and the target assistant is NOT in the
    // history. Both defects produce a different role sequence and fail this
    // assertion.
    forest.assert_reply_eq("$branch_shape", "shape: S U");
}
