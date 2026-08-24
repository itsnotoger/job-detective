//! Sibling-set delete: verify the public DELETE API's `delete_sibling_set`
//! modifier — the target's whole sibling set (every child of the target's
//! parent P) is deleted and each deleted sibling's children are reattached
//! to P under a single deterministic running counter (reparenting delete).
//!
//! All cases are SPEC steps (`.delete(…, DeleteMode::SiblingSet)`) replayed
//! over the public API during grow, including the 400 negative:
//! - on the viewed sibling (B): the whole set {root_assistant, B} is
//!   deleted; R_u → (root_user, v1), B_u → (root_user, v2) (max_other = 0,
//!   S in variant order); repoint keys off the viewed sibling: B,
//!   payload[B] = 1 ⇒ C* = B_u ⇒ root_user → 2.
//! - on a NON-viewed sibling (root_assistant): same end state, but the
//!   viewed sibling B is absent from the request payload (it is a sibling
//!   of the target, not an ancestor) — the default-1 fallback for
//!   `payload[S*]` is exercised.
//! - a viewed leaf sibling is rejected with "viewed sibling ... is a leaf;
//!   navigate to a different sibling", leaving the tree unchanged. (The
//!   root-target 400 is covered by `test_delete_viewed_leaf_and_root` in
//!   edit_delete_bvcv.rs.)
//! - on a non-root parent's children (B_a1 + B_a2): B_a2_u → (B_u, v1);
//!   the repoint lands on the default variant (1) and is DROPPED from the
//!   sparse stored map.
//!
//! Base tree (8 messages), grown per case (parallel-test isolation):
//!
//!   root_user (v1)
//!   ├── root_assistant (v1)  ── chat ──► R_u (v1) ── chat ──► R_a (v1)
//!   └── B (v2)  [branch of root_assistant]
//!       └── B_u (v1, user)
//!           ├── B_a1 (v1, assy)  [leaf]
//!           └── B_a2 (v2, assy)  [branch of B_a1]  [leaf, viewed]
//!
//! Tracked bvcv after the base grow (user nodes only — assistant nodes have
//! a single child and carry no bvcv entry): non-defaults { root_user: 2,
//! B_u: 2 } (plus default-valued entry R_u: 1); the viewed path ends at B_a2.
//! Content strings are mutually non-prefix so content-prefix label resolution
//! could never collide.

use crate::testkit::{BranchOp, ChatOp, DeleteMode, Forest, ForestAssert, ForestGrow, TreeSpec};

/// The base spec shared by all cases (8 messages; see module docs for the
/// tree shape).
fn base_spec(name: &str) -> TreeSpec {
    TreeSpec::new(name)
        .root_user("Analyze these applications")
        .root_assy("Here are my findings.")
        .chat(ChatOp {
            target: "$root_assistant",
            message: "Follow up on the first pass",
            user: "$R_u",
            assy: "$R_a",
        })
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

/// The shared end state of cases 1 and 2: 6 messages, both siblings gone,
/// children reattached under a single running counter (max_other = 0, S in
/// variant order), and the persisted sparse map holds exactly the
/// surviving entries.
fn assert_reparent_end_state(forest: &Forest) {
    let tree = forest.first_tree();

    // 6 messages remain (8 - root_assistant - B).
    assert_eq!(tree.message_count(), 6, "both siblings should be deleted");

    tree.assert_parent("$R_u", "$root_user")
        .assert_variant("$R_u", 1)
        .assert_parent("$R_a", "$R_u")
        .assert_variant("$R_a", 1)
        .assert_parent("$B_u", "$root_user")
        .assert_variant("$B_u", 2)
        .assert_parent("$B_a1", "$B_u")
        .assert_variant("$B_a1", 1)
        .assert_parent("$B_a2", "$B_u")
        .assert_variant("$B_a2", 2);

    // Deleted siblings are gone; the persisted sparse bvcv holds exactly
    // the surviving entries.
    forest.assert_absent("$root_assistant").assert_absent("$B");
    forest.assert_persisted_bvcv(&[("$root_user", 2), ("$B_u", 2)]);
}

/// 1. Sibling-set delete on the viewed sibling (B): the whole set
///    {root_assistant, B} is deleted; R_u → (root_user, v1), B_u →
///    (root_user, v2); repoint keys off B: payload[B] = 1 ⇒ C* = B_u ⇒
///    root_user → 2.
#[tokio::test]
async fn test_sibling_set_reparent_repoint() {
    let forest = Forest::fresh()
        .await
        .grow(base_spec("Sibling Set Reparent Repoint").delete("$B", DeleteMode::SiblingSet))
        .await;

    assert_reparent_end_state(&forest);
}

/// 2. Sibling-set delete where the target is NOT the viewed sibling:
///    target root_assistant (v1), view runs through B (v2) — B is absent
///    from the payload, so the repoint uses the default-1 fallback for
///    `payload[B]`. Same end state as case 1.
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

/// 3. Viewed sibling is a leaf (400): switch the view to run through B_a1
///    (bvcv[B_u] = 1); the sibling-set delete of B_a1 is rejected ("viewed
///    sibling ... is a leaf; navigate to a different sibling"); the tree
///    is unchanged.
#[tokio::test]
async fn test_sibling_set_viewed_leaf_sibling() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Sibling Set Viewed Leaf Sibling")
                // Switch the view to run through B_a1 (source = the viewed
                // child, B_a2): bvcv[B_u] = 1, so B_a1 is the viewed leaf.
                .switch_sibling("$B_a2", 1)
                // The full message is "viewed sibling ... is a leaf;
                // navigate to a different sibling" — reuse the pinned
                // "is a leaf" part.
                .expect_delete_rejected("$B_a1", DeleteMode::SiblingSet, "is a leaf"),
        )
        .await;

    // Tree unchanged: 8 messages (the rejected attempt leaves no trace).
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 8, "tree should be unchanged (8 messages)");

    // Persisted bvcv: the base grow's last EDIT; the navigation and the
    // rejected attempt leave no trace.
    forest.assert_persisted_bvcv(&[("$root_user", 2), ("$B_u", 2)]);
}

/// 4. Non-root parent: chat into B_a2 so P = B_u has children under both
///    siblings; the whole set {B_a1, B_a2} is deleted, B_a2_u → (B_u, v1)
///    (max_other = 0); the repoint lands on the default variant (1) ⇒
///    DROPPED from the sparse map — only root_user: 2 survives.
#[tokio::test]
async fn test_sibling_set_nonroot_parent() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Sibling Set Nonroot Parent")
                .chat(ChatOp {
                    target: "$B_a2",
                    message: "Dig deeper into the branch",
                    user: "$B_a2_u",
                    assy: "$B_a2_s",
                })
                .delete("$B_a2", DeleteMode::SiblingSet),
        )
        .await;

    let tree = forest.first_tree();

    // 8 messages remain (10 - B_a1 - B_a2).
    assert_eq!(tree.message_count(), 8, "both siblings of B_u should be deleted");
    forest.assert_absent("$B_a1").assert_absent("$B_a2");

    // Reparent: B_a2_u → (B_u, v1); B_a2_s follows as (B_a2_u, v1).
    tree.assert_parent("$B_a2_u", "$B_u")
        .assert_variant("$B_a2_u", 1)
        .assert_parent("$B_a2_s", "$B_a2_u")
        .assert_variant("$B_a2_s", 1)
        .assert_variant("$B", 2);

    // Repoint landed on default 1 (B_a2_u's new variant) ⇒ DROPPED from the
    // sparse map — exact equality proves only root_user: 2 survives.
    forest.assert_persisted_bvcv(&[("$root_user", 2)]);
}
