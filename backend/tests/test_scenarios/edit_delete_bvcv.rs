//! Edit/Delete bvcv: verify the public edit (PUT) and delete (DELETE) APIs
//! carry and validate the bvcv contract.
//!
//! - edit rejects a target off the viewed path with a 400 ("does not match
//!   child's variant") and persists the sparse bvcv map on 2xx.
//! - delete rejects a viewed leaf ("navigate to a different sibling") and a
//!   root with children ("cannot delete root message") with 400s, deletes a
//!   non-viewed leaf, and performs a reparenting delete (children move onto
//!   the grandparent, the view repoints through the deleted node) on 2xx.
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
//! and the viewed path ends at B_a2.

use std::collections::HashMap;

use crate::testkit::{Forest, ForestGrow, TreeSpec};

/// The base spec shared by all cases (6 messages; see module docs for the
/// tree shape). Content strings are mutually non-prefix so content-prefix
/// label resolution could never collide.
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

/// Raw GET of the first conversation — returns the parsed body. The
/// persisted `branch_viewed_child_variant` map is sparse (non-defaults only)
/// and UUID-keyed.
async fn get_conversation(forest: &Forest) -> serde_json::Value {
    let first_conv = forest.first_conv_id();
    let resp = forest
        .client
        .get(format!("{}/conversations/{}", forest.base_url, first_conv))
        .send()
        .await
        .expect("GET conversation");
    let status = resp.status();
    let body: serde_json::Value = resp.json().await.expect("conversation body is JSON");
    assert!(
        status.is_success(),
        "GET conversation returned {}: {}",
        status,
        body
    );
    body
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

/// 1. Edit on the viewed path → 2xx: B's content is updated, the response
///    carries the sparse stored bvcv, and the raw GET confirms the persisted
///    bvcv and the new content.
#[tokio::test]
async fn test_edit_viewed() {
    let mut forest = grow_base("Edit Viewed").await;
    let first_conv = forest.first_conv_id();

    // B is on the viewed path (root_user → B → B_u → B_a2); payload
    // {root_user: 2} passes the up-walk.
    let result = forest.edit("$B", "Edited second-pass findings.").await;
    assert!(result.is_ok(), "edit of on-path B should succeed");
    let result = result.unwrap();

    // Response bvcv: the sparse stored non-defaults for the conversation
    // (B's own entry is 1 — the default — so it is not present).
    assert_bvcv(
        &forest,
        &result.branch_viewed_child_variant,
        &[("root_user", 2), ("B_u", 2)],
    );

    // Refetched tree: B's new content, 6 messages unchanged.
    let tree = forest.trees.get(&first_conv).expect("no tree found");
    assert_eq!(tree.message_count(), 6, "tree should still have 6 messages");
    tree.assert_content("$B", "Edited second-pass findings.");

    // Raw GET confirms persisted bvcv and the new content.
    let body = get_conversation(&forest).await;
    let ctx = forest.branches.get(&first_conv).expect("no branches ctx");
    let bvcv = &body["branch_viewed_child_variant"];
    assert_eq!(
        bvcv[&ctx.require_id("$root_user")].as_i64(),
        Some(2),
        "persisted root_user bvcv should be 2"
    );
    assert_eq!(
        bvcv[&ctx.require_id("$B_u")].as_i64(),
        Some(2),
        "persisted B_u bvcv should be 2"
    );
    assert_eq!(
        bvcv.as_object().expect("bvcv is object").len(),
        2,
        "sparse bvcv should have exactly 2 entries, got {:?}",
        bvcv
    );
    let messages = body["messages"].as_array().expect("messages array");
    let b_content = messages
        .iter()
        .find(|m| m["id"] == ctx.require_id("$B"))
        .expect("B present in messages")["content"]
        .as_str()
        .expect("content is string");
    assert_eq!(
        b_content, "Edited second-pass findings.",
        "persisted B content should be the new content"
    );
}

/// 2. Edit off the viewed path → 400: after switching to view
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

    // Source tree is unchanged: 6 messages, B still has its original
    // (grow-time) content.
    let tree = forest.trees.get(&first_conv).expect("no tree found");
    let ctx = forest.branches.get(&first_conv).expect("no branches ctx");
    let cached_b_content = tree
        .messages
        .get(&ctx.require_id("$B"))
        .expect("B in grow-time tree")
        .content
        .clone();
    let body = get_conversation(&forest).await;
    let messages = body["messages"].as_array().expect("messages array");
    assert_eq!(messages.len(), 6, "tree should be unchanged (6 messages)");
    let b_content = messages
        .iter()
        .find(|m| m["id"] == ctx.require_id("$B"))
        .expect("B present in messages")["content"]
        .as_str()
        .expect("content is string");
    assert_eq!(
        b_content, &cached_b_content,
        "B should still have its original content"
    );
}

/// 3. Two 400s while viewing root_assistant: deleting the viewed leaf is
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
    let body = get_conversation(&forest).await;
    let messages = body["messages"].as_array().expect("messages array");
    assert_eq!(messages.len(), 6, "tree should be unchanged (6 messages)");
}

/// 4. Delete a non-viewed leaf → 2xx: root_assistant (v1) is not the viewed
///    child (bvcv[root_user] = 2 == B), so the delete succeeds; 5 messages
///    remain, B's subtree is intact, and the raw GET confirms the persisted
///    bvcv.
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

    // Raw GET confirms the persisted bvcv and the deletion.
    let body = get_conversation(&forest).await;
    let ctx = forest.branches.get(&first_conv).expect("no branches ctx");
    let bvcv = &body["branch_viewed_child_variant"];
    assert_eq!(
        bvcv[&ctx.require_id("$root_user")].as_i64(),
        Some(2),
        "persisted root_user bvcv should be 2"
    );
    assert_eq!(
        bvcv[&ctx.require_id("$B_u")].as_i64(),
        Some(2),
        "persisted B_u bvcv should be 2"
    );
    assert_eq!(
        bvcv.as_object().expect("bvcv is object").len(),
        2,
        "sparse bvcv should have exactly 2 entries, got {:?}",
        bvcv
    );
    let messages = body["messages"].as_array().expect("messages array");
    assert_eq!(messages.len(), 5, "5 messages should persist");
    let gone = ctx.require_id("$root_assistant");
    assert!(
        messages.iter().all(|m| m["id"] != gone),
        "root_assistant should be gone from the persisted tree"
    );
}

/// 5. Delete a non-leaf → 2xx reparent + repoint: B_a2 (assistant, v2) is
///    removed; its child B_a2_u is reparented onto B_u at variant 2 (B_u's
///    other child B_a1 is v1 → max_other = 1, k = 1 → 1 + 1 = 2); the client
///    views through B_a2 (payload[B_u] = 2) with payload[B_a2] = 1, so the
///    view repoints to B_a2_u. 7 messages total.
#[tokio::test]
async fn test_delete_reparent() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await;
    let forest = forest
        .grow(
            base_spec("Delete Reparent").chat("$B_a2", "Dig deeper into the branch", |c| {
                c.name_user("B_a2_u").name("B_a2_s").take()
            }),
        )
        .await;
    let mut forest = forest;
    let first_conv = forest.first_conv_id();

    // Tracked bvcv = {root_user: 2, B: 1, B_u: 2, B_a2: 1}; the viewed path
    // ends at B_a2_s.
    let result = forest.delete("$B_a2").await;
    assert!(
        result.is_ok(),
        "reparenting delete of B_a2 should succeed"
    );
    let result = result.unwrap();

    // Response bvcv: B_a2's own entry is skipped (the row is gone); B_u is
    // repointed to B_a2_u's new variant (2).
    assert_bvcv(
        &forest,
        &result.branch_viewed_child_variant,
        &[("root_user", 2), ("B_u", 2)],
    );

    // 7 messages total (8 - B_a2); $B_a2 is gone from the refetched tree.
    let tree = forest.trees.get(&first_conv).expect("no tree found");
    assert_eq!(tree.message_count(), 7, "only B_a2 should be deleted");
    let ctx = forest.branches.get(&first_conv).expect("no branches ctx");
    let b_a2_id = ctx.require_id("$B_a2");
    assert!(
        tree.messages.get(&b_a2_id).is_none(),
        "$B_a2 should be gone from the refetched tree"
    );

    // Reparent math: B_a2_u → (B_u, v2); B_a2_s follows as (B_a2_u, v1).
    tree.assert_parent("$B_a2_u", "$B_u")
        .assert_variant("$B_a2_u", 2)
        .assert_parent("$B_a2_s", "$B_a2_u")
        .assert_variant("$B_a2_s", 1);

    // Raw GET confirms the reparent, the variant, and the bvcv node-by-node.
    let body = get_conversation(&forest).await;
    let messages = body["messages"].as_array().expect("messages array");
    assert_eq!(messages.len(), 7, "7 messages should persist");
    let b_u_id = ctx.require_id("$B_u");
    let b_a2_u_id = ctx.require_id("$B_a2_u");
    let b_a2_s_id = ctx.require_id("$B_a2_s");
    let find = |id: &str| {
        messages
            .iter()
            .find(|m| m["id"] == id)
            .expect("message present in persisted tree")
    };
    assert_eq!(
        find(&b_a2_u_id)["parent_message_id"].as_str(),
        Some(b_u_id.as_str()),
        "B_a2_u should be reparented to B_u"
    );
    assert_eq!(
        find(&b_a2_u_id)["variant"].as_i64(),
        Some(2),
        "B_a2_u should have new variant 2"
    );
    assert_eq!(
        find(&b_a2_s_id)["parent_message_id"].as_str(),
        Some(b_a2_u_id.as_str()),
        "B_a2_s should remain a child of B_a2_u"
    );
    assert_eq!(
        find(&b_a2_s_id)["variant"].as_i64(),
        Some(1),
        "B_a2_s should keep variant 1"
    );
    let bvcv = &body["branch_viewed_child_variant"];
    assert_eq!(
        bvcv[&b_u_id].as_i64(),
        Some(2),
        "persisted B_u bvcv should be repointed to 2"
    );
    assert_eq!(
        bvcv[&ctx.require_id("$root_user")].as_i64(),
        Some(2),
        "persisted root_user bvcv should be 2"
    );
    assert!(
        bvcv.get(&b_a2_id).is_none(),
        "B_a2's bvcv entry should be gone with its row"
    );
    assert_eq!(
        bvcv.as_object().expect("bvcv is object").len(),
        2,
        "sparse bvcv should have exactly 2 entries, got {:?}",
        bvcv
    );
}
