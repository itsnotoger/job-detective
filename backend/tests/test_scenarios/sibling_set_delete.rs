//! Sibling-set delete: verify the public DELETE API's `delete_sibling_set`
//! modifier — the target's whole sibling set (every child of the target's
//! parent P) is deleted *together with each child's descendant subtree*.
//! P is left as a leaf (its survivor set is empty), so P's bvcv entry is
//! dropped and every deleted node's key is removed from the dense map.
//!
//! All cases are SPEC steps (`.delete(…, DeleteMode::SiblingSet)`) replayed
//! over the public API during grow:
//! - on the viewed sibling (second_take): the whole set
//!   {root_assistant, second_take} and everything below them is deleted;
//!   root_user is left as a leaf, so the persisted dense map is empty.
//! - on a NON-viewed sibling (root_assistant): identical — sibling-set mode
//!   deletes all of root_user's children (and their subtrees) regardless of
//!   which child is the target.
//! - a viewed leaf sibling (why_distance_reply): the sibling-set delete of
//!   why_distance_reply *succeeds* — P = why_distance loses both its children
//!   and becomes a leaf, its bvcv entry dropped. (This was the case the old
//!   "cannot delete viewed leaf" guard wrongly rejected.)
//! - on a non-root parent's children (why_distance_reply +
//!   distance_is_planning): distance_is_planning carries a fresh subtree
//!   (how_to_frame, how_to_frame_reply); the whole set and that subtree are
//!   deleted, leaving why_distance a leaf.
//!
//! The root-target 400 is covered by `test_delete_viewed_leaf_and_root` in
//! edit_delete_bvcv.rs.
//!
//! Base tree (8 messages), grown per case (parallel-test isolation):
//!
//!   root_user (v1)
//!   "We're planning the team offsite for October — what should it be?"
//!   ├── root_assistant (v1)  ── chat ──► why_working (v1) ── chat ──► why_working_reply (v1)
//!   │   "First take: a working offsite — one retreat day, then a week of the roadmap work you can't do in the office."
//!   │   "Why a working offsite instead of a pure retreat?"
//!   └── second_take (v2)  [branch of root_assistant]
//!       "Second take, and I'd flip it: a real retreat — the roadmap work fits any week, but the team just survived a launch and needs the distance more than the deliverable."
//!       └── why_distance (v1, user)
//!           "Why the distance when the roadmap owners need the offsite to plan?"
//!           ├── why_distance_reply (v1, assy)  [leaf]
//!           └── distance_is_planning (v2, assy)  [branch of why_distance_reply]  [leaf, viewed]
//!               "Because the retreat is where the planning happens — a week of distance is how they actually decide what to build, not a break from it."
//!
//! Tracked bvcv after the base grow (dense: every node with ≥1 child
//! carries an entry, including =1 entries — keys are role-agnostic):
//! { root_user: 2, root_assistant: 1, why_working: 1, second_take: 1,
//! why_distance: 2 }; the viewed path ends at distance_is_planning. Label
//! resolution is a strict label→ID map; content strings are unconstrained.

use crate::testkit::{BranchOp, ChatOp, DeleteMode, Forest, ForestAssert, ForestGrow, TreeSpec};

/// The base spec shared by all cases (8 messages; see module docs for the
/// tree shape).
fn base_spec(name: &str) -> TreeSpec {
    TreeSpec::new(name)
        .root_user("We're planning the team offsite for October — what should it be?")
        .root_assy("First take: a working offsite — one retreat day, then a week of the roadmap work you can't do in the office.")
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

/// The shared end state of cases 1 and 2: every child of root_user and its
/// whole subtree is deleted, so only root_user remains (a leaf) and the
/// persisted dense map is empty.
fn assert_all_children_deleted(forest: &Forest) {
    let tree = forest.first_tree();

    // 1 message remains (8 - all seven descendants of root_user).
    assert_eq!(tree.message_count(), 1, "all of root_user's children and their subtrees should be deleted");

    // The deleted top-level siblings are gone.
    forest.assert_absent("$root_assistant").assert_absent("$second_take");

    // root_user is now a leaf → no bvcv entry; every deleted node's key is
    // removed → the persisted dense map is empty.
    forest.assert_persisted_bvcv(&[]);
}

/// 1. Sibling-set delete on the viewed sibling (second_take): the whole set
///    {root_assistant, second_take} and every descendant below them is
///    deleted; root_user is left as a leaf with an empty dense map.
#[tokio::test]
async fn test_sibling_set_delete_all_children() {
    let forest = Forest::fresh()
        .await
        .grow(base_spec("Sibling Set Delete All Children").delete("$second_take", DeleteMode::SiblingSet))
        .await;

    assert_all_children_deleted(&forest);
}

/// 2. Sibling-set delete where the target is NOT the viewed sibling:
///    target root_assistant (v1), view runs through second_take (v2) —
///    sibling-set mode deletes all of root_user's children (and their
///    subtrees) regardless of target. Same end state as case 1.
#[tokio::test]
async fn test_sibling_set_target_not_viewed() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Sibling Set Target Not Viewed").delete("$root_assistant", DeleteMode::SiblingSet),
        )
        .await;

    assert_all_children_deleted(&forest);
}

/// 3. Viewed leaf sibling now SUCCEEDS: switch the view to run through
///    why_distance_reply (bvcv[why_distance] = 1); the sibling-set delete of
///    why_distance_reply removes both of why_distance's children
///    (why_distance_reply, distance_is_planning — both leaves). why_distance
///    becomes a leaf, so its bvcv entry is dropped. This was the case the old
///    "cannot delete viewed leaf" guard wrongly rejected.
#[tokio::test]
async fn test_sibling_set_viewed_leaf_succeeds() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Sibling Set Viewed Leaf Succeeds")
                // Switch the view to run through why_distance_reply (source =
                // the viewed child, distance_is_planning): bvcv[why_distance] = 1,
                // so why_distance_reply is the viewed leaf.
                .switch_sibling("$distance_is_planning", 1)
                .delete("$why_distance_reply", DeleteMode::SiblingSet),
        )
        .await;

    // 6 messages remain (8 - why_distance_reply - distance_is_planning).
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 6, "both of why_distance's children should be deleted");
    forest.assert_absent("$why_distance_reply").assert_absent("$distance_is_planning");

    // why_distance is now a leaf → its bvcv entry is dropped; the rest of the
    // map is untouched. Exact equality pins the complete dense key set.
    forest.assert_persisted_bvcv(&[
        ("$root_user", 2),
        ("$root_assistant", 1),
        ("$why_working", 1),
        ("$second_take", 1),
    ]);
}

/// 4. Non-root parent with a live subtree: chat into distance_is_planning so
///    it carries a descendant subtree (how_to_frame, how_to_frame_reply); the
///    sibling-set delete of distance_is_planning removes both of
///    why_distance's children *and* that whole subtree, leaving why_distance
///    a leaf with its bvcv entry dropped.
#[tokio::test]
async fn test_sibling_set_nonroot_parent() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Sibling Set Nonroot Parent")
                .chat(ChatOp {
                    target: "$distance_is_planning",
                    message: "So how do I frame it so it doesn't read as a vacation?",
                    user: "$how_to_frame",
                    assy: "$how_to_frame_reply",
                    tools: Vec::new(),
                })
                .delete("$distance_is_planning", DeleteMode::SiblingSet),
        )
        .await;

    // 6 messages remain (10 - why_distance_reply - distance_is_planning -
    // how_to_frame - how_to_frame_reply).
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 6, "both of why_distance's children and their subtrees should be deleted");
    forest
        .assert_absent("$why_distance_reply")
        .assert_absent("$distance_is_planning")
        .assert_absent("$how_to_frame")
        .assert_absent("$how_to_frame_reply");

    // why_distance is now a leaf → its bvcv entry is dropped; the rest of the
    // map is untouched. Exact equality pins the complete dense key set.
    forest.assert_persisted_bvcv(&[
        ("$root_user", 2),
        ("$root_assistant", 1),
        ("$why_working", 1),
        ("$second_take", 1),
    ]);
}
