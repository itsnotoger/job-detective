//! Navigation-aware constraints for the integration test DSL.
//!
//! Verifies that the testkit correctly tracks active paths across multiple
//! branching points and that navigation preserves the correct tree path rendering.
//!
//! SPEC (tree structure):
//!
//!   POST /                          { conversation_id, message, model_id }
//!   POST  /conversations/:id/branch            { message_id }
//!   POST / (with parent_id)                  { user_message_id, assistant_message_id }
//!   POST  /conversations/:id/branch            { message_id }
//!
//!   root_user (v1, no parent — User)
//!     └── root_assistant (v1, parent=root_user — Assistant)
//!          ├── branchA (v2, parent=root_user — Assistant)          ← sibling of root_assistant
//!          │     └── branchA_user (v1, parent=branchA — User)      ← from chat("$branchA", ...)
//!          │           └── branchA_assy (v1, parent=branchA_user — Assistant)  ← auto-reply
//!          │                 ├── branchA_nested (v2, parent=branchA_user — Assistant)  ← branch("$branchA_assy", ...)
//!          │                 └── branchA_extra (v3, parent=branchA_user — Assistant)   ← branch("$branchA_assy", ...)
//!          ├── branchB (v3, parent=root_user — Assistant)          ← sibling of root_assistant
//!          └── branchC (v4, parent=root_user — Assistant)          ← sibling of root_assistant
//!                └── branchC_user (v1, parent=branchC — User)      ← from chat("$branchC", ...)
//!                      └── branchC_assy (v1, parent=branchC_user — Assistant)  ← auto-reply
//!                            └── branchC_nested (v2, parent=branchC_user — Assistant)  ← branch("$branchC_assy", ...)
//!
//! Branching point A: root_assistant's children → {root_assistant, branchA, branchB, branchC}
//! Branching point B: branchA_user's children → {branchA_assy, branchA_nested, branchA_extra}
//! Branching point C: branchC_user's children → {branchC_assy, branchC_nested}
//!
//! Note: └── = parent-child (user→assy pair). ├── = sibling (same parent, different variant).
//!       Branching creates siblings, never children. Chat creates user→assistant pairs.
//!
//! > **DISCLAIMER**: This tree construction and the branching/chat operations are
//! > very difficult to get right. The branching endpoint creates siblings (same
//! > parent), not children — it does NOT create nested pairs. Chat creates
//! > user→assistant pairs. The variant numbering, parent relationships, and
//! > selected_path rendering all interact in non-obvious ways. If any confusion
//! > arises during implementation, create an agent to examine `deep_forest.rs`
//! > as a golden reference for the correct tree structure and operation semantics.
//!
//! Intent: verify that the DSL correctly tracks selected variants across
//! multiple branching points and that navigating between them preserves
//! the correct tree path rendering.
//!
//! Flow:
//!   1. Declare root + three first-level branches (branchA v2, branchB v3, branchC v4)
//!   2. switch_sibling("$branchA", 2) → navigate to branchA
//!   3. chat("$branchA", "message on A") → creates branchA_user → branchA_assy
//!   4. branch("$branchA_assy", ...) → creates branchA_nested (v2 under branchA_user)
//!   5. branch("$branchA_assy", ...) → creates branchA_extra (v3 under branchA_user)
//!   6. switch_sibling("$branchB", 3) → navigate to branchB
//!   7. switch_sibling("$branchC", 4) → navigate to branchC
//!   8. chat("$branchC", "message on C") → creates branchC_user → branchC_assy
//!   9. branch("$branchC_assy", ...) → creates branchC_nested (v2 under branchC_user)
//!   10. switch_sibling("$branchA", 2) → navigate back to branchA
//!       → tree path: root_user → branchA
//!   11. switch_sibling("$branchA_nested", 2) → navigate to branchA_nested
//!       → tree path: root_user → branchA → branchA_user → branchA_nested
//!   12. Assert:
//!        - branchA_nested exists with variant 2 under branchA_user
//!        - branchA_extra exists with variant 3 under branchA_user
//!        - branchC_nested exists with variant 2 under branchC_user
//!        - After step 11: path = [root_user, branchA, branchA_user, branchA_nested], variants = [1, 1, 1, 2]

use crate::testkit::{Forest, ForestGrow, TreeSpec};

/// Comprehensive test for navigation-aware constraints: multi-branchpoint
/// consistency, path rendering, and variant tracking.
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
            &TreeSpec::new("Navigation Test")
                .root_user("hello")
                .root_assy("hi back")
                // Three first-level branches under root_assistant.
                .branch("$root_assistant", |b| {
                    b.name("branchA").assy("branch A");
                })
                .branch("$root_assistant", |b| {
                    b.name("branchB").assy("branch B");
                })
                .branch("$root_assistant", |b| {
                    b.name("branchC").assy("branch C");
                })
                // Navigate to branchA, then chat there.
                .switch_sibling("$branchA", 2)
                .chat("$branchA", "message on A", |c| {
                    c.name_user("branchA_user").name("branchA_assy").take()
                })
                // Branch under branchA_assy (nested branching point).
                .branch("$branchA_assy", |b| {
                    b.name("branchA_nested").assy("nested branch A");
                })
                .branch("$branchA_assy", |b| {
                    b.name("branchA_extra").assy("extra branch A");
                })
                // Navigate to branchC via branchB.
                .switch_sibling("$branchB", 3)
                .switch_sibling("$branchC", 4)
                // Chat on branchC.
                .chat("$branchC", "message on C", |c| {
                    c.name_user("branchC_user").name("branchC_assy").take()
                })
                // Branch under branchC_assy.
                .branch("$branchC_assy", |b| {
                    b.name("branchC_nested").assy("nested branch C");
                })
                // Navigate back to branchA, then to branchA_nested.
                .switch_sibling("$branchA", 2)
                .switch_sibling("$branchA_nested", 2),
        )
        .await;

    // ── Direct DB check after grow() ────────────────────────────────────
    let first_conv = forest.trees.keys().next().cloned().expect("no conversations");
    let pool = crate::testkit::get_db_pool().await;
    let root_user_id: String = sqlx::query_scalar!(
        "SELECT id FROM conversation_messages
         WHERE conversation_id = ? AND parent_message_id IS NULL
         ORDER BY created_at ASC LIMIT 1",
        &first_conv
    )
    .fetch_one(&pool)
    .await
    .expect("find root_user")
    .expect("root_user id");
    let bvcv: i64 = sqlx::query_scalar!(
        "SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?",
        &root_user_id
    )
    .fetch_one(&pool)
    .await
    .expect("get root_user bvcv");
    eprintln!("DEBUG TEST: root_user={} bvcv={}", root_user_id, bvcv);

    // ── Assert tree structure ──────────────────────────────────────────

    let first_conv = forest.trees.keys().next().cloned().expect("no conversations");
    let tree = forest.trees.get(&first_conv).expect("no tree found");

    // Verify all expected nodes exist with correct variants.
    tree.assert_variant("$branchA_nested", 2);
    tree.assert_variant("$branchA_extra", 3);
    tree.assert_variant("$branchC_nested", 2);

    // ── Assert selected_path_variants after final navigation ────────────

    // After switch_sibling("$branchA_nested", 2):
    // Tree walk: root_user → branchA → branchA_user → branchA_nested
    // (branch_viewed_child_variant[root_user]=2 → branchA,
    //  branch_viewed_child_variant[branchA]=1 → branchA_user,
    //  branch_viewed_child_variant[branchA_user]=2 → branchA_nested)
    let path_variants = &tree.selected_path_variants;
    assert_eq!(
        path_variants.len(),
        4,
        "selected_path_variants depth should be 4, got {}",
        path_variants.len()
    );

    // Collect variant values: [root_user(v1), branchA(v2), branchA_user(v1), branchA_nested(v2)]
    // branchA is v2 among root_user's children (selected by switch_sibling("$branchA", 2)).
    let variants: Vec<i64> = path_variants.iter().map(|(_, v)| *v).collect();
    assert_eq!(
        variants,
        vec![1, 2, 1, 2],
        "variant values should be [1,2,1,2], got {:?}",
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
#[tokio::test]
#[should_panic(expected = "out of range")]
async fn test_switch_sibling_undeclared_variant() {
    let _forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await
        .grow(
            &TreeSpec::new("Undeclared Variant Test")
                .root_user("hello")
                .root_assy("hi back")
                .branch("$root_assistant", |b| {
                    b.name("only_branch").assy("only branch");
                })
                // Try to navigate to variant 2, but only variant 1 (original)
                // and variant 2 (only_branch) exist — variant 3 is undeclared.
                .switch_sibling("$only_branch", 3),
        )
        .await;
}

/// Test that chat off the active path panics during grow().
#[tokio::test]
#[should_panic(expected = "is not reachable from the active path")]
async fn test_chat_off_path_panics() {
    let _forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await
        .grow(
            &TreeSpec::new("Off-Path Chat Test")
                .root_user("hello")
                .root_assy("hi back")
                .branch("$root_assistant", |b| {
                    b.name("branchA").assy("branch A");
                })
                .branch("$root_assistant", |b| {
                    b.name("branchB").assy("branch B");
                })
                // Navigate to branchA.
                .switch_sibling("$branchA", 2)
                // Try to chat from branchB without switching — should panic.
                .chat("$branchB", "message on B", |c| {
                    c.name_user("branchB_user").name("branchB_assy").take()
                }),
        )
        .await;
}

/// Test that branch off the active path panics during grow().
#[tokio::test]
#[should_panic(expected = "is not reachable from the active path")]
async fn test_branch_off_path_panics() {
    let _forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await
        .grow(
            &TreeSpec::new("Off-Path Branch Test")
                .root_user("hello")
                .root_assy("hi back")
                .branch("$root_assistant", |b| {
                    b.name("branchA").assy("branch A");
                })
                .branch("$root_assistant", |b| {
                    b.name("branchB").assy("branch B");
                })
                // Navigate to branchA.
                .switch_sibling("$branchA", 2)
                // Try to branch from branchB without switching — should panic.
                .branch("$branchB", |b| {
                    b.name("branchB_extra").assy("extra branch B");
                }),
        )
        .await;
}
