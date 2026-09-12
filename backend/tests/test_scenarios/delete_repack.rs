//! Subtree-delete repack: verify that deleting a node removes it and its
//! whole descendant subtree, and that the parent's surviving children repack
//! to dense 1..M with no hole in the variant numbering.
//!
//! Before this fix, delete was a *reparenting* delete: it re-attached the
//! deleted node's children to the grandparent. That both left a hole in the
//! numbering when the deleted slot was never reused, and stranded the view on
//! a reparented descendant when the deleted sibling was the one the view ran
//! through. Subtree-delete deletes the whole subtree and repacks the
//! survivors, so the numbering is always dense and the view clamps to a live
//! survivor.
//!
//! Base tree (5 messages), grown per case (parallel-test isolation):
//!
//!   root_user (v1)
//!   "We're planning the team offsite for October — what should it be?"
//!   ├── root_assistant (v1)
//!   │   "First take: a working offsite — one retreat day, then a week of the roadmap work you can't do in the office."
//!   │   └── why_working (v1)  ── chat ──► why_working_reply (v1)
//!   │       "Why a working offsite instead of a pure retreat?"
//!   └── second_take (v2)  [branch of root_assistant]
//!       "Second take, and I'd flip it: a real retreat — the roadmap work fits any week, but the team just survived a launch and needs the distance more than the deliverable."
//!
//! Tracked bvcv after the base grow (dense): { root_user: 2, root_assistant:
//! 1, why_working: 1 }; the view runs through second_take (a leaf). Deleting
//! root_assistant removes it and its whole subtree (why_working,
//! why_working_reply); root_user's only survivor is second_take.

use crate::testkit::{BranchOp, ChatOp, DeleteMode, Forest, ForestAssert, ForestGrow, TreeSpec};

/// The base spec shared by both cases (5 messages; see module docs for the
/// tree shape). root_user has two children — root_assistant (v1, with a
/// subtree) and second_take (v2, a leaf); the view runs through second_take.
fn base_spec(name: &str) -> TreeSpec {
    TreeSpec::new(name)
        .root_user("We're planning the team offsite for October — what should it be?")
        .root_assy(
            "First take: a working offsite — one retreat day, then a week of the roadmap work you can't do in the office.",
        )
        .chat(ChatOp {
            target: "$root_assistant",
            message: "Why a working offsite instead of a pure retreat?",
            user: "$why_working",
            assy: "$why_working_reply",
            tools: Vec::new(),
        })
        .branch(BranchOp {
            target: "$root_assistant",
            assy: "$second_take",
            content: "Second take, and I'd flip it: a real retreat — the roadmap work fits any week, but the team just survived a launch and needs the distance more than the deliverable.",
        })
}

/// 1. Survivor-viewed repack: delete root_assistant (v1) while the view runs
///    through second_take (v2). root_assistant's whole subtree (why_working,
///    why_working_reply) is deleted; root_user's only survivor is second_take,
///    which repacks to v1. bvcv[root_user] must point at second_take's new
///    dense variant (1).
#[tokio::test]
async fn test_delete_repack_survivor_viewed() {
    let forest = Forest::fresh()
        .await
        .grow(base_spec("Delete Repack Survivor Viewed").delete("$root_assistant", DeleteMode::Single))
        .await;

    let tree = forest.first_tree();

    // 2 messages remain (5 - root_assistant - why_working - why_working_reply).
    assert_eq!(tree.message_count(), 2, "root_assistant's whole subtree should be deleted");
    forest.assert_absent("$root_assistant");
    forest.assert_absent("$why_working");
    forest.assert_absent("$why_working_reply");

    // Dense repack: second_take (the sole survivor) → v1 under root_user.
    tree.assert_parent("$second_take", "$root_user")
        .assert_variant("$second_take", 1);

    // Post-op dense bvcv: root_user views its only survivor second_take (v1).
    // second_take is a leaf → no entry.
    forest.assert_persisted_bvcv(&[("$root_user", 1)]);
}

/// 2. Viewed-sibling-deleted clamp: navigate the view through root_assistant
///    (v1), then delete it. root_assistant's whole subtree is deleted and the
///    view clamps to the sole survivor second_take (repacked to v1). This is
///    the case the old "cannot delete viewed leaf" guard wrongly rejected.
#[tokio::test]
async fn test_delete_repack_viewed_sibling_deleted() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Delete Repack Viewed Deleted")
                // Switch the view to run through root_assistant (v1): source
                // second_take is on the active path (the viewed child of
                // root_user); variant 1 selects root_assistant.
                .switch_sibling("$second_take", 1)
                .delete("$root_assistant", DeleteMode::Single),
        )
        .await;

    let tree = forest.first_tree();

    // 2 messages remain (5 - root_assistant's whole subtree).
    assert_eq!(tree.message_count(), 2, "root_assistant's whole subtree should be deleted");
    forest.assert_absent("$root_assistant");
    forest.assert_absent("$why_working");
    forest.assert_absent("$why_working_reply");

    // Dense repack: second_take (the sole survivor) → v1 under root_user.
    tree.assert_parent("$second_take", "$root_user")
        .assert_variant("$second_take", 1);

    // Post-op dense bvcv: root_user views its only survivor second_take (v1),
    // the clamped view. second_take is a leaf → no entry.
    forest.assert_persisted_bvcv(&[("$root_user", 1)]);
}
