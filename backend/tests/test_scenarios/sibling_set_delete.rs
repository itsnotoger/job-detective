//! Sibling-set delete: verify the public DELETE API's `delete_sibling_set`
//! modifier — the target's whole sibling set (every child of the target's
//! parent P) is deleted and each deleted sibling's children are reattached
//! to P under a single deterministic running counter (reparenting delete).
//!
//! All cases are SPEC steps (`.delete(…, DeleteMode::SiblingSet)`) replayed
//! over the public API during grow, including the 400 negative:
//! - on the viewed sibling (second_pass): the whole set
//!   {root_assistant, second_pass} is deleted; google_why_fit →
//!   (root_user, v1), meta_stretch → (root_user, v2) (max_other = 0,
//!   S in variant order); repoint keys off the viewed sibling: second_pass,
//!   payload[second_pass] = 1 ⇒ C* = meta_stretch ⇒ root_user → 2.
//! - on a NON-viewed sibling (root_assistant): same end state, but the
//!   viewed sibling second_pass is absent from the request payload (it is a
//!   sibling of the target, not an ancestor) — the default-1 fallback for
//!   `payload[S*]` is exercised.
//! - a viewed leaf sibling is rejected with "viewed sibling ... is a leaf;
//!   navigate to a different sibling", leaving the tree unchanged. (The
//!   root-target 400 is covered by `test_delete_viewed_leaf_and_root` in
//!   edit_delete_bvcv.rs.)
//! - on a non-root parent's children (meta_stretch_reply + meta_ownership):
//!   prove_ownership → (meta_stretch, v1); the repoint lands on the default
//!   variant (1) and is DROPPED from the sparse stored map.
//!
//! Base tree (8 messages), grown per case (parallel-test isolation):
//!
//!   root_user (v1)
//!   "I'm tracking three applications: a senior SWE role at Google, a staff SWE role at Meta, and a principal SWE role at Apple. Which one should I focus on?"
//!   ├── root_assistant (v1)  ── chat ──► google_why_fit (v1) ── chat ──► google_why_fit_reply (v1)
//!   │   "First pass: Google is your strongest fit — the senior SWE role matches your distributed-systems background better than the other two."
//!   │   "Why does the distributed-systems fit matter so much for the Google role?"
//!   └── second_pass (v2)  [branch of root_assistant]
//!       "Second pass, and I'd flip it: Meta is where you'd grow fastest — the staff role stretches you in a way Google's senior role won't."
//!       └── meta_stretch (v1, user)
//!           "Why would the Meta staff role stretch me more than Google's senior one?"
//!           ├── meta_stretch_reply (v1, assy)  [leaf]
//!           └── meta_ownership (v2, assy)  [branch of meta_stretch_reply]  [leaf, viewed]
//!               "Because the Meta role owns the platform end to end — at Google you'd be one of six people on the same surface area."
//!
//! Tracked bvcv after the base grow (user nodes only — assistant nodes have
//! a single child and carry no bvcv entry): non-defaults { root_user: 2,
//! meta_stretch: 2 } (plus default-valued entry google_why_fit: 1); the
//! viewed path ends at meta_ownership. Label resolution is a strict
//! label→ID map; content strings are unconstrained.

use crate::testkit::{BranchOp, ChatOp, DeleteMode, Forest, ForestAssert, ForestGrow, TreeSpec};

/// The base spec shared by all cases (8 messages; see module docs for the
/// tree shape).
fn base_spec(name: &str) -> TreeSpec {
    TreeSpec::new(name)
        .root_user("I'm tracking three applications: a senior SWE role at Google, a staff SWE role at Meta, and a principal SWE role at Apple. Which one should I focus on?")
        .root_assy("First pass: Google is your strongest fit — the senior SWE role matches your distributed-systems background better than the other two.")
        .chat(ChatOp {
            target: "$root_assistant",
            message: "Why does the distributed-systems fit matter so much for the Google role?",
            user: "$google_why_fit",
            assy: "$google_why_fit_reply",
        })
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

/// The shared end state of cases 1 and 2: 6 messages, both siblings gone,
/// children reattached under a single running counter (max_other = 0, S in
/// variant order), and the persisted sparse map holds exactly the
/// surviving entries.
fn assert_reparent_end_state(forest: &Forest) {
    let tree = forest.first_tree();

    // 6 messages remain (8 - root_assistant - second_pass).
    assert_eq!(tree.message_count(), 6, "both siblings should be deleted");

    tree.assert_parent("$google_why_fit", "$root_user")
        .assert_variant("$google_why_fit", 1)
        .assert_parent("$google_why_fit_reply", "$google_why_fit")
        .assert_variant("$google_why_fit_reply", 1)
        .assert_parent("$meta_stretch", "$root_user")
        .assert_variant("$meta_stretch", 2)
        .assert_parent("$meta_stretch_reply", "$meta_stretch")
        .assert_variant("$meta_stretch_reply", 1)
        .assert_parent("$meta_ownership", "$meta_stretch")
        .assert_variant("$meta_ownership", 2);

    // Deleted siblings are gone; the persisted sparse bvcv holds exactly
    // the surviving entries.
    forest.assert_absent("$root_assistant").assert_absent("$second_pass");
    forest.assert_persisted_bvcv(&[("$root_user", 2), ("$meta_stretch", 2)]);
}

/// 1. Sibling-set delete on the viewed sibling (second_pass): the whole set
///    {root_assistant, second_pass} is deleted; google_why_fit →
///    (root_user, v1), meta_stretch → (root_user, v2); repoint keys off
///    second_pass: payload[second_pass] = 1 ⇒ C* = meta_stretch ⇒
///    root_user → 2.
#[tokio::test]
async fn test_sibling_set_reparent_repoint() {
    let forest = Forest::fresh()
        .await
        .grow(base_spec("Sibling Set Reparent Repoint").delete("$second_pass", DeleteMode::SiblingSet))
        .await;

    assert_reparent_end_state(&forest);
}

/// 2. Sibling-set delete where the target is NOT the viewed sibling:
///    target root_assistant (v1), view runs through second_pass (v2) —
///    second_pass is absent from the payload, so the repoint uses the
///    default-1 fallback for `payload[second_pass]`. Same end state as case 1.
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
///    meta_stretch_reply (bvcv[meta_stretch] = 1); the sibling-set delete of
///    meta_stretch_reply is rejected ("viewed sibling ... is a leaf;
///    navigate to a different sibling"); the tree is unchanged.
#[tokio::test]
async fn test_sibling_set_viewed_leaf_sibling() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Sibling Set Viewed Leaf Sibling")
                // Switch the view to run through meta_stretch_reply (source =
                // the viewed child, meta_ownership): bvcv[meta_stretch] = 1,
                // so meta_stretch_reply is the viewed leaf.
                .switch_sibling("$meta_ownership", 1)
                // The full message is "viewed sibling ... is a leaf;
                // navigate to a different sibling" — reuse the pinned
                // "is a leaf" part.
                .expect_delete_rejected("$meta_stretch_reply", DeleteMode::SiblingSet, "is a leaf"),
        )
        .await;

    // Tree unchanged: 8 messages (the rejected attempt leaves no trace).
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 8, "tree should be unchanged (8 messages)");

    // Persisted bvcv: the base grow's last EDIT; the navigation and the
    // rejected attempt leave no trace.
    forest.assert_persisted_bvcv(&[("$root_user", 2), ("$meta_stretch", 2)]);
}

/// 4. Non-root parent: chat into meta_ownership so P = meta_stretch has
///    children under both siblings; the whole set
///    {meta_stretch_reply, meta_ownership} is deleted, prove_ownership →
///    (meta_stretch, v1) (max_other = 0); the repoint lands on the default
///    variant (1) ⇒ DROPPED from the sparse map — only root_user: 2 survives.
#[tokio::test]
async fn test_sibling_set_nonroot_parent() {
    let forest = Forest::fresh()
        .await
        .grow(
            base_spec("Sibling Set Nonroot Parent")
                .chat(ChatOp {
                    target: "$meta_ownership",
                    message: "How do I prove I can own the platform end to end?",
                    user: "$prove_ownership",
                    assy: "$prove_ownership_reply",
                })
                .delete("$meta_ownership", DeleteMode::SiblingSet),
        )
        .await;

    let tree = forest.first_tree();

    // 8 messages remain (10 - meta_stretch_reply - meta_ownership).
    assert_eq!(tree.message_count(), 8, "both siblings of meta_stretch should be deleted");
    forest.assert_absent("$meta_stretch_reply").assert_absent("$meta_ownership");

    // Reparent: prove_ownership → (meta_stretch, v1); prove_ownership_reply
    // follows as (prove_ownership, v1).
    tree.assert_parent("$prove_ownership", "$meta_stretch")
        .assert_variant("$prove_ownership", 1)
        .assert_parent("$prove_ownership_reply", "$prove_ownership")
        .assert_variant("$prove_ownership_reply", 1)
        .assert_variant("$second_pass", 2);

    // Repoint landed on default 1 (prove_ownership's new variant) ⇒ DROPPED
    // from the sparse map — exact equality proves only root_user: 2 survives.
    forest.assert_persisted_bvcv(&[("$root_user", 2)]);
}
