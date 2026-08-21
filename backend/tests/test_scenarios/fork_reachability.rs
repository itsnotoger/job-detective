//! Fork Reachability: verify the public fork API validates navigation state
//! (rejecting a forking point off the viewed path) and produces a structurally
//! linear, all-variant-1 clone in a new conversation.
//!
//! SPEC (tree structure):
//!
//!   root_user (no parent — User)
//!     ├── root_assistant (v1, parent=root_user — Assistant)
//!     └── alt1 (v2, parent=root_user — Assistant) [branch]
//!
//! After the branch op, the viewed child under root_user is alt1, so the
//! testkit's tracked bvcv is { root_user → 2 }.

use crate::testkit::{Forest, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_fork_reachability() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await;

    let forest = forest
        .grow(
            TreeSpec::new("Fork Reachability")
                .root_user("Analyze these applications")
                .root_assy("Here are my findings.")
                .branch("$root_assistant", |b| {
                    b.name("alt1").assy("Alternate finding.");
                }),
        )
        .await;

    let mut forest = forest;
    let first_conv = forest.first_conv_id();

    // ── Negative: forking point off the viewed path → 400 ────────────────
    // Tracked bvcv[root_user] = 2 (viewing alt1), but root_assistant is
    // variant 1 under root_user → mismatch → 400.
    let negative = forest.fork("$root_assistant").await;
    assert!(
        negative.is_err(),
        "fork at root_assistant should be rejected"
    );
    let err = negative.unwrap_err();
    assert!(
        err.contains("does not match child's variant"),
        "unexpected rejection message: {}",
        err
    );

    // Source conversation is untouched: still 3 messages.
    let tree = forest.trees.get(&first_conv).expect("no tree found");
    assert_eq!(
        tree.message_count(),
        3,
        "source tree should be unchanged"
    );

    // ── Positive: forking the viewed child → linear clone ────────────────
    let positive = forest.fork("$alt1").await;
    let positive = positive.unwrap();
    let new_conv = positive.new_conversation_id.clone();

    // Clone's bvcv map is empty (no navigation state in a fresh conversation).
    assert!(
        positive.branch_viewed_child_variant.is_empty(),
        "clone bvcv should be empty, got {:?}",
        positive.branch_viewed_child_variant
    );

    // Clone's selected path: depth 2, all variant 1.
    assert_eq!(
        positive.selected_path_variants.len(),
        2,
        "clone selected path should have depth 2, got {:?}",
        positive.selected_path_variants
    );
    for (id, variant) in &positive.selected_path_variants {
        assert_eq!(
            *variant, 1,
            "clone path variant for {} should be 1",
            id
        );
    }

    // Structural linearity: 2 messages, exactly one root, exactly one
    // child link (root → leaf), and every message is variant 1.
    let clone = forest
        .trees
        .get(&new_conv)
        .expect("forked conversation not registered");
    assert_eq!(
        clone.message_count(),
        2,
        "clone should have 2 messages"
    );
    let mut roots = 0;
    let mut child_links = 0;
    for m in clone.messages.values() {
        if m.parent_message_id.is_none() {
            roots += 1;
        } else {
            child_links += 1;
        }
        assert_eq!(
            m.variant, 1,
            "clone message {} should be variant 1",
            &m.id[..8]
        );
    }
    assert_eq!(roots, 1, "clone should have exactly one root");
    assert_eq!(
        child_links, 1,
        "clone should be a linear chain (one child link)"
    );

    // Source persistence: the fork request's bvcv (root_user → 2) is written
    // to the source conversation. GET returns the sparse, non-default map.
    let root_user_id = forest
        .branches
        .get(&first_conv)
        .expect("no branches ctx")
        .require_id("$root_user");
    let resp = forest
        .client
        .get(format!(
            "{}/conversations/{}",
            forest.base_url, first_conv
        ))
        .send()
        .await
        .expect("GET source conversation");
    let body: serde_json::Value = resp.json().await.expect("source body is JSON");
    let persisted: i64 = body["branch_viewed_child_variant"][&root_user_id]
        .as_i64()
        .expect("source root_user bvcv should be persisted");
    assert_eq!(
        persisted, 2,
        "source root_user bvcv should be 2 (alt1), got {}",
        persisted
    );
}
