//! Edit/Delete bvcv: verify the public edit (PUT) and delete (DELETE) APIs
//! carry and validate the bvcv contract.
//!
//! Spec-level (replayed over the public API during grow):
//! - edit persists the new content and leaves the tree fully navigable
//!   (a branch AFTER the edit succeeds).
//! - reparenting delete: the deleted node's child reattaches onto the
//!   grandparent with deterministic variant math, the view repoints through
//!   the deleted node, and a chat AFTER the delete proves grow continues
//!   correctly over the restructured mirror.
//!
//! Runtime (off-path/400 negatives and the PUT/DELETE response-bvcv surface
//! — spec arms panic pre-HTTP on off-path targets, so these stay runtime):
//! - edit on the viewed path (PUT response carries the sparse stored map).
//! - edit rejects a target off the viewed path with a 400 ("does not match
//!   child's variant"), leaving the tree unchanged.
//! - delete rejects a viewed leaf ("navigate to a different sibling") and a
//!   root with children ("cannot delete root message") with 400s.
//! - delete of a non-viewed leaf (DELETE response carries the sparse map).
//!
//! Base tree (6 messages), grown per case (parallel-test isolation):
//!
//!   root_user (v1)
//!   ├── root_assistant (v1)  [leaf]
//!   └── B (v2)  [branch of root_assistant]
//!       └── B_u (v1, user)
//!           ├── B_a1 (v1, assy)  [leaf]
//!           └── B_a2 (v2, assy)  [branch of B_a1]  [leaf]
//!
//! After the base spec the tracked bvcv is { root_user: 2, B: 1, B_u: 2 }
//! and the viewed path ends at B_a2. Content strings are mutually non-prefix
//! so content-prefix label resolution could never collide.

use std::collections::HashMap;

use crate::testkit::{Forest, ForestAssert, ForestGrow, TreeSpec};

/// The base spec shared by all cases (6 messages; see module docs for the
/// tree shape).
fn base_spec(name: &str) -> TreeSpec {
    TreeSpec::new(name)
        .root_user("Analyze these applications")
        .root_assy("Here are my findings.")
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

async fn grow_base(name: &str) -> Forest {
    Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await
        .grow(base_spec(name))
        .await
}

/// Assert a response's sparse bvcv map (UUID-keyed, exactly as returned by
/// the backend) equals the expected label→variant entries.
fn assert_bvcv(forest: &Forest, map: &HashMap<String, i64>, expected: &[(&str, i64)]) {
    let first_conv = forest.first_conv_id();
    let ctx = &forest.branches[&first_conv];
    let mut expected_map = HashMap::new();
    for (label, variant) in expected {
        expected_map.insert(ctx.require_id(&format!("${label}")), *variant);
    }
    assert_eq!(
        map, &expected_map,
        "response bvcv should be {:?} (label→variant), got {:?} (uuid-keyed)",
        expected, map
    );
}

/// 1. Spec-level edit (public PUT) replayed during grow: the edit is
///    persisted, the tree stays fully navigable (a branch AFTER the edit
///    succeeds), and the branch invariants hold (sibling parent, variant 2).
///    Absorbs the old branch_flow test (edit → branch reply + invariants).
#[tokio::test]
async fn test_spec_edit() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await
        .grow(
            TreeSpec::new("Spec Edit")
                .root_user("hello")
                .root_assy("mock: hello")
                .edit("$root_user", "hello 2")
                .branch("$root_assistant", |b| {
                    b.name("B").assy("Second-pass findings.");
                }),
        )
        .await;

    forest.assert_node_count(3);
    let first_conv = forest.first_conv_id();
    let tree = forest.trees.get(&first_conv).expect("no tree found");

    // The edit persisted via the public PUT (checked directly — stronger
    // than inferring through the mock's echo).
    tree.assert_content("$root_user", "hello 2");

    // The post-edit branch: B is a sibling of root_assistant under root_user.
    tree.assert_parent("$B", "$root_user").assert_variant("$B", 2);
    // The branch reply echoes the branch node's declared content (mock).
    forest.assert_reply_contains("$B", "Second-pass findings.");

    // Persisted bvcv: the branch moved the view to B (v2) — exactly one entry.
    forest.assert_persisted_bvcv(&[("root_user", 2)]);
}

/// 2. Edit on the viewed path → 2xx: B's content is updated and the PUT
///    response carries the sparse stored bvcv (the response surface the
///    frontend syncs from — distinct from GET persistence).
#[tokio::test]
async fn test_edit_viewed() {
    let mut forest = grow_base("Edit Viewed").await;
    let first_conv = forest.first_conv_id();

    // B is on the viewed path (root_user → B → B_u → B_a2); payload
    // {root_user: 2} passes the up-walk.
    let result = forest.edit("$B", "Edited second-pass findings.").await;
    assert!(result.is_ok(), "edit of on-path B should succeed");
    let result = result.unwrap();

    // Response bvcv: the sparse stored non-defaults (B's own entry is 1 —
    // the default — so it is not present).
    assert_bvcv(
        &forest,
        &result.branch_viewed_child_variant,
        &[("root_user", 2), ("B_u", 2)],
    );

    // Refetched tree: B's new content, 6 messages unchanged.
    let tree = forest.trees.get(&first_conv).expect("no tree found");
    assert_eq!(tree.message_count(), 6, "tree should still have 6 messages");
    tree.assert_content("$B", "Edited second-pass findings.");

    // GET persistence: exactly the same two sparse entries.
    forest.assert_persisted_bvcv(&[("root_user", 2), ("B_u", 2)]);
}

/// 3. Edit off the viewed path → 400: after switching to view
///    root_assistant, B is off-path and the edit is rejected with
///    "does not match child's variant"; the source tree is unchanged.
#[tokio::test]
async fn test_edit_offpath() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await;
    let forest = forest
        .grow(base_spec("Edit Offpath").switch_sibling("$B", 1))
        .await;
    let mut forest = forest;
    let first_conv = forest.first_conv_id();

    // Tracked bvcv = {root_user: 1, B: 1, B_u: 2}; the viewed path is
    // root_user → root_assistant, so B (variant 2) is OFF the viewed path.
    let negative = forest.edit("$B", "Edited second-pass findings.").await;
    assert!(
        negative.is_err(),
        "edit of off-path B should be rejected"
    );
    let err = negative.unwrap_err();
    assert!(
        err.contains("does not match child's variant"),
        "unexpected rejection message: {}",
        err
    );

    // Source tree unchanged (the 400 early-returned without refetch): 6
    // messages, B still has its grow-time content.
    let tree = forest.trees.get(&first_conv).expect("no tree found");
    assert_eq!(tree.message_count(), 6, "tree should be unchanged (6 messages)");
    tree.assert_content("$B", "Second-pass findings.");
}

/// 4. Two 400s while viewing root_assistant: deleting the viewed leaf is
///    rejected ("navigate to a different sibling"), and deleting the root
///    with children is rejected ("cannot delete root message"); the tree is
///    unchanged.
#[tokio::test]
async fn test_delete_viewed_leaf_and_root() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await;
    let forest = forest
        .grow(base_spec("Delete Viewed Leaf And Root").switch_sibling("$B", 1))
        .await;
    let mut forest = forest;

    // Viewing root_assistant (bvcv[root_user] = 1 == root_assistant v1): it
    // is the viewed leaf, with nothing to fall back to.
    let leaf = forest.delete("$root_assistant").await;
    assert!(
        leaf.is_err(),
        "deleting the viewed leaf should be rejected"
    );
    let err = leaf.unwrap_err();
    assert!(
        err.contains("navigate to a different sibling"),
        "unexpected rejection message: {}",
        err
    );

    // The root has children (root_assistant, B) — no parent to attach them to.
    let root = forest.delete("$root_user").await;
    assert!(
        root.is_err(),
        "deleting a root with children should be rejected"
    );
    let err = root.unwrap_err();
    assert!(
        err.contains("cannot delete root message"),
        "unexpected rejection message: {}",
        err
    );

    // Tree unchanged: 6 messages.
    let first_conv = forest.first_conv_id();
    let tree = forest.trees.get(&first_conv).expect("no tree found");
    assert_eq!(tree.message_count(), 6, "tree should be unchanged (6 messages)");
}

/// 5. Delete a non-viewed leaf → 2xx: root_assistant (v1) is not the viewed
///    child (bvcv[root_user] = 2 == B), so the delete succeeds; 5 messages
///    remain, B's subtree is intact, and the DELETE response carries the
///    sparse stored bvcv.
#[tokio::test]
async fn test_delete_nonviewed_leaf() {
    let mut forest = grow_base("Delete Nonviewed Leaf").await;
    let first_conv = forest.first_conv_id();

    let result = forest.delete("$root_assistant").await;
    assert!(
        result.is_ok(),
        "deleting a non-viewed leaf should succeed"
    );
    let result = result.unwrap();

    // Response bvcv: the sparse stored non-defaults.
    assert_bvcv(
        &forest,
        &result.branch_viewed_child_variant,
        &[("root_user", 2), ("B_u", 2)],
    );

    // 5 messages remain; B's subtree is intact.
    let tree = forest.trees.get(&first_conv).expect("no tree found");
    assert_eq!(tree.message_count(), 5, "one message should be deleted");
    tree.assert_parent("$B", "$root_user")
        .assert_variant("$B", 2)
        .assert_parent("$B_u", "$B")
        .assert_variant("$B_u", 1)
        .assert_parent("$B_a1", "$B_u")
        .assert_variant("$B_a1", 1)
        .assert_parent("$B_a2", "$B_u")
        .assert_variant("$B_a2", 2);

    // GET persistence: the same two sparse entries; the deleted node is gone.
    forest.assert_persisted_bvcv(&[("root_user", 2), ("B_u", 2)]);
    forest.assert_absent("$root_assistant");
}

/// 6. Reparenting delete replayed during grow: B_a2 is deleted; its child
///    B_a2_u reattaches onto B_u at variant 2 (B_a1 is v1 → max_other = 1,
///    k = 1 → 2); the view repoints through the deleted node (bvcv[B_u] = 2).
///    A chat AFTER the delete proves grow continues correctly over the
///    restructured CreatedTree mirror (9 messages total).
#[tokio::test]
async fn test_delete_reparent() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await
        .grow(
            base_spec("Delete Reparent")
                .chat("$B_a2", "Dig deeper into the branch", |c| {
                    c.name_user("B_a2_u").name("B_a2_s").take()
                })
                .delete("$B_a2")
                .chat("$B_a2_s", "Keep going", |c| {
                    c.name_user("B_a2_s_u").name("B_a2_s_s").take()
                }),
        )
        .await;

    forest.assert_node_count(9);
    let first_conv = forest.first_conv_id();
    let tree = forest.trees.get(&first_conv).expect("no tree found");

    // $B_a2 is gone; reparent math: B_a2_u → (B_u, v2); B_a2_s → (B_a2_u, v1).
    forest.assert_absent("$B_a2");
    tree.assert_parent("$B_a2_u", "$B_u")
        .assert_variant("$B_a2_u", 2)
        .assert_parent("$B_a2_s", "$B_a2_u")
        .assert_variant("$B_a2_s", 1);

    // Persisted bvcv: B_u repointed to B_a2_u's new variant (2).
    forest.assert_persisted_bvcv(&[("root_user", 2), ("B_u", 2)]);
}
