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
//! The positive fork is a SPEC step (`fork("$alt1", "Fork Clone")`) replayed
//! over the public API during grow; the negative fork (off-path forking
//! point → 400) stays a runtime op, since spec arms panic pre-HTTP on
//! off-path targets.
//!
//! After the branch op, the viewed child under root_user is alt1, so the
//! testkit's tracked bvcv is { root_user → 2 }.

use crate::testkit::{Forest, ForestAssert, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_fork_reachability() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await;

    // Positive fork moves INTO the spec: grow replays it over the public API.
    let mut forest = forest
        .grow(
            TreeSpec::new("Fork Reachability")
                .root_user("Analyze these applications")
                .root_assy("Here are my findings.")
                .branch("$root_assistant", |b| {
                    b.name("alt1").assy("Alternate finding.");
                })
                .fork("$alt1", "Fork Clone"),
        )
        .await;

    let first_conv = forest.first_conv_id();

    // ── Negative: forking point off the viewed path → 400 (runtime) ─────
    // Tracked bvcv[root_user] = 2 (viewing alt1); root_assistant is v1 →
    // mismatch → 400.
    let negative = forest.fork("$root_assistant").await;
    assert!(negative.is_err(), "fork at root_assistant should be rejected");
    let err = negative.unwrap_err();
    assert!(
        err.contains("does not match child's variant"),
        "unexpected rejection message: {}",
        err
    );

    // Source conversation is untouched: still 3 messages.
    let tree = forest.trees.get(&first_conv).expect("no tree found");
    assert_eq!(tree.message_count(), 3, "source tree should be unchanged");

    // ── Clone: linear, all-variant-1, empty bvcv ────────────────────────
    let new_conv = forest
        .name_to_id
        .get("Fork Clone")
        .expect("Fork Clone conversation not found");
    let clone = forest.trees.get(new_conv).expect("forked conversation not registered");
    assert_eq!(clone.message_count(), 2, "clone should have 2 messages");
    assert!(
        clone.branch_viewed_child_variant.is_empty(),
        "clone bvcv should be empty, got {:?}",
        clone.branch_viewed_child_variant
    );
    clone.assert_selected_path(&[1, 1]);
    let mut roots = 0;
    let mut child_links = 0;
    for m in clone.messages.values() {
        if m.parent_message_id.is_none() {
            roots += 1;
        } else {
            child_links += 1;
        }
        assert_eq!(m.variant, 1, "clone message {} should be variant 1", &m.id[..8]);
    }
    assert_eq!(roots, 1, "clone should have exactly one root");
    assert_eq!(child_links, 1, "clone should be a linear chain (one child link)");

    // Source persistence: the fork's bvcv (root_user → 2) is persisted in the
    // source conversation — exactly one sparse entry.
    forest.assert_persisted_bvcv(&[("root_user", 2)]);
}
