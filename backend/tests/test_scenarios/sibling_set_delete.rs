//! Sibling-set delete: verify the public DELETE API's `delete_sibling_set`
//! modifier — the target's whole sibling set (every child of the target's
//! parent P) is deleted and each deleted sibling's children are reattached
//! to P under a single deterministic running counter (reparenting delete).
//!
//! The positive cases are SPEC steps (`.delete_sibling_set(…)`) replayed over
//! the public API during grow:
//! - on the viewed sibling (B): the whole set {root_assistant, B} is
//!   deleted; R_u → (root_user, v1), B_u → (root_user, v2) (max_other = 0,
//!   S in variant order); repoint keys off the viewed sibling: B,
//!   payload[B] = 1 ⇒ C* = B_u ⇒ root_user → 2.
//! - on a NON-viewed sibling (root_assistant): same end state, but the
//!   viewed sibling B is absent from the request payload (it is a sibling
//!   of the target, not an ancestor) — the default-1 fallback for
//!   `payload[S*]` is exercised.
//! - on a non-root parent's children (B_a1 + B_a2): B_a2_u → (B_u, v1);
//!   the repoint lands on the default variant (1) and is DROPPED from the
//!   sparse stored map.
//!
//! Runtime (the 400 is only reachable via runtime ops): a viewed leaf
//! sibling is rejected with "viewed sibling ... is a leaf; navigate to a
//! different sibling", leaving the tree unchanged. (The root-target 400 is
//! covered by `test_delete_viewed_leaf_and_root` in edit_delete_bvcv.rs.)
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
//! Tracked bvcv after the base grow: non-defaults { root_user: 2, B_u: 2 }
//! (plus default-valued entries R_u: 1, root_assistant: 1, B: 1); the
//! viewed path ends at B_a2. Content strings are mutually non-prefix so
//! content-prefix label resolution could never collide.

use crate::testkit::{Forest, ForestAssert, ForestGrow, TreeSpec};

/// The base spec shared by all cases (8 messages; see module docs for the
/// tree shape).
fn base_spec(name: &str) -> TreeSpec {
    TreeSpec::new(name)
        .root_user("Analyze these applications")
        .root_assy("Here are my findings.")
        .chat("$root_assistant", "Follow up on the first pass", |c| {
            c.name_user("R_u").name("R_a").take()
        })
        .branch("$root_assistant", |b| {
            b.name("B").assy("Second-pass findings.");
        })
        .chat("$B", "Follow up on the second pass", |c| {
            c.name_user("B_u").name("B_a1").take()
        })
        .branch("$B_a1", |b| {
            b.name("B_a2").assy("Branched findings.");
        })
}

/// 1. Sibling-set delete on the viewed sibling (spec step): the whole
///    sibling set of B — root_assistant AND B — is deleted; R_u →
///    (root_user, v1) and B_u → (root_user, v2) (max_other = 0, S in
///    variant order); R_a stays R_u's v1 child, B_a1/B_a2 stay B_u's
///    children. Repoint: the viewed sibling is B (bvcv[root_user] = 2),
///    payload[B] = 1 ⇒ C* = B_u ⇒ root_user → 2. 6 messages remain; the
///    persisted sparse map holds exactly the repointed entries.
#[tokio::test]
async fn test_sibling_set_reparent_repoint() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await
        .grow(base_spec("Sibling Set Reparent Repoint").delete_sibling_set("$B"))
        .await;

    let first_conv = forest.first_conv_id();
    let tree = forest.trees.get(&first_conv).expect("no tree found");

    // 6 messages remain (8 - root_assistant - B).
    assert_eq!(tree.message_count(), 6, "both siblings should be deleted");

    // Reparent: a single running counter over S in variant order
    // (root_assistant v1, then B v2), max_other = 0.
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
    // the surviving entries: root_user repointed to B_u's new variant (2,
    // same value as before), B_u's entry carried over from the base grow,
    // and B's entry dead with its row.
    forest.assert_absent("$root_assistant").assert_absent("$B");
    forest.assert_persisted_bvcv(&[("root_user", 2), ("B_u", 2)]);
}

/// 2. Sibling-set delete where the target is NOT the viewed sibling (spec
///    step): the target is root_assistant (v1) but the view runs through B
///    (v2). The rule keys off the viewed sibling: B is absent from the
///    request payload (it is a sibling of the target, not an ancestor), so
///    the repoint uses the default-1 fallback for `payload[B]` — always
///    correct by the always-1 invariant. Same end state as case 1.
#[tokio::test]
async fn test_sibling_set_target_not_viewed() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await
        .grow(
            base_spec("Sibling Set Target Not Viewed").delete_sibling_set("$root_assistant"),
        )
        .await;

    let first_conv = forest.first_conv_id();
    let tree = forest.trees.get(&first_conv).expect("no tree found");

    // Same end state as case 1: 6 messages, both siblings gone, children
    // reattached.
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

    forest.assert_absent("$root_assistant").assert_absent("$B");
    forest.assert_persisted_bvcv(&[("root_user", 2), ("B_u", 2)]);
}

/// 3. Viewed sibling is a leaf (400, runtime): switch the view to run
///    through B_a1 (`.switch_sibling("$B_a2", 1)` sets bvcv[B_u] = 1, so
///    the viewed sibling under B_u is B_a1 — a leaf). The sibling-set
///    delete of B_a1 is rejected with "viewed sibling ... is a leaf"; the
///    tree is unchanged.
#[tokio::test]
async fn test_sibling_set_viewed_leaf_sibling() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await;
    let forest = forest
        .grow(base_spec("Sibling Set Viewed Leaf Sibling").switch_sibling("$B_a2", 1))
        .await;
    let mut forest = forest;

    // Tracked bvcv non-defaults = {root_user: 2} (B_u switched to 1); the
    // viewed path ends at B_a1, a leaf. payload = {root_user: 2, B: 1, B_u: 1}.
    let negative = forest.delete_sibling_set("$B_a1").await;
    assert!(
        negative.is_err(),
        "sibling-set delete with a viewed leaf sibling should be rejected"
    );
    let err = negative.unwrap_err();
    assert!(
        err.contains("viewed sibling") && err.contains("is a leaf"),
        "unexpected rejection message: {}",
        err
    );

    // Tree unchanged: 8 messages (the 400 early-returned without refetch).
    let first_conv = forest.first_conv_id();
    let tree = forest.trees.get(&first_conv).expect("no tree found");
    assert_eq!(tree.message_count(), 8, "tree should be unchanged (8 messages)");
}

/// 4. Non-root parent (spec step): chat into B_a2 so P = B_u has a
///    non-leaf sibling B_a2 (child B_a2_u → B_a2_s) and a leaf sibling
///    B_a1. The whole set {B_a1, B_a2} is deleted; B_a2_u → (B_u, v1)
///    (max_other = 0); repoint: viewed sibling B_a2, payload[B_a2] = 1 ⇒
///    C* = B_a2_u ⇒ B_u → 1 (default ⇒ DROPPED from the sparse map).
///    8 messages remain; only root_user: 2 survives.
#[tokio::test]
async fn test_sibling_set_nonroot_parent() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await
        .grow(
            base_spec("Sibling Set Nonroot Parent")
                .chat("$B_a2", "Dig deeper into the branch", |c| {
                    c.name_user("B_a2_u").name("B_a2_s").take()
                })
                .delete_sibling_set("$B_a2"),
        )
        .await;

    let first_conv = forest.first_conv_id();
    let tree = forest.trees.get(&first_conv).expect("no tree found");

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
    forest.assert_persisted_bvcv(&[("root_user", 2)]);
}
