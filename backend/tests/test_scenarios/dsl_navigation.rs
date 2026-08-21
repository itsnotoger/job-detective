//! Navigation-aware constraints for the integration test DSL.
//!
//! Verifies that the testkit correctly tracks active paths across multiple
//! branching points and that the strict switch_sibling source gate holds: the
//! SOURCE (param1, the sibling currently being viewed) must be on the active
//! path. You can only switch among the siblings of a node you are looking at.
//!
//! SPEC (tree structure):
//!
//!   root_user (no parent — User)
//!     ├── root_assistant (v1, parent=root_user — Assistant)
//!     ├── branchA (v2, parent=root_user — Assistant)          ← sibling of root_assistant
//!     │     └── branchA_user (v1, parent=branchA — User)      ← from chat("$branchA", ...)
//!     │           ├── branchA_assy (v1, parent=branchA_user — Assistant)  ← auto-reply
//!     │           ├── branchA_extra (v2, parent=branchA_user — Assistant)  ← branch("$branchA_assy", ...)
//!     │           └── branchA_nested (v3, parent=branchA_user — Assistant)  ← branch("$branchA_assy", ...)
//!     ├── branchB (v3, parent=root_user — Assistant)          ← sibling of root_assistant
//!     └── branchC (v4, parent=root_user — Assistant)          ← sibling of root_assistant
//!           └── branchC_user (v1, parent=branchC — User)      ← from chat("$branchC", ...)
//!                 ├── branchC_assy (v1, parent=branchC_user — Assistant)  ← auto-reply
//!                 └── branchC_nested (v2, parent=branchC_user — Assistant)  ← branch("$branchC_assy", ...)
//!
//! Branching point A (root_user): root_assistant's siblings → {root_assistant(v1), branchA(v2), branchB(v3), branchC(v4)}
//! Branching point B (branchA_user): children of branchA_assy → {branchA_assy(v1), branchA_extra(v2), branchA_nested(v3)}
//! Branching point C (branchC_user): children of branchC_assy → {branchC_assy(v1), branchC_nested(v2)}
//!
//! Note: └── = parent-child (user→assy pair). ├── = sibling (same parent, different variant).
//!       Branching creates siblings, never children. Chat creates user→assistant pairs.
//!
//! > **DISCLAIMER**: This tree construction and the branching/chat operations are
//! > very difficult to get right. The branching endpoint creates siblings (same
//! > parent), not children — it does NOT create nested pairs. Chat creates
//! > user→assistant pairs. The variant numbering, parent relationships, and
//! > tree path rendering all interact in non-obvious ways. If any confusion
//! > arises during implementation, create an agent to examine `deep_forest.rs`
//! > as a golden reference for the correct tree structure and operation semantics.
//!
//! switch_sibling contract (STRICT, design decision #2): param1 is the sibling
//! you are CURRENTLY viewing (it must be on the active path), and param2 is the
//! 1-indexed sibling to switch to among param1's siblings. Each `branch` moves
//! the viewed child to the newly created sibling, so to branch from the same
//! target again you must first re-view it — naming the just-created sibling as
//! the source, e.g. after `branch("$root_assistant") → branchA`, re-view with
//! `switch_sibling("$branchA", 1)`, NOT `switch_sibling("$root_assistant", 1)`.
//!
//! Intent: verify that grow() succeeds through a multi-branchpoint navigation
//! "dance" under the strict source gate, AND that per P1 a fresh GET reflects
//! the last EDIT, not the last navigation. The trailing navigations (steps 15-16)
//! are ephemeral testkit state, never persisted to the DB, so the final GET walks
//! the last-EDIT path (the branchC subtree), not the navigated-to path (branchA).
//!
//! Flow (param1 = the sibling currently being viewed, always on the active path):
//!   1.  branch("$root_assistant") → branchA (v2).        viewed: root_user → branchA
//!   2.  switch_sibling("$branchA", 1)  → re-view root_assistant.  viewed: root_user → root_assistant
//!   3.  branch("$root_assistant") → branchB (v3).        viewed: root_user → branchB
//!   4.  switch_sibling("$branchB", 1)  → re-view root_assistant.  viewed: root_user → root_assistant
//!   5.  branch("$root_assistant") → branchC (v4).        viewed: root_user → branchC
//!   6.  switch_sibling("$branchC", 2)  → navigate to branchA.     viewed: root_user → branchA
//!   7.  chat("$branchA") → branchA_user → branchA_assy.  viewed: … → branchA_assy
//!   8.  branch("$branchA_assy") → branchA_extra (v2 under branchA_user).  viewed: branchA_user → branchA_extra
//!   9.  switch_sibling("$branchA_extra", 1) → re-view branchA_assy.       viewed: branchA_user → branchA_assy
//!   10. branch("$branchA_assy") → branchA_nested (v3 under branchA_user). viewed: branchA_user → branchA_nested
//!   11. switch_sibling("$branchA", 3)   → navigate to branchB.      viewed: root_user → branchB
//!   12. switch_sibling("$branchB", 4)   → navigate to branchC.      viewed: root_user → branchC
//!   13. chat("$branchC") → branchC_user → branchC_assy.  viewed: … → branchC_assy
//!   14. branch("$branchC_assy") → branchC_nested (v2 under branchC_user). ← LAST EDIT
//!   15. switch_sibling("$branchC_nested", 1) → view branchC_assy.  viewed: branchC_user → branchC_assy
//!   16. switch_sibling("$branchC", 2)    → navigate to branchA; re-derivation
//!       walks down to branchA_nested (bvcv[branchA_user] is already 3).    viewed: … → branchA_nested
//!
//!   Assert (P1: persisted bvcv = last EDIT, not last navigation):
//!     - branchA_nested exists with variant 3 under branchA_user
//!     - branchA_extra exists with variant 2 under branchA_user
//!     - branchC_nested exists with variant 2 under branchC_user
//!     - The final GET walks the last-EDIT path: root_user → branchC →
//!       branchC_user → branchC_nested, variants [1,4,1,2]. Steps 15-16 are
//!       ephemeral navigations and do NOT affect the GET.

use crate::testkit::{Forest, ForestGrow, TreeSpec};

/// Comprehensive test for navigation-aware constraints: multi-branchpoint
/// consistency, the strict switch_sibling source gate, and variant tracking.
#[tokio::test]
async fn test_dsl_navigation() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await;

    // ── Grow tree with multiple branching points ────────────────────────

    let forest = forest
        .grow(
            TreeSpec::new("Navigation Test")
                .root_user("hello")
                .root_assy("hi back")
                // Three first-level branches (siblings of root_assistant, all
                // children of root_user). Each branch moves the viewed child to
                // the new sibling, so re-view root_assistant (naming the just-
                // created sibling as the source) before branching from it again.
                .branch("$root_assistant", |b| {
                    b.name("branchA").assy("branch A");
                })
                .switch_sibling("$branchA", 1)
                .branch("$root_assistant", |b| {
                    b.name("branchB").assy("branch B");
                })
                .switch_sibling("$branchB", 1)
                .branch("$root_assistant", |b| {
                    b.name("branchC").assy("branch C");
                })
                // Navigate to branchA (viewed child of root_user is branchC), then chat.
                .switch_sibling("$branchC", 2)
                .chat("$branchA", "message on A", |c| {
                    c.name_user("branchA_user").name("branchA_assy").take()
                })
                // Branch under branchA_assy (nested branching point). Re-view
                // branchA_assy before the second branch (naming the just-created
                // sibling as the source).
                .branch("$branchA_assy", |b| {
                    b.name("branchA_extra").assy("extra branch A");
                })
                .switch_sibling("$branchA_extra", 1)
                .branch("$branchA_assy", |b| {
                    b.name("branchA_nested").assy("nested branch A");
                })
                // Navigate to branchB, then branchC (siblings of root_assistant).
                // Viewed child of root_user is branchA, so name it as the source.
                .switch_sibling("$branchA", 3)
                .switch_sibling("$branchB", 4)
                // Chat on branchC, then branch under branchC_assy. ← LAST EDIT
                .chat("$branchC", "message on C", |c| {
                    c.name_user("branchC_user").name("branchC_assy").take()
                })
                .branch("$branchC_assy", |b| {
                    b.name("branchC_nested").assy("nested branch C");
                })
                // Ephemeral navigation "dance": switch among branchC_user's
                // siblings (view branchC_assy), then across root_user's siblings
                // (navigate to branchA, which re-derives down to branchA_nested).
                // These never persist to the DB (no navigate endpoint, P1).
                .switch_sibling("$branchC_nested", 1)
                .switch_sibling("$branchC", 2),
        )
        .await;

    // ── Assert tree structure ──────────────────────────────────────────

    let first_conv = forest.trees.keys().next().cloned().expect("no conversations");
    let tree = forest.trees.get(&first_conv).expect("no tree found");

    // Verify all expected nodes exist with correct variants.
    tree.assert_variant("$branchA_nested", 3);
    tree.assert_variant("$branchA_extra", 2);
    tree.assert_variant("$branchC_nested", 2);

    // ── Assert selected_path_variants (final GET = last-EDIT path) ──────

    // P1: persisted bvcv = last EDIT, not last navigation. The last edit was
    // the branch that created branchC_nested (step 14); steps 15-16 are
    // navigations only (ephemeral testkit state, never persisted). The final
    // GET therefore walks the last-EDIT path:
    //   root_user (bvcv=4 → branchC) → branchC (only child → branchC_user)
    //   → branchC_user (bvcv=2 → branchC_nested)
    // Path: [root_user, branchC, branchC_user, branchC_nested]
    let path_variants = &tree.selected_path_variants;
    assert_eq!(
        path_variants.len(),
        4,
        "selected_path_variants depth should be 4, got {}",
        path_variants.len()
    );

    // Variant values: [root_user(v1), branchC(v4), branchC_user(v1), branchC_nested(v2)]
    let variants: Vec<i64> = path_variants.iter().map(|(_, v)| *v).collect();
    assert_eq!(
        variants,
        vec![1, 4, 1, 2],
        "variant values should be [1,4,1,2] (final GET reflects the last EDIT, \
         which created branchC_nested on the branchC path; the trailing \
         navigations to branchA_nested are ephemeral), got {:?}",
        variants
    );

    // IDs must exist in messages.
    for (id, _variant) in path_variants {
        assert!(
            tree.messages.contains_key(id),
            "selected_path_variants ID ({}) not found in messages",
            id
        );
    }

    // Verify parent relationships.
    tree.assert_parent("$branchA_nested", "$branchA_user");
    tree.assert_parent("$branchA_extra", "$branchA_user");
    tree.assert_parent("$branchC_nested", "$branchC_user");
}

/// Test that switch_sibling panics when targeting an undeclared variant.
///
/// only_branch is v2, the only sibling of root_assistant (v1). Requesting
/// variant 3 trips the sibling-count gate (2 children, variant 3 out of range).
/// param1 ($only_branch) is the sibling currently viewed after the branch, so
/// the strict source gate passes and the sibling-count gate is reached.
#[tokio::test]
#[should_panic(expected = "does not match child's variant")]
async fn test_switch_sibling_undeclared_variant() {
    let _forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await
        .grow(
            TreeSpec::new("Undeclared Variant Test")
                .root_user("hello")
                .root_assy("hi back")
                .branch("$root_assistant", |b| {
                    b.name("only_branch").assy("only branch");
                })
                // Try to navigate to variant 3, but only variant 1 (original)
                // and variant 2 (only_branch) exist — variant 3 is undeclared.
                .switch_sibling("$only_branch", 3),
        )
        .await;
}

/// Test that chat off the active path panics during grow().
///
/// After navigating to branchA (the viewed child of root_user), branchB is off
/// the active path, so chat("$branchB") must panic. The re-view and navigation
/// steps use the correct source (the sibling currently viewed).
#[tokio::test]
#[should_panic(expected = "is not reachable from the active path")]
async fn test_chat_off_path_panics() {
    let _forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await
        .grow(
            TreeSpec::new("Off-Path Chat Test")
                .root_user("hello")
                .root_assy("hi back")
                .branch("$root_assistant", |b| {
                    b.name("branchA").assy("branch A");
                })
                // Re-view root_assistant so the second branch can target it
                // (source = the just-created sibling, branchA).
                .switch_sibling("$branchA", 1)
                .branch("$root_assistant", |b| {
                    b.name("branchB").assy("branch B");
                })
                // Navigate back to branchA (source = the viewed child, branchB).
                .switch_sibling("$branchB", 2)
                // Try to chat from branchB without switching — should panic.
                .chat("$branchB", "message on B", |c| {
                    c.name_user("branchB_user").name("branchB_assy").take()
                }),
        )
        .await;
}

/// Test that branch off the active path panics during grow().
///
/// After navigating to branchA (the viewed child of root_user), branchB is off
/// the active path, so branch("$branchB") must panic. The re-view and
/// navigation steps use the correct source (the sibling currently viewed).
#[tokio::test]
#[should_panic(expected = "is not reachable from the active path")]
async fn test_branch_off_path_panics() {
    let _forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await
        .grow(
            TreeSpec::new("Off-Path Branch Test")
                .root_user("hello")
                .root_assy("hi back")
                .branch("$root_assistant", |b| {
                    b.name("branchA").assy("branch A");
                })
                // Re-view root_assistant so the second branch can target it
                // (source = the just-created sibling, branchA).
                .switch_sibling("$branchA", 1)
                .branch("$root_assistant", |b| {
                    b.name("branchB").assy("branch B");
                })
                // Navigate back to branchA (source = the viewed child, branchB).
                .switch_sibling("$branchB", 2)
                // Try to branch from branchB without switching — should panic.
                .branch("$branchB", |b| {
                    b.name("branchB_extra").assy("extra branch B");
                }),
        )
        .await;
}
