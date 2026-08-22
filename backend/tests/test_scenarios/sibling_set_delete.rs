//! Sibling-set delete: verify the public DELETE API's `delete_sibling_set`
//! modifier — the target's whole sibling set (every child of the target's
//! parent P) is deleted and each deleted sibling's children are reattached
//! to P under a single deterministic running counter (reparenting delete).
//!
//! - The repoint rule keys off the viewed sibling, not the target: the
//!   response bvcv repoints P to the viewed sibling's re-attached child,
//!   even when the target is a different sibling (case 2, where the viewed
//!   sibling is absent from the request payload and the default-1 fallback
//!   for `payload[S*]` is exercised).
//! - A viewed leaf sibling is rejected with a 400 ("viewed sibling ... is
//!   a leaf; navigate to a different sibling"), leaving the tree unchanged.
//! - A root target with children is rejected with a 400 ("cannot delete
//!   root message") — a root's "sibling set" degenerates to itself.
//! - A repoint that lands on the default variant (1) is dropped from the
//!   sparse stored map (case 4).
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

use std::collections::HashMap;

use crate::testkit::{Forest, ForestGrow, TreeSpec};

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

/// 1. Sibling-set delete on the viewed sibling (2xx): the whole sibling set
///    of B — root_assistant AND B — is deleted; R_u → (root_user, v1) and
///    B_u → (root_user, v2) (max_other = 0, S in variant order); R_a stays
///    R_u's v1 child, B_a1/B_a2 stay B_u's children. Repoint: the viewed
///    sibling is B (bvcv[root_user] = 2), payload[B] = 1 ⇒ C* = B_u ⇒
///    persist root_user → 2. 6 messages remain; raw GET confirms node-by-node.
#[tokio::test]
async fn test_sibling_set_reparent_repoint() {
    let mut forest = grow_base("Sibling Set Reparent Repoint").await;
    let first_conv = forest.first_conv_id();

    // Tracked bvcv non-defaults = {root_user: 2, B_u: 2}; payload =
    // {root_user: 2, B: 1}. Viewed path: root_user → B → B_u → B_a2.
    let result = forest.delete_sibling_set("$B").await;
    assert!(
        result.is_ok(),
        "sibling-set delete of B should succeed: {}",
        result.error
    );
    let result = result.unwrap();

    // Response bvcv: the sparse stored non-defaults — root_user is
    // repointed to 2; B_u keeps its persisted 2; deleted nodes' entries are
    // skipped.
    assert_bvcv(
        &forest,
        &result.branch_viewed_child_variant,
        &[("root_user", 2), ("B_u", 2)],
    );

    // 6 messages remain (8 - root_assistant - B).
    let tree = forest.trees.get(&first_conv).expect("no tree found");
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

    // Raw GET confirms parents, variants, and the bvcv node-by-node.
    let body = get_conversation(&forest).await;
    let ctx = forest.branches.get(&first_conv).expect("no branches ctx");
    let messages = body["messages"].as_array().expect("messages array");
    assert_eq!(messages.len(), 6, "6 messages should persist");
    let find = |id: &str| {
        messages
            .iter()
            .find(|m| m["id"] == id)
            .expect("message present in persisted tree")
    };
    assert!(
        messages.iter().all(|m| m["id"] != ctx.require_id("$root_assistant")),
        "root_assistant should be gone"
    );
    assert!(
        messages.iter().all(|m| m["id"] != ctx.require_id("$B")),
        "B should be gone"
    );
    assert_eq!(
        find(&ctx.require_id("$R_u"))["parent_message_id"].as_str(),
        Some(ctx.require_id("$root_user").as_str()),
        "R_u should be reattached to root_user"
    );
    assert_eq!(
        find(&ctx.require_id("$R_u"))["variant"].as_i64(),
        Some(1),
        "R_u should have new variant 1"
    );
    assert_eq!(
        find(&ctx.require_id("$B_u"))["parent_message_id"].as_str(),
        Some(ctx.require_id("$root_user").as_str()),
        "B_u should be reattached to root_user"
    );
    assert_eq!(
        find(&ctx.require_id("$B_u"))["variant"].as_i64(),
        Some(2),
        "B_u should have new variant 2"
    );
    assert_eq!(
        find(&ctx.require_id("$R_a"))["parent_message_id"].as_str(),
        Some(ctx.require_id("$R_u").as_str()),
        "R_a should stay a child of R_u"
    );
    assert_eq!(
        find(&ctx.require_id("$R_a"))["variant"].as_i64(),
        Some(1),
        "R_a should keep variant 1"
    );
    assert_eq!(
        find(&ctx.require_id("$B_a1"))["parent_message_id"].as_str(),
        Some(ctx.require_id("$B_u").as_str()),
        "B_a1 should stay a child of B_u"
    );
    assert_eq!(
        find(&ctx.require_id("$B_a2"))["parent_message_id"].as_str(),
        Some(ctx.require_id("$B_u").as_str()),
        "B_a2 should stay a child of B_u"
    );
    let bvcv = &body["branch_viewed_child_variant"];
    assert_eq!(
        bvcv[&ctx.require_id("$root_user")].as_i64(),
        Some(2),
        "persisted root_user bvcv should be repointed to 2"
    );
    assert_eq!(
        bvcv[&ctx.require_id("$B_u")].as_i64(),
        Some(2),
        "persisted B_u bvcv should keep 2"
    );
    assert!(
        bvcv.get(&ctx.require_id("$B")).is_none(),
        "B's bvcv entry should be gone with its row"
    );
    assert_eq!(
        bvcv.as_object().expect("bvcv is object").len(),
        2,
        "sparse bvcv should have exactly 2 entries, got {:?}",
        bvcv
    );
}

/// 2. Sibling-set delete where the target is NOT the viewed sibling (2xx):
///    the target is root_assistant (v1) but the view runs through B (v2).
///    The rule keys off the viewed sibling: B is absent from the request
///    payload (it is a sibling of the target, not an ancestor), so the
///    repoint uses the default-1 fallback for `payload[B]` — always correct
///    by the always-1 invariant. Same end state as case 1.
#[tokio::test]
async fn test_sibling_set_target_not_viewed() {
    let mut forest = grow_base("Sibling Set Target Not Viewed").await;
    let first_conv = forest.first_conv_id();

    // Tracked bvcv non-defaults = {root_user: 2, B_u: 2}; payload =
    // {root_user: 2, root_assistant: 1} — B (the viewed sibling) is NOT in
    // the payload.
    let result = forest.delete_sibling_set("$root_assistant").await;
    assert!(
        result.is_ok(),
        "sibling-set delete of root_assistant should succeed: {}",
        result.error
    );
    let result = result.unwrap();

    // Response bvcv: identical to case 1 — the repoint keys off the viewed
    // sibling B, not the target.
    assert_bvcv(
        &forest,
        &result.branch_viewed_child_variant,
        &[("root_user", 2), ("B_u", 2)],
    );

    // Same end state as case 1: 6 messages, both siblings gone, children
    // reattached.
    let tree = forest.trees.get(&first_conv).expect("no tree found");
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

    // Raw GET confirms node-by-node.
    let body = get_conversation(&forest).await;
    let ctx = forest.branches.get(&first_conv).expect("no branches ctx");
    let messages = body["messages"].as_array().expect("messages array");
    assert_eq!(messages.len(), 6, "6 messages should persist");
    let find = |id: &str| {
        messages
            .iter()
            .find(|m| m["id"] == id)
            .expect("message present in persisted tree")
    };
    assert!(
        messages.iter().all(|m| m["id"] != ctx.require_id("$root_assistant")),
        "root_assistant should be gone"
    );
    assert!(
        messages.iter().all(|m| m["id"] != ctx.require_id("$B")),
        "B should be gone"
    );
    assert_eq!(
        find(&ctx.require_id("$R_u"))["parent_message_id"].as_str(),
        Some(ctx.require_id("$root_user").as_str()),
        "R_u should be reattached to root_user"
    );
    assert_eq!(
        find(&ctx.require_id("$R_u"))["variant"].as_i64(),
        Some(1),
        "R_u should have new variant 1"
    );
    assert_eq!(
        find(&ctx.require_id("$B_u"))["parent_message_id"].as_str(),
        Some(ctx.require_id("$root_user").as_str()),
        "B_u should be reattached to root_user"
    );
    assert_eq!(
        find(&ctx.require_id("$B_u"))["variant"].as_i64(),
        Some(2),
        "B_u should have new variant 2"
    );
    let bvcv = &body["branch_viewed_child_variant"];
    assert_eq!(
        bvcv[&ctx.require_id("$root_user")].as_i64(),
        Some(2),
        "persisted root_user bvcv should be repointed to 2 (default-1 fallback on payload[B])"
    );
    assert_eq!(
        bvcv[&ctx.require_id("$B_u")].as_i64(),
        Some(2),
        "persisted B_u bvcv should keep 2"
    );
    assert!(
        bvcv.get(&ctx.require_id("$root_assistant")).is_none(),
        "root_assistant's bvcv entry should be gone with its row"
    );
    assert!(
        bvcv.get(&ctx.require_id("$B")).is_none(),
        "B's bvcv entry should be gone with its row"
    );
    assert_eq!(
        bvcv.as_object().expect("bvcv is object").len(),
        2,
        "sparse bvcv should have exactly 2 entries, got {:?}",
        bvcv
    );
}

/// 3. Viewed sibling is a leaf (400): switch the view to run through B_a1
///    (`.switch_sibling("$B_a2", 1)` sets bvcv[B_u] = 1, so the viewed
///    sibling under B_u is B_a1 — a leaf). The sibling-set delete of B_a1 is
///    rejected with "viewed sibling ... is a leaf"; the tree is unchanged.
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

    // Tree unchanged: 8 messages.
    let body = get_conversation(&forest).await;
    let messages = body["messages"].as_array().expect("messages array");
    assert_eq!(messages.len(), 8, "tree should be unchanged (8 messages)");
}

/// 4. Non-root parent (2xx): chat into B_a2 so P = B_u has a non-leaf
///    sibling B_a2 (child B_a2_u → B_a2_s) and a leaf sibling B_a1. The
///    whole set {B_a1, B_a2} is deleted; B_a2_u → (B_u, v1) (max_other = 0);
///    repoint: viewed sibling B_a2, payload[B_a2] = 1 ⇒ C* = B_a2_u ⇒ B_u →
///    1 (default ⇒ dropped from the sparse map). Response bvcv carries only
///    {root_user: 2}; 8 messages remain.
#[tokio::test]
async fn test_sibling_set_nonroot_parent() {
    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await;
    let forest = forest
        .grow(
            base_spec("Sibling Set Nonroot Parent").chat(
                "$B_a2",
                "Dig deeper into the branch",
                |c| {
                    c.name_user("B_a2_u").name("B_a2_s").take()
                },
            ),
        )
        .await;
    let mut forest = forest;
    let first_conv = forest.first_conv_id();

    // Tracked bvcv non-defaults = {root_user: 2, B_u: 2}; payload =
    // {root_user: 2, B: 1, B_u: 2, B_a2: 1}. Viewed path ends at B_a2_s.
    let result = forest.delete_sibling_set("$B_a2").await;
    assert!(
        result.is_ok(),
        "sibling-set delete of B_a2 should succeed: {}",
        result.error
    );
    let result = result.unwrap();

    // Response bvcv: B_a2's own entry is skipped (the row is gone); B_a1's
    // entry never existed; B_u is repointed to 1 (the default) and DROPPED
    // from the sparse map. Only root_user: 2 remains.
    assert_bvcv(&forest, &result.branch_viewed_child_variant, &[("root_user", 2)]);

    // 8 messages remain (10 - B_a1 - B_a2).
    let tree = forest.trees.get(&first_conv).expect("no tree found");
    assert_eq!(
        tree.message_count(),
        8,
        "both siblings of B_u should be deleted"
    );
    let ctx = forest.branches.get(&first_conv).expect("no branches ctx");
    assert!(
        tree.messages.get(&ctx.require_id("$B_a1")).is_none(),
        "$B_a1 should be gone from the refetched tree"
    );
    assert!(
        tree.messages.get(&ctx.require_id("$B_a2")).is_none(),
        "$B_a2 should be gone from the refetched tree"
    );

    // Reparent math: B_a2_u → (B_u, v1); B_a2_s follows as (B_a2_u, v1).
    tree.assert_parent("$B_a2_u", "$B_u")
        .assert_variant("$B_a2_u", 1)
        .assert_parent("$B_a2_s", "$B_a2_u")
        .assert_variant("$B_a2_s", 1)
        .assert_variant("$B", 2);

    // Raw GET confirms node-by-node, including that B_u has NO bvcv entry.
    let body = get_conversation(&forest).await;
    let messages = body["messages"].as_array().expect("messages array");
    assert_eq!(messages.len(), 8, "8 messages should persist");
    let find = |id: &str| {
        messages
            .iter()
            .find(|m| m["id"] == id)
            .expect("message present in persisted tree")
    };
    assert_eq!(
        find(&ctx.require_id("$B_a2_u"))["parent_message_id"].as_str(),
        Some(ctx.require_id("$B_u").as_str()),
        "B_a2_u should be reattached to B_u"
    );
    assert_eq!(
        find(&ctx.require_id("$B_a2_u"))["variant"].as_i64(),
        Some(1),
        "B_a2_u should have new variant 1"
    );
    assert_eq!(
        find(&ctx.require_id("$B_a2_s"))["parent_message_id"].as_str(),
        Some(ctx.require_id("$B_a2_u").as_str()),
        "B_a2_s should stay a child of B_a2_u"
    );
    assert_eq!(
        find(&ctx.require_id("$B_a2_s"))["variant"].as_i64(),
        Some(1),
        "B_a2_s should keep variant 1"
    );
    let bvcv = &body["branch_viewed_child_variant"];
    assert_eq!(
        bvcv[&ctx.require_id("$root_user")].as_i64(),
        Some(2),
        "persisted root_user bvcv should be 2"
    );
    assert!(
        bvcv.get(&ctx.require_id("$B_u")).is_none(),
        "B_u's bvcv entry should be dropped (repointed to the default 1)"
    );
    assert_eq!(
        bvcv.as_object().expect("bvcv is object").len(),
        1,
        "sparse bvcv should have exactly 1 entry, got {:?}",
        bvcv
    );
}

/// 5. Root target in sibling-set mode (400): a root has no parent, so its
///    "sibling set" degenerates to itself; with children present it is
///    rejected with "cannot delete root message" — identical to single mode.
///    The tree is unchanged.
#[tokio::test]
async fn test_sibling_set_root_target() {
    let forest = grow_base("Sibling Set Root Target").await;
    let mut forest = forest;

    let negative = forest.delete_sibling_set("$root_user").await;
    assert!(
        negative.is_err(),
        "sibling-set delete of the root with children should be rejected"
    );
    let err = negative.unwrap_err();
    assert!(
        err.contains("cannot delete root message"),
        "unexpected rejection message: {}",
        err
    );

    // Tree unchanged: 8 messages.
    let body = get_conversation(&forest).await;
    let messages = body["messages"].as_array().expect("messages array");
    assert_eq!(messages.len(), 8, "tree should be unchanged (8 messages)");
}
