//! Edit/Delete bvcv: verify the public edit (PUT) and delete (DELETE) APIs
//! carry and validate the bvcv contract.
//!
//! All cases are spec-level (replayed over the public API during grow,
//! including the 400 negatives via expect-edit/delete-rejected steps):
//! - edit persists the new content and leaves the tree fully navigable
//!   (a branch AFTER the edit succeeds).
//! - edit rejects a target off the viewed path with a 400 ("does not match
//!   child's variant"), leaving the tree unchanged.
//! - delete rejects a viewed leaf ("navigate to a different sibling") and a
//!   root with children ("cannot delete root message") with 400s.
//! - delete of a non-viewed leaf succeeds; the persisted sparse bvcv is
//!   unchanged.
//! - reparenting delete: the deleted node's child reattaches onto the
//!   grandparent with deterministic variant math, the view repoints through
//!   the deleted node, and a chat AFTER the delete proves grow continues
//!   correctly over the restructured mirror.
//!
//! Base tree (6 messages), grown per case (parallel-test isolation):
//!
//!   root_user (v1)
//!   "I'm tracking three applications: a senior SWE role at Google, a staff SWE role at Meta, and a principal SWE role at Apple. Which one should I focus on?"
//!   ├── root_assistant (v1)  [leaf]
//!   │   "First pass: Google is your strongest fit — the senior SWE role matches your distributed-systems background better than the other two."
//!   └── second_pass (v2)  [branch of root_assistant]
//!       "Second pass, and I'd flip it: Meta is where you'd grow fastest — the staff role stretches you in a way Google's senior role won't."
//!       └── meta_stretch (v1, user)
//!           "Why would the Meta staff role stretch me more than Google's senior one?"
//!           ├── meta_stretch_reply (v1, assy)  [leaf]
//!           └── meta_ownership (v2, assy)  [branch of meta_stretch_reply]  [leaf]
//!               "Because the Meta role owns the platform end to end — at Google you'd be one of six people on the same surface area."
//!
//! After the base spec the tracked bvcv (user nodes only — assistant nodes
//! have a single child and carry no bvcv entry) is { root_user: 2,
//! meta_stretch: 2 }, and the viewed path ends at meta_ownership. Label
//! resolution is a strict label→ID map; content strings are unconstrained.

use crate::testkit::{BranchOp, ChatOp, DeleteMode, Forest, ForestAssert, ForestGrow, TreeSpec};

/// The base spec shared by all cases (6 messages; see module docs for the
/// tree shape).
fn base_spec(name: &str) -> TreeSpec {
    TreeSpec::new(name)
        .root_user("I'm tracking three applications: a senior SWE role at Google, a staff SWE role at Meta, and a principal SWE role at Apple. Which one should I focus on?")
        .root_assy("First pass: Google is your strongest fit — the senior SWE role matches your distributed-systems background better than the other two.")
        .branch(BranchOp {
            target: "$root_assistant",
            assy: "$second_pass",
            content: "Second pass, and I'd flip it: Meta is where you'd grow fastest — the staff role stretches you in a way Google's senior role won't.",
        })
        .chat(ChatOp {
            target: "$second_pass",
            message: "Why would the Meta staff role stretch me more than Google's senior one?",
            user: "$meta_stretch",
            assy: "$meta_stretch_reply",
        })
        .branch(BranchOp {
            target: "$meta_stretch_reply",
            assy: "$meta_ownership",
            content: "Because the Meta role owns the platform end to end — at Google you'd be one of six people on the same surface area.",
        })
}

/// 1. Spec-level edit (public PUT) replayed during grow: the edit is
///    persisted, the tree stays fully navigable (a branch AFTER the edit
///    succeeds), and the branch invariants hold (sibling parent, variant 2).
///    Absorbs the old branch_flow test (edit → branch reply + invariants).
#[tokio::test]
async fn test_spec_edit() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Spec Edit")
                .root_user("I'm tracking three applications: a senior SWE role at Google, a staff SWE role at Meta, and a principal SWE role at Apple.")
                .root_assy("First pass: Google is your strongest fit — the senior SWE role matches your distributed-systems background better than the other two.")
                .edit(
                    "$root_user",
                    "I'm tracking three applications: a senior SWE role at Google, a staff SWE role at Meta, and a principal SWE role at Apple. Which one should I focus on?",
                )
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$second_pass",
                    content: "Second pass, and I'd flip it: Meta is where you'd grow fastest — the staff role stretches you in a way Google's senior role won't.",
                }),
        )
        .await;

    forest.assert_node_count(3);
    let tree = forest.first_tree();

    // The edit persisted via the public PUT (checked directly — stronger
    // than inferring through the mock's echo).
    tree.assert_content("$root_user", "Which one should I focus on?");

    // The post-edit branch: second_pass is a sibling of root_assistant under
    // root_user.
    tree.assert_parent("$second_pass", "$root_user").assert_variant("$second_pass", 2);
    // The branch reply echoes the branch node's declared content (mock).
    forest.assert_reply_contains("$second_pass", "I'd flip it");

    // Persisted bvcv: the branch moved the view to second_pass (v2) — exactly
    // one entry.
    forest.assert_persisted_bvcv(&[("$root_user", 2)]);
}

/// 2. Edit on the viewed path → 2xx, then off the viewed path → 400: the
///    on-path edit of second_pass persists ("Second pass, revised: …"); after
///    re-viewing root_assistant, second_pass is off the active path and the
///    same edit is rejected with "does not match child's variant", leaving the
///    tree unchanged (6 messages, second_pass's new content intact).
#[tokio::test]
async fn test_edit_on_and_off_path() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Edit On And Off Path")
                // second_pass is on the viewed path (root_user → second_pass →
                // meta_stretch → meta_ownership);
                // payload {root_user: 2} passes the up-walk.
                .edit(
                    "$second_pass",
                    "Second pass, revised: I'd flip it — Meta is where you'd grow fastest, and Google is the safe bet, not the best one.",
                )
                // Re-view root_assistant (source = the viewed child,
                // second_pass): second_pass is now OFF the active path.
                .switch_sibling("$second_pass", 1)
                .expect_edit_rejected(
                    "$second_pass",
                    "Second pass, revised: I'd flip it — Meta is where you'd grow fastest, and Google is the safe bet, not the best one.",
                    "does not match child's variant",
                ),
        )
        .await;

    // Tree unchanged by the rejected attempt: 6 messages, second_pass carries
    // the content the positive edit persisted.
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 6, "tree should still have 6 messages");
    tree.assert_content("$second_pass", "Second pass, revised: I'd flip it — Meta is where you'd grow fastest, and Google is the safe bet, not the best one.");

    // Persisted bvcv: the positive edit is the last EDIT; the navigation and
    // the rejected attempt leave no trace.
    forest.assert_persisted_bvcv(&[("$root_user", 2), ("$meta_stretch", 2)]);
}

/// 3. Two 400s while viewing root_assistant: deleting the viewed leaf is
///    rejected ("navigate to a different sibling"), and deleting the root
///    with children is rejected ("cannot delete root message"); the tree is
///    unchanged.
#[tokio::test]
async fn test_delete_viewed_leaf_and_root() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Delete Viewed Leaf And Root")
                // View root_assistant (source = the viewed child, second_pass):
                // it is the viewed leaf, with nothing to fall back to.
                .switch_sibling("$second_pass", 1)
                .expect_delete_rejected(
                    "$root_assistant",
                    DeleteMode::Single,
                    "navigate to a different sibling",
                )
                // The root has children (root_assistant, second_pass) — no
                // parent to attach them to.
                .expect_delete_rejected(
                    "$root_user",
                    DeleteMode::Single,
                    "cannot delete root message",
                ),
        )
        .await;

    // Tree unchanged: 6 messages.
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 6, "tree should be unchanged (6 messages)");

    // Persisted bvcv: the base spec's last EDIT; both rejected attempts leave
    // no trace.
    forest.assert_persisted_bvcv(&[("$root_user", 2), ("$meta_stretch", 2)]);
}

/// 4. Delete a non-viewed leaf → 2xx: root_assistant (v1) is not the viewed
///    child (bvcv[root_user] = 2 == second_pass), so the delete succeeds; 5
///    messages remain, second_pass's subtree is intact, and the persisted
///    sparse bvcv is unchanged.
#[tokio::test]
async fn test_delete_nonviewed_leaf() {
    let forest = Forest::fresh()
        .await
        .grow(base_spec("Delete Nonviewed Leaf").delete("$root_assistant", DeleteMode::Single))
        .await;

    // 5 messages remain; second_pass's subtree is intact.
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 5, "one message should be deleted");
    tree.assert_parent("$second_pass", "$root_user")
        .assert_variant("$second_pass", 2)
        .assert_parent("$meta_stretch", "$second_pass")
        .assert_variant("$meta_stretch", 1)
        .assert_parent("$meta_stretch_reply", "$meta_stretch")
        .assert_variant("$meta_stretch_reply", 1)
        .assert_parent("$meta_ownership", "$meta_stretch")
        .assert_variant("$meta_ownership", 2);

    // GET persistence: the same two sparse entries; the deleted node is gone.
    forest.assert_persisted_bvcv(&[("$root_user", 2), ("$meta_stretch", 2)]);
    forest.assert_absent("$root_assistant");
}

/// 5. Reparenting delete replayed during grow: meta_ownership is deleted; its
///    child prove_ownership reattaches onto meta_stretch at variant 2
///    (meta_stretch_reply is v1 → max_other = 1, k = 1 → 2); the view
///    repoints through the deleted node (bvcv[meta_stretch] = 2). A chat AFTER
///    the delete proves grow continues correctly over the restructured
///    CreatedTree mirror (9 messages total).
#[tokio::test]
async fn test_delete_reparent() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Delete Reparent")
                .chat(ChatOp {
                    target: "$meta_ownership",
                    message: "How do I prove I can own the platform end to end?",
                    user: "$prove_ownership",
                    assy: "$prove_ownership_reply",
                })
                .delete("$meta_ownership", DeleteMode::Single)
                .chat(ChatOp {
                    target: "$prove_ownership_reply",
                    message: "What would you lead with in the Meta interview?",
                    user: "$meta_interview",
                    assy: "$meta_interview_reply",
                }),
        )
        .await;

    forest.assert_node_count(9);
    let tree = forest.first_tree();

    // $meta_ownership is gone; reparent math: prove_ownership → (meta_stretch,
    // v2); prove_ownership_reply → (prove_ownership, v1).
    forest.assert_absent("$meta_ownership");
    tree.assert_parent("$prove_ownership", "$meta_stretch")
        .assert_variant("$prove_ownership", 2)
        .assert_parent("$prove_ownership_reply", "$prove_ownership")
        .assert_variant("$prove_ownership_reply", 1);

    // Persisted bvcv: meta_stretch repointed to prove_ownership's new variant
    // (2).
    forest.assert_persisted_bvcv(&[("$root_user", 2), ("$meta_stretch", 2)]);
}
