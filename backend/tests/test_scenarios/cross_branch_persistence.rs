//! Cross-Branch Persistence: verify that branch_viewed_child_variant (bvcv)
//! navigation state persists correctly when navigating across multiple
//! parallel branches, and that the backend's validation catches stale bvcv.
//!
//! SPEC (tree structure):
//!
//!   root_user (no parent — User)
//!     ├── root_assistant (v1, parent=root_user — Assistant)
//!     ├── alt_a (v2, parent=root_user — Assistant)
//!     │     └── alt_a_user (v1, parent=alt_a — User)
//!     │           ├── alt_a1 (v1, parent=alt_a_user — Assistant)
//!     │           └── alt_a2 (v2, parent=alt_a_user — Assistant) [Phase 2 branch]
//!     ├── alt_b (v3, parent=root_user — Assistant)
//!     │     └── alt_b_user (v1, parent=alt_b — User)
//!     │           ├── alt_b1 (v1, parent=alt_b_user — Assistant)
//!     │           └── alt_b2 (v2, parent=alt_b_user — Assistant) [Phase 2 branch]
//!     └── alt_c (v4, parent=root_user — Assistant)
//!           └── alt_c_user (v1, parent=alt_c — User)
//!                 ├── alt_c1 (v1, parent=alt_c_user — Assistant)
//!                 └── alt_c2 (v2, parent=alt_c_user — Assistant) [Phase 2 branch]
//!
//! Branching creates siblings (same parent as target). Chat creates user→assistant pairs.
//! Phase 2 branches from each Phase 1 leaf to create a second variant under each.

use crate::testkit::{Forest, ForestAssert, ForestGrow, TreeSpec};

/// Test that bvcv navigation state persists across multiple branches
/// and that the backend correctly validates accumulated navigation state.
#[tokio::test]
async fn test_cross_branch_persistence() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await;

    // ── Build entire tree in a single grow() call ──────────────────────
    // Each grow() creates a new conversation with root messages. All
    // navigation (switch_sibling) and chat operations for this test fit
    // into one spec — the testkit accumulates bvcv state during grow().
    //
    // Phase 2 branches from each Phase 1 leaf to create a second variant.
    // Navigation alternates: switch to a leaf, branch from it, repeat.
    // The visibility gate uses bvcv to determine reachability — each
    // switch_sibling must target a node reachable from current bvcv state.

    let forest = forest
        .grow(
            TreeSpec::new("Cross-Branch Persistence")
                .root_user("Analyze these applications")
                .root_assy("Here are my findings.")
                // Three first-level branches: all siblings under root_user.
                // Each branch moves the viewed child to the new sibling, so re-view
                // root_assistant (as a user would) before branching from it again.
                .branch("$root_assistant", |b| {
                    b.name("alt_a").assy("Candidate 1: Google, senior engineer");
                })
                .switch_sibling("$alt_a", 1)
                .branch("$root_assistant", |b| {
                    b.name("alt_b").assy("Candidate 2: Meta, staff engineer");
                })
                .switch_sibling("$alt_b", 1)
                .branch("$root_assistant", |b| {
                    b.name("alt_c").assy("Candidate 3: Apple, principal engineer");
                })
                // ── Phase 1: Navigate to each branch, chat there ────────
                .switch_sibling("$alt_c", 2)
                .chat("$alt_a", "Tell me more about the Google candidate", |c| {
                    c.name_user("alt_a_user").name("alt_a1").take()
                })
                .switch_sibling("$alt_a", 3)
                .chat("$alt_b", "Tell me more about the Meta candidate", |c| {
                    c.name_user("alt_b_user").name("alt_b1").take()
                })
                .switch_sibling("$alt_b", 4)
                .chat("$alt_c", "Tell me more about the Apple candidate", |c| {
                    c.name_user("alt_c_user").name("alt_c1").take()
                })
                // ── Phase 2: Branch from each Phase 1 leaf ──────────────
                // Navigate to alt_a first (sibling of alt_c on active path),
                // then to alt_a1 (sibling of alt_c1).
                .switch_sibling("$alt_c", 2)
                // re-view of already-viewed sibling — dropped (noop under strict switch_sibling)
                .branch("$alt_a1", |b| {
                    b.name("alt_a2").assy("Comparison of Google to others.");
                })
                // Navigate to alt_c (sibling of alt_a), then to alt_c1.
                .switch_sibling("$alt_a", 4)
                // re-view of already-viewed sibling — dropped (noop under strict switch_sibling)
                .branch("$alt_c1", |b| {
                    b.name("alt_c2").assy("Comparison of Apple to others.");
                })
                // Navigate to alt_b (sibling of alt_c), then to alt_b1.
                .switch_sibling("$alt_c", 3)
                // re-view of already-viewed sibling — dropped (noop under strict switch_sibling)
                .branch("$alt_b1", |b| {
                    b.name("alt_b2").assy("Comparison of Meta to others.");
                }),
        )
        .await;

    // ── Phase 2 assertions ────────────────────────────────────────────────

    // 14 messages: 2 root + 3 branches + 6 from 3 Phase 1 chats (2 each)
    // + 3 Phase 2 branches (alt_a2, alt_c2, alt_b2)
    forest.assert_node_count(14);

    // After the final op (branch("$alt_b1") → alt_b2), the viewed child of
    // alt_b_user moves to alt_b2 (v2); root_user still views alt_b (v3) from
    // the last switch_sibling("$alt_c", 3). So the active path is:
    // root_user(v1) → alt_b(v3) → alt_b_user(v1) → alt_b2(v2).
    // (alt_b and alt_a are siblings under root_user — they can't both appear
    // on one root→leaf path, so the depth is 4, not 5.)
    let first_conv = forest.trees.keys().next().cloned().expect("no conversations");
    let tree = forest.trees.get(&first_conv).expect("no tree found");
    let path_variants = &tree.selected_path_variants;
    assert_eq!(
        path_variants.len(),
        4,
        "selected_path_variants depth should be 4, got {}",
        path_variants.len()
    );
    let variants: Vec<i64> = path_variants.iter().map(|(_, v)| *v).collect();
    assert_eq!(
        variants,
        vec![1, 3, 1, 2],
        "variant values should be [1,3,1,2], got {:?}",
        variants
    );
    for (id, _variant) in path_variants {
        assert!(
            tree.messages.contains_key(id),
            "selected_path_variants ID ({}) not found in messages",
            id
        );
    }

    // Variant numbers.
    forest.assert_variant("$root_assistant", 1);
    forest.assert_variant("$alt_a", 2);
    forest.assert_variant("$alt_b", 3);
    forest.assert_variant("$alt_c", 4);
    forest.assert_variant("$alt_a1", 1);
    forest.assert_variant("$alt_b1", 1);
    forest.assert_variant("$alt_c1", 1);
    forest.assert_variant("$alt_a2", 2);
    forest.assert_variant("$alt_b2", 2);
    forest.assert_variant("$alt_c2", 2);

    // Parent relationships — branching creates siblings (same parent as target).
    forest.assert_parent("$alt_a", "$root_user");
    forest.assert_parent("$alt_b", "$root_user");
    forest.assert_parent("$alt_c", "$root_user");
    forest.assert_parent("$alt_a_user", "$alt_a");
    forest.assert_parent("$alt_b_user", "$alt_b");
    forest.assert_parent("$alt_c_user", "$alt_c");
    forest.assert_parent("$alt_a1", "$alt_a_user");
    forest.assert_parent("$alt_b1", "$alt_b_user");
    forest.assert_parent("$alt_c1", "$alt_c_user");
    forest.assert_parent("$alt_a2", "$alt_a_user");
    forest.assert_parent("$alt_b2", "$alt_b_user");
    forest.assert_parent("$alt_c2", "$alt_c_user");

    // Sibling counts (children of each node).
    forest.assert_sibling_count("$root_user", 4); // root_assistant + alt_a + alt_b + alt_c
    forest.assert_sibling_count("$alt_a_user", 2); // alt_a1 + alt_a2
    forest.assert_sibling_count("$alt_b_user", 2); // alt_b1 + alt_b2
    forest.assert_sibling_count("$alt_c_user", 2); // alt_c1 + alt_c2
    // alt_a1/alt_b1/alt_c1 have no children — alt_a2/b2/c2 are their SIBLINGS
    // (branch() gives the new node the target's parent), not their children.
    forest.assert_sibling_count("$alt_a1", 0);
    forest.assert_sibling_count("$alt_b1", 0);
    forest.assert_sibling_count("$alt_c1", 0);

    // Content assertions — mock provider echoes user message in reply.
    forest.assert_reply_contains("$alt_a1", "Google");
    forest.assert_reply_contains("$alt_b1", "Meta");
    forest.assert_reply_contains("$alt_c1", "Apple");
    forest.assert_reply_contains("$alt_a2", "Google");
    forest.assert_reply_contains("$alt_b2", "Meta");
    forest.assert_reply_contains("$alt_c2", "Apple");

    // ── DB-level bvcv persistence verification ───────────────────────────

    // After the final Phase 2 op (branch("$alt_b1") → alt_b2), root_user's
    // bvcv should still reflect the last navigation (alt_b).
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

    // bvcv should be 3 (alt_b): the last navigation was
    // switch_sibling("$alt_c", 3), and no later op touches root_user.
    assert_eq!(
        bvcv, 3,
        "root_user bvcv should be 3 (alt_b, preserved from Phase 2), got {}",
        bvcv
    );
}

