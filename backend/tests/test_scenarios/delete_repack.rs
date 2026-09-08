//! Delete repack: verify that deleting a lower-numbered sibling whose
//! children are reparented does not leave a HOLE in the parent's variant
//! numbering. Before the fix, reparented children landed at `max_other + k`
//! (above all of P's surviving children), so deleting variant 1 left P's
//! children at {2, 3} — a permanent hole at 1 that the frontend badge (which
//! assumes dense 1..N) cannot navigate to. The fix repacks ALL of P's
//! children (survivors first, then reparented, in variant order) to dense
//! 1..N and remaps P's post-op bvcv entry to the viewed child's new dense
//! variant (subsuming the old repoint rule).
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
//! root_assistant (v1) reparents its child why_working onto root_user.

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
        })
        .branch(BranchOp {
            target: "$root_assistant",
            assy: "$second_take",
            content: "Second take, and I'd flip it: a real retreat — the roadmap work fits any week, but the team just survived a launch and needs the distance more than the deliverable.",
        })
}

/// 1. Survivor-viewed hole: delete root_assistant (v1) while the view runs
///    through second_take (v2). why_working reparents onto root_user; the
///    repack must make root_user's children dense — second_take at v1,
///    why_working at v2 — with no hole at v1, and bvcv[root_user] must
///    repoint to the viewed survivor's NEW dense variant (1).
#[tokio::test]
async fn test_delete_repack_survivor_viewed() {
    let forest = Forest::fresh()
        .await
        .grow(base_spec("Delete Repack Survivor Viewed").delete("$root_assistant", DeleteMode::Single))
        .await;

    let tree = forest.first_tree();

    // 4 messages remain (5 - root_assistant); its child why_working
    // reparented onto root_user.
    assert_eq!(tree.message_count(), 4, "one message should be deleted");
    forest.assert_absent("$root_assistant");

    // Dense repack: second_take (the survivor) → v1, why_working (the
    // reparented child) → v2. No hole at v1.
    tree.assert_parent("$second_take", "$root_user")
        .assert_variant("$second_take", 1)
        .assert_parent("$why_working", "$root_user")
        .assert_variant("$why_working", 2)
        .assert_parent("$why_working_reply", "$why_working")
        .assert_variant("$why_working_reply", 1);

    // Post-op dense bvcv: root_user views the survivor second_take (now v1);
    // why_working views why_working_reply (v1). second_take is a leaf.
    forest.assert_persisted_bvcv(&[
        ("$root_user", 1),
        ("$why_working", 1),
    ]);
}

/// 2. Viewed-sibling-deleted hole (repoint subsumed): navigate the view
///    through root_assistant (v1), then delete it. why_working reparents onto
///    root_user; the repack makes second_take → v1, why_working → v2, and the
///    repoint lands on the reparented child's NEW dense variant (2).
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

    // 4 messages remain (5 - root_assistant); why_working reparented.
    assert_eq!(tree.message_count(), 4, "one message should be deleted");
    forest.assert_absent("$root_assistant");

    // Dense repack: second_take → v1, why_working → v2. No hole at v1.
    tree.assert_parent("$second_take", "$root_user")
        .assert_variant("$second_take", 1)
        .assert_parent("$why_working", "$root_user")
        .assert_variant("$why_working", 2)
        .assert_parent("$why_working_reply", "$why_working")
        .assert_variant("$why_working_reply", 1);

    // Post-op dense bvcv: root_user views the reparented child why_working
    // (now v2 — the subsumed repoint); why_working views why_working_reply
    // (v1). second_take is a leaf.
    forest.assert_persisted_bvcv(&[
        ("$root_user", 2),
        ("$why_working", 1),
    ]);
}
