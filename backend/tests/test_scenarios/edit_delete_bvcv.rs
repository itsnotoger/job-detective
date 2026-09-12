//! Edit/Delete bvcv: verify the public edit (PUT) and delete (DELETE) APIs
//! carry and validate the bvcv contract.
//!
//! All cases are spec-level (replayed over the public API during grow,
//! including the 400 negatives via expect-edit/delete-rejected steps):
//! - edit persists the new content and leaves the tree fully navigable
//!   (a branch AFTER the edit succeeds).
//! - edit rejects a target off the viewed path with a 400 ("does not match
//!   child's variant"), leaving the tree unchanged.
//! - delete of the viewed leaf now SUCCEEDS (subtree-delete clamps the view to
//!   a survivor); deleting the root with children is still rejected with a 400
//!   ("cannot delete root message").
//! - delete of a non-viewed leaf succeeds; the parent's surviving children
//!   repack to dense and the view clamps to the viewed survivor.
//! - subtree-delete: the deleted node's whole subtree is removed, the view
//!   clamps to a live survivor, and a chat AFTER the delete proves grow
//!   continues correctly over the restructured mirror.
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
            tools: Vec::new(),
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

/// 3. Viewed leaf delete now SUCCEEDS, then the root is rejected: while
///    viewing root_assistant (the viewed leaf), deleting it removes it and
///    repacks second_take (v2 → v1), clamping bvcv[root_user] to 1; then
///    deleting the root (which now has the child second_take) is rejected
///    ("cannot delete root message"), leaving the tree unchanged by the
///    second attempt.
#[tokio::test]
async fn test_delete_viewed_leaf_then_root_rejected() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Delete Viewed Leaf Then Root Rejected")
                // View root_assistant (source = the viewed child, second_take):
                // it becomes the viewed leaf.
                .switch_sibling("$second_take", 1)
                // Subtree-delete of the viewed leaf now succeeds: root_assistant
                // is a leaf, so S = {root_assistant}; second_take (v2) repacks to
                // v1 and the view clamps to it.
                .delete("$root_assistant", DeleteMode::Single)
                // The root now has the child second_take — no parent to attach
                // it to.
                .expect_delete_rejected(
                    "$root_user",
                    DeleteMode::Single,
                    "cannot delete root message",
                ),
        )
        .await;

    // 5 messages: the first delete removed root_assistant; the rejected root
    // delete leaves no trace.
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 5, "one message should be deleted");
    forest.assert_absent("$root_assistant");

    // second_take repacked to v1 (the sole survivor of root_user); its subtree
    // is intact.
    tree.assert_parent("$second_take", "$root_user")
        .assert_variant("$second_take", 1)
        .assert_parent("$why_distance", "$second_take")
        .assert_variant("$why_distance", 1)
        .assert_parent("$why_distance_reply", "$why_distance")
        .assert_variant("$why_distance_reply", 1)
        .assert_parent("$distance_is_planning", "$why_distance")
        .assert_variant("$distance_is_planning", 2);

    // Persisted bvcv: the successful delete clamped root_user to second_take's
    // new variant (1); the rejected root delete leaves no trace.
    forest.assert_persisted_bvcv(&[
        ("$root_user", 1),
        ("$second_take", 1),
        ("$why_distance", 2),
    ]);
}

/// 4. Delete a non-viewed leaf → 2xx: root_assistant (v1) is not the viewed
///    child (bvcv[root_user] = 2 == second_take), so the delete succeeds; 5
///    messages remain. root_assistant is a leaf, so S = {root_assistant}; the
///    sole survivor second_take repacks v2 → v1 and the view (which already ran
///    through second_take) clamps to its new variant.
#[tokio::test]
async fn test_delete_nonviewed_leaf() {
    let forest = Forest::fresh()
        .await
        .grow(base_spec("Delete Nonviewed Leaf").delete("$root_assistant", DeleteMode::Single))
        .await;

    // 5 messages remain; second_take's subtree is intact.
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 5, "one message should be deleted");

    // second_take repacked to v1 (the sole survivor of root_user); its subtree
    // is intact.
    tree.assert_parent("$second_take", "$root_user")
        .assert_variant("$second_take", 1)
        .assert_parent("$why_distance", "$second_take")
        .assert_variant("$why_distance", 1)
        .assert_parent("$why_distance_reply", "$why_distance")
        .assert_variant("$why_distance_reply", 1)
        .assert_parent("$distance_is_planning", "$why_distance")
        .assert_variant("$distance_is_planning", 2);

    // Persisted bvcv: root_user clamped to second_take's new variant (1).
    forest.assert_persisted_bvcv(&[
        ("$root_user", 1),
        ("$second_take", 1),
        ("$why_distance", 2),
    ]);
    forest.assert_absent("$root_assistant");
}

/// 5. Subtree-delete replayed during grow: distance_is_planning is deleted
///    together with its whole descendant subtree (how_to_frame,
///    how_to_frame_reply). why_distance's sole survivor why_distance_reply
///    stays at v1, so bvcv[why_distance] clamps 2 → 1. A chat AFTER the delete
///    (into the survivor why_distance_reply) proves grow continues correctly
///    over the restructured CreatedTree mirror (7 messages total).
#[tokio::test]
async fn test_delete_subtree_then_continue() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Delete Subtree Then Continue")
                .chat(ChatOp {
                    target: "$distance_is_planning",
                    message: "So how do I frame it so it doesn't read as a vacation?",
                    user: "$how_to_frame",
                    assy: "$how_to_frame_reply",
                    tools: Vec::new(),
                })
                .delete("$distance_is_planning", DeleteMode::Single)
                .chat(ChatOp {
                    target: "$why_distance_reply",
                    message: "And what's the subject line of the invite?",
                    user: "$invite_line",
                    assy: "$invite_line_reply",
                    tools: Vec::new(),
                }),
        )
        .await;

    // 7 messages: 6 base + 2 (pre-delete chat) - 3 (deleted subtree) + 2
    // (post-delete chat) = 7.
    forest.assert_node_count(7);
    let tree = forest.first_tree();

    // $distance_is_planning and its whole subtree are gone.
    forest
        .assert_absent("$distance_is_planning")
        .assert_absent("$how_to_frame")
        .assert_absent("$how_to_frame_reply");

    // why_distance's sole survivor why_distance_reply stays at v1; the
    // post-delete chat continued from it.
    tree.assert_parent("$why_distance_reply", "$why_distance")
        .assert_variant("$why_distance_reply", 1)
        .assert_parent("$invite_line", "$why_distance_reply")
        .assert_variant("$invite_line", 1)
        .assert_parent("$invite_line_reply", "$invite_line")
        .assert_variant("$invite_line_reply", 1);

    // Persisted bvcv: the delete clamped why_distance to its survivor
    // why_distance_reply (1); the post-delete chat added why_distance_reply → 1
    // and invite_line → 1.
    forest.assert_persisted_bvcv(&[
        ("$root_user", 2),
        ("$second_take", 1),
        ("$why_distance", 1),
        ("$why_distance_reply", 1),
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
