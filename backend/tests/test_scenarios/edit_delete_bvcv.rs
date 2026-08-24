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
//!   ├── root_assistant (v1)  [leaf]
//!   └── B (v2)  [branch of root_assistant]
//!       └── B_u (v1, user)
//!           ├── B_a1 (v1, assy)  [leaf]
//!           └── B_a2 (v2, assy)  [branch of B_a1]  [leaf]
//!
//! After the base spec the tracked bvcv (user nodes only — assistant nodes
//! have a single child and carry no bvcv entry) is { root_user: 2, B_u: 2 },
//! and the viewed path ends at B_a2. Content strings are mutually non-prefix
//! so content-prefix label resolution could never collide.

use crate::testkit::{BranchOp, ChatOp, DeleteMode, Forest, ForestAssert, ForestGrow, TreeSpec};

/// The base spec shared by all cases (6 messages; see module docs for the
/// tree shape).
fn base_spec(name: &str) -> TreeSpec {
    TreeSpec::new(name)
        .root_user("Analyze these applications")
        .root_assy("Here are my findings.")
        .branch(BranchOp {
            target: "$root_assistant",
            assy: "$B",
            content: "Second-pass findings.",
        })
        .chat(ChatOp {
            target: "$B",
            message: "Follow up on the second pass",
            user: "$B_u",
            assy: "$B_a1",
        })
        .branch(BranchOp {
            target: "$B_a1",
            assy: "$B_a2",
            content: "Branched findings.",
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
                .root_user("hello")
                .root_assy("mock: hello")
                .edit("$root_user", "hello 2")
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$B",
                    content: "Second-pass findings.",
                }),
        )
        .await;

    forest.assert_node_count(3);
    let tree = forest.first_tree();

    // The edit persisted via the public PUT (checked directly — stronger
    // than inferring through the mock's echo).
    tree.assert_content("$root_user", "hello 2");

    // The post-edit branch: B is a sibling of root_assistant under root_user.
    tree.assert_parent("$B", "$root_user").assert_variant("$B", 2);
    // The branch reply echoes the branch node's declared content (mock).
    forest.assert_reply_contains("$B", "Second-pass findings.");

    // Persisted bvcv: the branch moved the view to B (v2) — exactly one entry.
    forest.assert_persisted_bvcv(&[("$root_user", 2)]);
}

/// 2. Edit on the viewed path → 2xx, then off the viewed path → 400: the
///    on-path edit of B persists ("Edited second-pass findings."); after
///    re-viewing root_assistant, B is off the active path and the same edit
///    is rejected with "does not match child's variant", leaving the tree
///    unchanged (6 messages, B's new content intact).
#[tokio::test]
async fn test_edit_on_and_off_path() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Edit On And Off Path")
                // B is on the viewed path (root_user → B → B_u → B_a2);
                // payload {root_user: 2} passes the up-walk.
                .edit("$B", "Edited second-pass findings.")
                // Re-view root_assistant (source = the viewed child, B): B
                // is now OFF the active path.
                .switch_sibling("$B", 1)
                .expect_edit_rejected(
                    "$B",
                    "Edited second-pass findings.",
                    "does not match child's variant",
                ),
        )
        .await;

    // Tree unchanged by the rejected attempt: 6 messages, B carries the
    // content the positive edit persisted.
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 6, "tree should still have 6 messages");
    tree.assert_content("$B", "Edited second-pass findings.");

    // Persisted bvcv: the positive edit is the last EDIT; the navigation and
    // the rejected attempt leave no trace.
    forest.assert_persisted_bvcv(&[("$root_user", 2), ("$B_u", 2)]);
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
                // View root_assistant (source = the viewed child, B): it is
                // the viewed leaf, with nothing to fall back to.
                .switch_sibling("$B", 1)
                .expect_delete_rejected(
                    "$root_assistant",
                    DeleteMode::Single,
                    "navigate to a different sibling",
                )
                // The root has children (root_assistant, B) — no parent to
                // attach them to.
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
    forest.assert_persisted_bvcv(&[("$root_user", 2), ("$B_u", 2)]);
}

/// 4. Delete a non-viewed leaf → 2xx: root_assistant (v1) is not the viewed
///    child (bvcv[root_user] = 2 == B), so the delete succeeds; 5 messages
///    remain, B's subtree is intact, and the persisted sparse bvcv is
///    unchanged.
#[tokio::test]
async fn test_delete_nonviewed_leaf() {
    let forest = Forest::fresh()
        .await
        .grow(base_spec("Delete Nonviewed Leaf").delete("$root_assistant", DeleteMode::Single))
        .await;

    // 5 messages remain; B's subtree is intact.
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 5, "one message should be deleted");
    tree.assert_parent("$B", "$root_user")
        .assert_variant("$B", 2)
        .assert_parent("$B_u", "$B")
        .assert_variant("$B_u", 1)
        .assert_parent("$B_a1", "$B_u")
        .assert_variant("$B_a1", 1)
        .assert_parent("$B_a2", "$B_u")
        .assert_variant("$B_a2", 2);

    // GET persistence: the same two sparse entries; the deleted node is gone.
    forest.assert_persisted_bvcv(&[("$root_user", 2), ("$B_u", 2)]);
    forest.assert_absent("$root_assistant");
}

/// 5. Reparenting delete replayed during grow: B_a2 is deleted; its child
///    B_a2_u reattaches onto B_u at variant 2 (B_a1 is v1 → max_other = 1,
///    k = 1 → 2); the view repoints through the deleted node (bvcv[B_u] = 2).
///    A chat AFTER the delete proves grow continues correctly over the
///    restructured CreatedTree mirror (9 messages total).
#[tokio::test]
async fn test_delete_reparent() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Delete Reparent")
                .chat(ChatOp {
                    target: "$B_a2",
                    message: "Dig deeper into the branch",
                    user: "$B_a2_u",
                    assy: "$B_a2_s",
                })
                .delete("$B_a2", DeleteMode::Single)
                .chat(ChatOp {
                    target: "$B_a2_s",
                    message: "Keep going",
                    user: "$B_a2_s_u",
                    assy: "$B_a2_s_s",
                }),
        )
        .await;

    forest.assert_node_count(9);
    let tree = forest.first_tree();

    // $B_a2 is gone; reparent math: B_a2_u → (B_u, v2); B_a2_s → (B_a2_u, v1).
    forest.assert_absent("$B_a2");
    tree.assert_parent("$B_a2_u", "$B_u")
        .assert_variant("$B_a2_u", 2)
        .assert_parent("$B_a2_s", "$B_a2_u")
        .assert_variant("$B_a2_s", 1);

    // Persisted bvcv: B_u repointed to B_a2_u's new variant (2).
    forest.assert_persisted_bvcv(&[("$root_user", 2), ("$B_u", 2)]);
}
