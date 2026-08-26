//! Sibling-set delete: verify the public DELETE API's `delete_sibling_set`
//! modifier — the target's whole sibling set (every child of the target's
//! parent P) is deleted and each deleted sibling's children are reattached
//! to P under a single deterministic running counter (reparenting delete).
//!
//! All cases are SPEC steps (`.delete(…, DeleteMode::SiblingSet)`) replayed
//! over the public API during grow, including the 400 negative:
//! - on the viewed sibling (second_take): the whole set
//!   {root_assistant, second_take} is deleted; why_working →
//!   (root_user, v1), why_distance → (root_user, v2) (max_other = 0,
//!   S in variant order); repoint keys off the viewed sibling: second_take,
//!   payload[second_take] = 1 ⇒ C* = why_distance ⇒ root_user → 2.
//! - on a NON-viewed sibling (root_assistant): same end state; sibling-set
//!   mode deletes all of root_user's children regardless of target, and the
//!   repoint reads `payload[second_take] = 1` directly (dense: second_take is
//!   a key because it has a child — there is no default fallback).
//! - a viewed leaf sibling is rejected with "viewed sibling ... is a leaf;
//!   navigate to a different sibling", leaving the tree unchanged. (The
//!   root-target 400 is covered by `test_delete_viewed_leaf_and_root` in
//!   edit_delete_bvcv.rs.)
//! - on a non-root parent's children (why_distance_reply + distance_is_planning):
//!   how_to_frame → (why_distance, v1); the repoint lands on variant 1, which
//!   dense keeps as an explicit why_distance → 1 entry.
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
        })
        .branch(BranchOp {
            target: "$why_distance_reply",
            assy: "$distance_is_planning",
            content: "Because the retreat is where the planning happens — a week of distance is how they actually decide what to build, not a break from it.",
        })
}

/// The shared end state of cases 1 and 2: 6 messages, both siblings gone,
/// children reattached under a single running counter (max_other = 0, S in
/// variant order); the persisted dense map holds exactly the entries for
/// the surviving nodes with ≥1 child.
fn assert_reparent_end_state(forest: &Forest) {
    let tree = forest.first_tree();

    // 6 messages remain (8 - root_assistant - second_take).
    assert_eq!(tree.message_count(), 6, "both siblings should be deleted");

    tree.assert_parent("$why_working", "$root_user")
        .assert_variant("$why_working", 1)
        .assert_parent("$why_working_reply", "$why_working")
        .assert_variant("$why_working_reply", 1)
        .assert_parent("$why_distance", "$root_user")
        .assert_variant("$why_distance", 2)
        .assert_parent("$why_distance_reply", "$why_distance")
        .assert_variant("$why_distance_reply", 1)
        .assert_parent("$distance_is_planning", "$why_distance")
        .assert_variant("$distance_is_planning", 2);

    // Deleted siblings are gone; the persisted dense bvcv holds exactly the
    // entries for the surviving nodes with ≥1 child (why_working and
    // why_distance were reattached under root_user).
    forest.assert_absent("$root_assistant").assert_absent("$second_take");
    forest.assert_persisted_bvcv(&[
        ("$root_user", 2),
        ("$why_working", 1),
        ("$why_distance", 2),
    ]);
}

/// 1. Sibling-set delete on the viewed sibling (second_take): the whole set
///    {root_assistant, second_take} is deleted; why_working →
///    (root_user, v1), why_distance → (root_user, v2); repoint keys off
///    second_take: payload[second_take] = 1 ⇒ C* = why_distance ⇒
///    root_user → 2.
#[tokio::test]
async fn test_sibling_set_reparent_repoint() {
    let forest = Forest::fresh()
        .await
        .grow(base_spec("Sibling Set Reparent Repoint").delete("$second_take", DeleteMode::SiblingSet))
        .await;

    assert_reparent_end_state(&forest);
}

/// 2. Sibling-set delete where the target is NOT the viewed sibling:
///    target root_assistant (v1), view runs through second_take (v2) —
///    the repoint reads `payload[second_take] = 1` directly (dense:
///    second_take is a key because it has a child). Same end state as case 1.
#[tokio::test]
async fn test_sibling_set_target_not_viewed() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Sibling Set Target Not Viewed").delete("$root_assistant", DeleteMode::SiblingSet),
        )
        .await;

    assert_reparent_end_state(&forest);
}

/// 3. Viewed sibling is a leaf (400): switch the view to run through
///    why_distance_reply (bvcv[why_distance] = 1); the sibling-set delete of
///    why_distance_reply is rejected ("viewed sibling ... is a leaf;
///    navigate to a different sibling"); the tree is unchanged.
#[tokio::test]
async fn test_sibling_set_viewed_leaf_sibling() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Sibling Set Viewed Leaf Sibling")
                // Switch the view to run through why_distance_reply (source =
                // the viewed child, distance_is_planning): bvcv[why_distance] = 1,
                // so why_distance_reply is the viewed leaf.
                .switch_sibling("$distance_is_planning", 1)
                // The full message is "viewed sibling ... is a leaf;
                // navigate to a different sibling" — reuse the pinned
                // "is a leaf" part.
                .expect_delete_rejected("$why_distance_reply", DeleteMode::SiblingSet, "is a leaf"),
        )
        .await;

    // Tree unchanged: 8 messages (the rejected attempt leaves no trace).
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 8, "tree should be unchanged (8 messages)");

    // Persisted bvcv: the base grow's dense map (every node with ≥1 child,
    // including =1 entries); the navigation and the rejected attempt leave
    // no trace.
    forest.assert_persisted_bvcv(&[
        ("$root_user", 2),
        ("$root_assistant", 1),
        ("$why_working", 1),
        ("$second_take", 1),
        ("$why_distance", 2),
    ]);
}

/// 4. Non-root parent: chat into distance_is_planning so P = why_distance has
///    children under both siblings; the whole set
///    {why_distance_reply, distance_is_planning} is deleted, how_to_frame →
///    (why_distance, v1) (max_other = 0); the repoint lands on variant 1,
///    which dense keeps as an explicit why_distance → 1 entry.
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
                })
                .delete("$distance_is_planning", DeleteMode::SiblingSet),
        )
        .await;

    let tree = forest.first_tree();

    // 8 messages remain (10 - why_distance_reply - distance_is_planning).
    assert_eq!(tree.message_count(), 8, "both siblings of why_distance should be deleted");
    forest.assert_absent("$why_distance_reply").assert_absent("$distance_is_planning");

    // Reparent: how_to_frame → (why_distance, v1); how_to_frame_reply
    // follows as (how_to_frame, v1).
    tree.assert_parent("$how_to_frame", "$why_distance")
        .assert_variant("$how_to_frame", 1)
        .assert_parent("$how_to_frame_reply", "$how_to_frame")
        .assert_variant("$how_to_frame_reply", 1)
        .assert_variant("$second_take", 2);

    // Repoint landed on how_to_frame's new variant (1); dense keeps it as an
    // explicit why_distance → 1 entry. Exact equality pins the complete dense
    // key set (every node with ≥1 child, including =1 entries).
    forest.assert_persisted_bvcv(&[
        ("$root_user", 2),
        ("$root_assistant", 1),
        ("$why_working", 1),
        ("$second_take", 1),
        ("$why_distance", 1),
        ("$how_to_frame", 1),
    ]);
}
