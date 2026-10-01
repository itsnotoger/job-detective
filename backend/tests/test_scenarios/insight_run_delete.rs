//! Plan 0094: deleting the FIRST run of an insight conversation must succeed.
//!
//! An insight conversation's tree shape (plan 0089) is `U0 → N → A0 → …`: the
//! 0089 kind notice `N` (role `synthetic`, `run_id NULL` — a RUN-BOUNDARY node,
//! NOT a run member) sits between the root U and the first run head `A0`, and
//! the head hangs OFF the notice. A later chat turn extends the tail:
//! `U0 → N → A0 → U1 → A1` (run 1 = {A0}, run 2 = {A1}; U1 is a U node,
//! `run_id NULL`).
//!
//! Deleting run 1 (the first run — the assistant card) through the public runs
//! route (`DELETE /runs/r_{A0}`, resolved by the testkit's `run_anchor`, which
//! skips the synthetic notice) targets the run's TOPMOST node A0 with the
//! repack anchor = A0's parent = N (the kind notice). The kind notice is a
//! creation-only conversation-kind marker, not a run member, so it SURVIVES
//! the delete: post-op tree is `U0 → N` (N a leaf), and the dense bvcv is
//! exactly `{U0: 1}` (N is the sole child of U0, variant 1; N is a non-U
//! run-boundary node and never a bvcv key).
//!
//! Before the 0094 fix, `delete_run`'s step-6 guard required the topmost
//! node's parent to have `role = 'user'`, so the synthetic kind notice tripped
//! it with a 500 ("…the topmost node's parent must be a U node (role
//! 'user')") — this test pins that the first-run delete now succeeds and the
//! kind notice survives.

use crate::testkit::{ChatOp, DeleteMode, Forest, ForestAssert, ForestGrow, TreeSpec};

/// Delete the FIRST run (the root assistant card) of a two-turn insight
/// conversation: the kind notice survives as the sole child of the root user,
/// the first-run head and the second-turn nodes are gone, and the dense bvcv
/// is exactly `{U0: 1}`.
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

    // 2 messages remain (U0 + the kind notice N): the first-run head and the
    // whole second turn (U1, A1) are deleted with the run.
    assert_eq!(tree.message_count(), 2, "only the root user and the kind notice should remain");

    // The kind notice SURVIVES the first-run delete: it is a creation-only
    // conversation-kind marker (a run-boundary node, not a run member), so it
    // is the SOLE child of the root user and a leaf.
    tree.assert_role("$root_user", "user");
    tree.assert_role("$root_notice", "synthetic");
    tree.assert_parent("$root_notice", "$root_user");

    // The first-run head and the second-turn nodes are gone.
    forest
        .assert_absent("$root_assistant")
        .assert_absent("$second_user")
        .assert_absent("$second_reply");

    // Dense bvcv: U0 keys → 1 (its sole child is the notice, variant 1); the
    // second turn's U key is gone. The notice and the heads are non-U nodes —
    // never bvcv keys.
    forest.assert_persisted_bvcv(&[("$root_user", 1)]);
}

/// Plan 0096: after deleting the first run of an insight conversation (the
/// 0094 shape: `U0 → N`, N = the synthetic kind notice, a leaf), a new chat
/// turn must be REJECTED. The notice is a run-boundary marker whose run no
/// longer exists, so the conversation cannot continue from it — the same
/// "leaf must be an assistant" gate that rejects a U leaf. The rejected
/// attempt leaves the tree unchanged (2 messages: U0 + N; dense bvcv
/// `{U0: 1}`).
///
/// Pre-fix (the gate at chat.rs:215 is `role != "assistant" &&
/// role != "synthetic"`), the synthetic leaf is EXPLICITLY allowed as a
/// generation point: the chat SUCCEEDS and parents the new U under N
/// (`U0 → N → U1 → …`), so `expect_chat_rejected` fails (it panics on a
/// non-400). This test therefore FAILS pre-fix and passes once the gate is
/// narrowed to `role == "assistant"` (I2).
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
                // The path now ends in the synthetic kind notice (a leaf). A
                // new chat turn from it must be rejected (leaf role 'synthetic').
                .expect_chat_rejected("$root_notice", "next turn", "synthetic"),
        )
        .await;

    let tree = forest.first_tree();

    // Tree unchanged by the rejected attempt: only the root user and the kind
    // notice remain (the 0094 shape); the attempted chat parented nothing.
    assert_eq!(tree.message_count(), 2, "rejected chat leaves only the root user and the kind notice");
    tree.assert_role("$root_user", "user");
    tree.assert_role("$root_notice", "synthetic");
    tree.assert_parent("$root_notice", "$root_user");

    // Persisted bvcv: unchanged by the rejected attempt (U0 → 1).
    forest.assert_persisted_bvcv(&[("$root_user", 1)]);
}
