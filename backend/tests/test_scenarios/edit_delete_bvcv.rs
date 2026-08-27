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
//! - delete of a non-viewed leaf succeeds; the persisted dense bvcv is
//!   unchanged.
//! - reparenting delete: the deleted node's child reattaches onto the
//!   grandparent with deterministic variant math, the view repoints through
//!   the deleted node, and a chat AFTER the delete proves grow continues
//!   correctly over the restructured mirror.
//!
//! Base tree (6 messages), grown per case (parallel-test isolation):
//!
//!   root_user (v1)
//!   "We're planning the team offsite for October — what should it be?"
//!   ├── root_assistant (v1)  [leaf]
//!   │   "First take: a working offsite — one retreat day, then a week of the roadmap work you can't do in the office."
//!   └── second_take (v2)  [branch of root_assistant]
//!       "Second take, and I'd flip it: a real retreat — the roadmap work fits any week, but the team just survived a launch and needs the distance more than the deliverable."
//!       └── why_distance (v1, user)
//!           "Why the distance when the roadmap owners need the offsite to plan?"
//!           ├── why_distance_reply (v1, assy)  [leaf]
//!           └── distance_is_planning (v2, assy)  [branch of why_distance_reply]  [leaf]
//!               "Because the retreat is where the planning happens — a week of distance is how they actually decide what to build, not a break from it."
//!
//! After the base spec the tracked bvcv (dense: every node with ≥1 child
//! carries an entry, including =1 entries — keys are role-agnostic) is
//! { root_user: 2, second_take: 1, why_distance: 2 }, and the viewed path
//! ends at distance_is_planning. Label resolution is a strict label→ID map;
//! content strings are unconstrained.

use crate::testkit::{BranchOp, ChatOp, DeleteMode, Forest, ForestAssert, ForestGrow, TreeSpec};

/// The base spec shared by all cases (6 messages; see module docs for the
/// tree shape).
fn base_spec(name: &str) -> TreeSpec {
    TreeSpec::new(name)
        .root_user("We're planning the team offsite for October — what should it be?")
        .root_assy("First take: a working offsite — one retreat day, then a week of the roadmap work you can't do in the office.")
        .branch(BranchOp {
            target: "$root_assistant",
            assy: "$second_take",
            content: "Second take, and I'd flip it: a real retreat — the roadmap work fits any week, but the team just survived a launch and needs the distance more than the deliverable.",
        })
        .chat(ChatOp {
            target: "$second_take",
            message: "Why the distance when the roadmap owners need the offsite to plan?",
            user: "$why_distance",
            assy: "$why_distance_reply",
        })
        .branch(BranchOp {
            target: "$why_distance_reply",
            assy: "$distance_is_planning",
            content: "Because the retreat is where the planning happens — a week of distance is how they actually decide what to build, not a break from it.",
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
                .root_user("We're planning the team offsite for October.")
                .root_assy("First take: a working offsite — one retreat day, then a week of the roadmap work you can't do in the office.")
                .edit(
                    "$root_user",
                    "We're planning the team offsite for October — what should it be?",
                )
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$second_take",
                    content: "Second take, and I'd flip it: a real retreat — the roadmap work fits any week, but the team just survived a launch and needs the distance more than the deliverable.",
                }),
        )
        .await;

    forest.assert_node_count(3);
    let tree = forest.first_tree();

    // The edit persisted via the public PUT (checked directly — stronger
    // than inferring through the mock's echo).
    tree.assert_content("$root_user", "what should it be?");

    // The post-edit branch: second_take is a sibling of root_assistant under
    // root_user.
    tree.assert_parent("$second_take", "$root_user").assert_variant("$second_take", 2);
    // The branch reply echoes the branch node's declared content (mock).
    forest.assert_reply_contains("$second_take", "I'd flip it");

    // Persisted bvcv: the branch moved the view to second_take (v2) — exactly
    // one entry.
    forest.assert_persisted_bvcv(&[("$root_user", 2)]);
}

/// 2. Edit on the viewed path → 2xx, then off the viewed path → 400: the
///    on-path edit of second_take persists ("Second take, revised: …"); after
///    re-viewing root_assistant, second_take is off the active path and the
///    same edit is rejected with "does not match child's variant", leaving the
///    tree unchanged (6 messages, second_take's new content intact).
#[tokio::test]
async fn test_edit_on_and_off_path() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Edit On And Off Path")
                // second_take is on the viewed path (root_user → second_take →
                // why_distance → distance_is_planning);
                // payload {root_user: 2} passes the up-walk.
                .edit(
                    "$second_take",
                    "Second take, revised: I'd flip it — a real retreat, and the roadmap work can wait a week; the distance is the point, not the deliverable.",
                )
                // Re-view root_assistant (source = the viewed child,
                // second_take): second_take is now OFF the active path.
                .switch_sibling("$second_take", 1)
                .expect_edit_rejected(
                    "$second_take",
                    "Second take, revised: I'd flip it — a real retreat, and the roadmap work can wait a week; the distance is the point, not the deliverable.",
                    "does not match child's variant",
                ),
        )
        .await;

    // Tree unchanged by the rejected attempt: 6 messages, second_take carries
    // the content the positive edit persisted.
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 6, "tree should still have 6 messages");
    tree.assert_content("$second_take", "Second take, revised: I'd flip it — a real retreat, and the roadmap work can wait a week; the distance is the point, not the deliverable.");

    // Persisted bvcv: the positive edit is the last EDIT (it persists its
    // dense payload verbatim); the navigation and the rejected attempt leave
    // no trace. Every node with ≥1 child is present, including second_take → 1.
    forest.assert_persisted_bvcv(&[
        ("$root_user", 2),
        ("$second_take", 1),
        ("$why_distance", 2),
    ]);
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
                // View root_assistant (source = the viewed child, second_take):
                // it is the viewed leaf, with nothing to fall back to.
                .switch_sibling("$second_take", 1)
                .expect_delete_rejected(
                    "$root_assistant",
                    DeleteMode::Single,
                    "navigate to a different sibling",
                )
                // The root has children (root_assistant, second_take) — no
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

    // Persisted bvcv: the base spec's last EDIT (its dense payload); both
    // rejected attempts leave no trace.
    forest.assert_persisted_bvcv(&[
        ("$root_user", 2),
        ("$second_take", 1),
        ("$why_distance", 2),
    ]);
}

/// 4. Delete a non-viewed leaf → 2xx: root_assistant (v1) is not the viewed
///    child (bvcv[root_user] = 2 == second_take), so the delete succeeds; 5
///    messages remain, second_take's subtree is intact, and the persisted
///    dense bvcv is unchanged (deleting a leaf removes no bvcv keys).
#[tokio::test]
async fn test_delete_nonviewed_leaf() {
    let forest = Forest::fresh()
        .await
        .grow(base_spec("Delete Nonviewed Leaf").delete("$root_assistant", DeleteMode::Single))
        .await;

    // 5 messages remain; second_take's subtree is intact.
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 5, "one message should be deleted");
    tree.assert_parent("$second_take", "$root_user")
        .assert_variant("$second_take", 2)
        .assert_parent("$why_distance", "$second_take")
        .assert_variant("$why_distance", 1)
        .assert_parent("$why_distance_reply", "$why_distance")
        .assert_variant("$why_distance_reply", 1)
        .assert_parent("$distance_is_planning", "$why_distance")
        .assert_variant("$distance_is_planning", 2);

    // GET persistence: the same three dense entries; the deleted node is gone.
    forest.assert_persisted_bvcv(&[
        ("$root_user", 2),
        ("$second_take", 1),
        ("$why_distance", 2),
    ]);
    forest.assert_absent("$root_assistant");
}

/// 5. Reparenting delete replayed during grow: distance_is_planning is
///    deleted; its child how_to_frame reattaches onto why_distance at variant
///    2 (why_distance_reply is v1 → max_other = 1, k = 1 → 2); the view
///    repoints through the deleted node (bvcv[why_distance] = 2). A chat AFTER
///    the delete proves grow continues correctly over the restructured
///    CreatedTree mirror (9 messages total).
#[tokio::test]
async fn test_delete_reparent() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Delete Reparent")
                .chat(ChatOp {
                    target: "$distance_is_planning",
                    message: "So how do I frame it so it doesn't read as a vacation?",
                    user: "$how_to_frame",
                    assy: "$how_to_frame_reply",
                })
                .delete("$distance_is_planning", DeleteMode::Single)
                .chat(ChatOp {
                    target: "$how_to_frame_reply",
                    message: "And what's the subject line of the invite?",
                    user: "$invite_line",
                    assy: "$invite_line_reply",
                }),
        )
        .await;

    forest.assert_node_count(9);
    let tree = forest.first_tree();

    // $distance_is_planning is gone; reparent math: how_to_frame → (why_distance,
    // v2); how_to_frame_reply → (how_to_frame, v1).
    forest.assert_absent("$distance_is_planning");
    tree.assert_parent("$how_to_frame", "$why_distance")
        .assert_variant("$how_to_frame", 2)
        .assert_parent("$how_to_frame_reply", "$how_to_frame")
        .assert_variant("$how_to_frame_reply", 1);

    // Persisted bvcv: the post-op dense map — why_distance repointed to
    // how_to_frame's new variant (2), and the post-delete chat added the
    // how_to_frame_reply → 1 and invite_line → 1 entries.
    forest.assert_persisted_bvcv(&[
        ("$root_user", 2),
        ("$second_take", 1),
        ("$why_distance", 2),
        ("$how_to_frame", 1),
        ("$how_to_frame_reply", 1),
        ("$invite_line", 1),
    ]);
}

/// 6. Chat on a non-leaf → 400 "is not a leaf node": second_take is on the
///    viewed path and has a child (why_distance), so the leaf check rejects
///    the attempt before the bvcv up-walk; the tree and persisted bvcv are
///    unchanged.
#[tokio::test]
async fn test_chat_rejected_non_leaf() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Chat Rejected Non Leaf")
                // second_take is on the viewed path (root_user → second_take
                // → why_distance → distance_is_planning) and is NOT a leaf —
                // the leaf check fires before the up-walk.
                .expect_chat_rejected(
                    "$second_take",
                    "What if the roadmap owners push back on a retreat?",
                    "is not a leaf node",
                ),
        )
        .await;

    // Tree unchanged: 6 messages.
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 6, "tree should be unchanged (6 messages)");

    // Persisted bvcv: the base spec's last EDIT (its dense payload); the
    // rejected attempt leaves no trace.
    forest.assert_persisted_bvcv(&[
        ("$root_user", 2),
        ("$second_take", 1),
        ("$why_distance", 2),
    ]);
}

/// 7. Chat on an off-path leaf → 400 "does not match child's variant":
///    root_assistant (v1) is a leaf, but it is NOT the viewed child of
///    root_user (viewed = second_take, v2) — the up-walk rejects the
///    mismatch; the tree and persisted bvcv are unchanged.
#[tokio::test]
async fn test_chat_rejected_off_path() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Chat Rejected Off Path")
                // root_assistant (v1) is a leaf but off the viewed path —
                // bvcv[root_user] = 2 (second_take), so the up-walk rejects.
                .expect_chat_rejected(
                    "$root_assistant",
                    "What if the roadmap owners push back on a retreat?",
                    "does not match child's variant",
                ),
        )
        .await;

    // Tree unchanged: 6 messages.
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 6, "tree should be unchanged (6 messages)");

    // Persisted bvcv: unchanged — the rejected attempt leaves no trace.
    forest.assert_persisted_bvcv(&[
        ("$root_user", 2),
        ("$second_take", 1),
        ("$why_distance", 2),
    ]);
}

/// 8. Branch on an off-path leaf → 400 "does not match child's variant":
///    root_assistant (v1) is a leaf but off the viewed path (bvcv[root_user]
///    = 2) — the branch up-walk rejects the mismatch before any sibling
///    INSERT; the tree and persisted bvcv are unchanged.
#[tokio::test]
async fn test_branch_rejected_off_path() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Branch Rejected Off Path")
                // root_assistant (v1) is a leaf but off the viewed path —
                // the up-walk rejects before the sibling INSERT.
                .expect_branch_rejected(
                    "$root_assistant",
                    "does not match child's variant",
                ),
        )
        .await;

    // Tree unchanged: 6 messages.
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 6, "tree should be unchanged (6 messages)");

    // Persisted bvcv: unchanged — the rejected attempt leaves no trace.
    forest.assert_persisted_bvcv(&[
        ("$root_user", 2),
        ("$second_take", 1),
        ("$why_distance", 2),
    ]);
}

/// 9. Branch on a non-assistant target → 400 "branch target must be an
///    assistant message": the root user message cannot be branched — the
///    role guard rejects it before any LLM call or write; the tree and
///    persisted bvcv are unchanged.
#[tokio::test]
async fn test_branch_rejected_non_assistant() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Branch Rejected Non Assistant")
                // root_user is on the viewed path but its role is "user" —
                // the role guard rejects it (a second root / assistant→assistant
                // edge is impossible).
                .expect_branch_rejected(
                    "$root_user",
                    "branch target must be an assistant message",
                ),
        )
        .await;

    // Tree unchanged: 6 messages.
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 6, "tree should be unchanged (6 messages)");

    // Persisted bvcv: unchanged — the rejected attempt leaves no trace.
    forest.assert_persisted_bvcv(&[
        ("$root_user", 2),
        ("$second_take", 1),
        ("$why_distance", 2),
    ]);
}
