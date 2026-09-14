//! Malformed dense bvcv payloads: pin the canonical 400 strings of the
//! shared validator's first three checks (`src/handlers/bvcv.rs`):
//!
//! 1. unknown keys   → `branch_viewed_child_variant references unknown node(s) in conversation {id}: {keys}`
//! 2. missing keys   → `branch_viewed_child_variant is missing entries for U node(s) in conversation {id}: {ids}`
//! 3. child exists   → `branch_viewed_child_variant[{k}] = {v} but no child with that variant exists in conversation {id}`
//!
//! 13 tests: all 3 mutation classes × {edit, delete, fork} (9), plus the
//! unknown_key and dangling_variant classes × {chat, branch} (4). Each
//! test builds the base tree over the pure public API (chat → branch),
//! reads the authoritative dense bvcv back via GET, mutates EXACTLY ONE
//! aspect of it, and sends the malformed payload raw over HTTP:
//!
//! - missing_key      — drop the only required key (root_user, 2 children)
//! - unknown_key      — add a key that is not a node (random UUID)
//! - dangling_variant — point root_user at a child variant that does not
//!                       exist (3; its children are v1 and v2)
//!
//! Raw HTTP is the faithful surface here: the tree DSL structurally cannot
//! emit these payloads — it always wholesale-syncs a dense map from the
//! backend responses, so every malformed shape below is one the DSL would
//! never send. The baseline is complete and valid apart from the one
//! mutation, so the pinned check fires for the RIGHT reason (the checks run
//! in order 1→4, and each test's mutation is the only defect).
//!
//! Base tree (3 messages), grown per test (parallel-test isolation):
//!
//!   root_user (v0 — U node, 0-sentinel)
//!   "We're planning the team offsite for October — what should it be?"
//!   ├── root_assistant (v1)  [leaf]
//!   │   (mock reply)
//!   └── branch_assistant (v2)  [leaf, branch of root_assistant]
//!       (mock reply)
//!
//! Baseline dense bvcv after the branch: { root_user: 2 } (the only node
//! with ≥1 child; the branch moved the view to v2). Targets are chosen so
//! the bvcv payload is the only thing wrong — each is a target a frontend
//! user could legitimately address against a VALID baseline: edit, fork,
//! chat, and branch target branch_assistant (the viewed leaf, on the path
//! — for chat it is a leaf, so the leaf check passes and the bvcv payload
//! is the sole defect), delete targets root_assistant (a non-viewed leaf —
//! deleting the viewed leaf would hit delete's own edge rejection instead
//! of the bvcv check).

use std::collections::HashMap;

use reqwest::{Client, StatusCode};
use serde_json::json;

use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_db_pool, post_json,
    post_json_status, put_json_status,
};

const ROOT_USER_MSG: &str = "We're planning the team offsite for October — what should it be?";
const EDIT_CONTENT: &str = "Revised: keep the retreat, drop the roadmap work — the distance is the point.";
const CHAT_MESSAGE: &str = "What if the roadmap owners push back on a retreat?";

/// RAII cleanup for the conversation setup creates: deletes it (messages
/// first, then the row) on drop — success or panic — mirroring
/// `Forest::Drop`. The rejected ops write nothing, so the base conversation
/// is the only artifact a test leaves behind.
struct ConvGuard {
    conv_id: Option<String>,
}

impl ConvGuard {
    fn new(conv_id: String) -> Self {
        Self { conv_id: Some(conv_id) }
    }
}

impl Drop for ConvGuard {
    fn drop(&mut self) {
        let Some(conv_id) = self.conv_id.take() else { return };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
            {
                rt.block_on(async {
                    let pool = get_db_pool().await;
                    let _ = sqlx::query!(
                        "DELETE FROM conversation_messages WHERE conversation_id = ?",
                        conv_id
                    )
                    .execute(&pool)
                    .await;
                    let _ = sqlx::query!(
                        "DELETE FROM conversations WHERE id = ?",
                        conv_id
                    )
                    .execute(&pool)
                    .await;
                });
            }
            let _ = tx.send(());
        });
        // Block until the cleanup thread finishes.
        let _ = rx.recv();
    }
}

/// The base tree grown over the pure public API, plus the authoritative
/// dense bvcv baseline read back via GET.
struct BaseTree {
    conv_id: String,
    root_user: String,
    root_assistant: String,
    branch_assistant: String,
    /// The complete valid dense map as stored after setup: { root_user: 2 }.
    baseline: HashMap<String, i64>,
}

/// Build the base tree exactly as a frontend user would — a root chat, then
/// a branch off the root assistant — and read the stored dense bvcv back via
/// GET. The returned [`ConvGuard`] deletes the conversation on drop.
async fn setup(client: &Client, base_url: &str) -> (ConvGuard, BaseTree) {
    // 1. Root chat: creates the conversation + root user (a U node —
    //    variant 0, the 0-sentinel, since it has ≥1 child) + root assistant
    //    (v1) — the public API generates the conversation id.
    let chat: serde_json::Value = post_json(
        client,
        base_url,
        &json!({
            "message": ROOT_USER_MSG,
            "model_id": "test-model",
        }),
    )
    .await;
    let conv_id = chat["conversation_id"].as_str().expect("conversation_id").to_string();
    let root_user = chat["user_message_id"].as_str().expect("user_message_id").to_string();
    let root_assistant = chat["assistant_message_id"].as_str().expect("assistant_message_id").to_string();

    // The guard is armed as soon as the conversation id is known, so a later
    // setup failure still cleans up on unwind.
    let guard = ConvGuard::new(conv_id.clone());

    // 2. Branch off the root assistant (the viewed leaf): creates
    //    branch_assistant (v2) and moves the view to it (bvcv[root_user] = 2).
    let root_user_key = root_user.clone(); // json! consumes the key variable
    let branch: serde_json::Value = post_json(
        client,
        &format!("{base_url}/conversations/{conv_id}/branch"),
        &json!({
            "run_id": format!("r_{root_assistant}"),
            "branch_viewed_child_variant": { root_user_key: 1 },
        }),
    )
    .await;
    let branch_assistant = branch["assistant_message_id"].as_str().expect("assistant_message_id").to_string();
    assert_eq!(branch["variant"].as_i64(), Some(2), "branch must be the v2 sibling");

    // 3. GET the conversation: learn the node UUIDs and the stored dense bvcv
    //    — the authoritative baseline the malformed payloads are mutated from.
    let resp = client
        .get(format!("{base_url}/conversations/{conv_id}"))
        .send()
        .await
        .expect(&format!("GET /conversations/{conv_id} failed (transport error — is the backend running?)"));
    let conv: serde_json::Value = serde_json::from_str(
        &resp.text().await.expect("failed to read response body"),
    )
    .expect("conversation response body is valid JSON");

    let messages = conv["messages"].as_array().expect("messages array");
    assert_eq!(messages.len(), 3, "base tree must have exactly 3 messages");
    for m in messages {
        match m["id"].as_str() {
            Some(id) if id == root_user => {
                assert!(m["parent_message_id"].is_null(), "root_user must be the root");
                assert_eq!(m["variant"].as_i64(), Some(0));
            }
            Some(id) if id == root_assistant => {
                assert_eq!(m["parent_message_id"].as_str(), Some(root_user.as_str()));
                assert_eq!(m["variant"].as_i64(), Some(1));
            }
            Some(id) if id == branch_assistant => {
                assert_eq!(m["parent_message_id"].as_str(), Some(root_user.as_str()));
                assert_eq!(m["variant"].as_i64(), Some(2));
            }
            Some(other) => panic!("unexpected node in base tree: {other}"),
            None => panic!("message without id in GET response"),
        }
    }

    let baseline: HashMap<String, i64> = serde_json::from_value(
        conv["branch_viewed_child_variant"].clone(),
    )
    .expect("stored dense bvcv must deserialize to HashMap<String, i64>");
    let mut expected = HashMap::new();
    expected.insert(root_user.clone(), 2);
    assert_eq!(baseline, expected, "baseline dense bvcv must be {{root_user: 2}}");

    (
        guard,
        BaseTree {
            conv_id,
            root_user,
            root_assistant,
            branch_assistant,
            baseline,
        },
    )
}

/// Assert the op was rejected with 400 and the body carries the EXACT
/// canonical error string — the full string `bvcv.rs` formats, with the real
/// conversation/node ids filled in (never a weakened fragment).
fn assert_canonical_400(status: StatusCode, body: &str, expected: &str) {
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "expected 400, got {status}: {body}"
    );
    assert!(
        body.contains(expected),
        "expected the canonical bvcv error string in the body:\n  expected: {expected}\n  body:     {body}"
    );
}

/// The message count of a conversation via the public API
/// (`GET /conversations/{id}` — count the `messages` array). A rejected op
/// must change nothing, so the absolute 3 is safe: `setup()` creates the
/// conversation and asserts exactly 3 messages.
async fn message_count(client: &Client, base_url: &str, conv_id: &str) -> usize {
    let resp = client
        .get(format!("{base_url}/conversations/{conv_id}"))
        .send()
        .await
        .expect(&format!("GET /conversations/{conv_id} failed (transport error — is the backend running?)"));
    let conv: serde_json::Value = serde_json::from_str(
        &resp.text().await.expect("failed to read response body"),
    )
    .expect("conversation response body is valid JSON");
    conv["messages"]
        .as_array()
        .expect("messages array")
        .len()
}

/// The total conversation count via the public API (`GET /conversations` — a
/// bare JSON array). Used RELATIVELY (before/after the rejected fork): the
/// production DB may hold non-test conversations, so no absolute is ever
/// asserted.
async fn conversation_count(client: &Client, base_url: &str) -> usize {
    let resp = client
        .get(format!("{base_url}/conversations"))
        .send()
        .await
        .expect("GET /conversations failed (transport error — is the backend running?)");
    let list: serde_json::Value = serde_json::from_str(
        &resp.text().await.expect("failed to read response body"),
    )
    .expect("conversation list response body is valid JSON");
    list.as_array()
        .expect("conversation list response is a JSON array")
        .len()
}

/// missing_key: drop the only required key (root_user, the only node with
/// ≥1 child) — check 2 fires.
fn missing_key_payload(baseline: &HashMap<String, i64>, required_key: &str) -> serde_json::Value {
    let mut map = baseline.clone();
    map.remove(required_key);
    serde_json::to_value(&map).expect("dense bvcv map serializes to JSON")
}

/// unknown_key: add a key that is not a node of the conversation (a random
/// UUID, value 1 — check 1 fires before the value is ever inspected) —
/// check 1 fires. Returns the payload and the unknown key (for the expected
/// string).
fn unknown_key_payload(baseline: &HashMap<String, i64>) -> (serde_json::Value, String) {
    let unknown = uuid::Uuid::new_v4().to_string();
    let mut map = baseline.clone();
    map.insert(unknown.clone(), 1);
    (
        serde_json::to_value(&map).expect("dense bvcv map serializes to JSON"),
        unknown,
    )
}

/// dangling_variant: point `key` at a child variant that does not exist (3 —
/// root_user's children are v1 and v2) — check 3 fires.
fn dangling_variant_payload(
    baseline: &HashMap<String, i64>,
    key: &str,
    variant: i64,
) -> serde_json::Value {
    let mut map = baseline.clone();
    map.insert(key.to_string(), variant);
    serde_json::to_value(&map).expect("dense bvcv map serializes to JSON")
}

/// 1. missing_key × edit: PUT carries a payload missing the only required
///    key (root_user) → check 2 rejects with the canonical missing-entries
///    string before the content write. The rejection writes nothing: the
///    conversation's message count is still exactly 3.
#[tokio::test]
async fn test_missing_key_edit() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let (_guard, tree) = setup(&client, &base_url).await;

    let (status, body) = put_json_status(
        &client,
        &format!("{}/conversations/{}/messages/{}", base_url, tree.conv_id, tree.branch_assistant),
        &json!({
            "content": EDIT_CONTENT,
            "branch_viewed_child_variant": missing_key_payload(&tree.baseline, &tree.root_user),
        }),
    )
    .await;

    assert_canonical_400(
        status,
        &body,
        &format!(
            "branch_viewed_child_variant is missing entries for U node(s) in conversation {}: {}",
            tree.conv_id, tree.root_user
        ),
    );

    let count = message_count(&client, &base_url, &tree.conv_id).await;
    assert_eq!(
        count, 3,
        "test_missing_key_edit: message count of conversation {} changed after the \
         rejected edit (expected 3, got {count}) — a rejected op must write nothing",
        tree.conv_id
    );
}

/// 2. missing_key × delete: DELETE carries a payload missing the only
///    required key → check 2 rejects before the edge rejections and any
///    transaction. The target (root_assistant, a non-viewed leaf) is a
///    legitimate delete target — the payload is the only defect. The
///    rejection writes nothing: the message count is still exactly 3.
#[tokio::test]
async fn test_missing_key_delete() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let (_guard, tree) = setup(&client, &base_url).await;

    let (status, body) = delete_json_status(
        &client,
        &format!("{}/conversations/{}/messages/{}", base_url, tree.conv_id, tree.root_assistant),
        &json!({
            "delete_sibling_set": false,
            "branch_viewed_child_variant": missing_key_payload(&tree.baseline, &tree.root_user),
        }),
    )
    .await;

    assert_canonical_400(
        status,
        &body,
        &format!(
            "branch_viewed_child_variant is missing entries for U node(s) in conversation {}: {}",
            tree.conv_id, tree.root_user
        ),
    );

    let count = message_count(&client, &base_url, &tree.conv_id).await;
    assert_eq!(
        count, 3,
        "test_missing_key_delete: message count of conversation {} changed after the \
         rejected delete (expected 3, got {count}) — a rejected op must write nothing",
        tree.conv_id
    );
}

/// 3. missing_key × fork: POST /fork carries a payload missing the only
///    required key → check 2 rejects before the root→down selected-path
///    walk and any clone. The forking point (branch_assistant, the viewed
///    leaf) is on the selected path — the payload is the only defect. The
///    rejection creates no conversation: the conversation count is
///    unchanged (relative before/after).
#[tokio::test]
async fn test_missing_key_fork() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let (_guard, tree) = setup(&client, &base_url).await;
    let convs_before = conversation_count(&client, &base_url).await;

    let (status, body) = post_json_status(
        &client,
        &format!("{}/conversations/{}/fork", base_url, tree.conv_id),
        &json!({
            "forking_point_id": tree.branch_assistant,
            "branch_viewed_child_variant": missing_key_payload(&tree.baseline, &tree.root_user),
        }),
    )
    .await;

    assert_canonical_400(
        status,
        &body,
        &format!(
            "branch_viewed_child_variant is missing entries for U node(s) in conversation {}: {}",
            tree.conv_id, tree.root_user
        ),
    );

    let convs_after = conversation_count(&client, &base_url).await;
    assert_eq!(
        convs_after, convs_before,
        "test_missing_key_fork: conversation count changed after the rejected fork \
         (before {convs_before}, after {convs_after}) — a rejected fork must create \
         no conversation"
    );
}

/// 4. unknown_key × edit: PUT carries a payload with one key that is not a
///    node of the conversation (random UUID) → check 1 rejects with the
///    canonical unknown-node(s) string (before the missing-keys check). The
///    rejection writes nothing: the message count is still exactly 3.
#[tokio::test]
async fn test_unknown_key_edit() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let (_guard, tree) = setup(&client, &base_url).await;

    let (payload, unknown) = unknown_key_payload(&tree.baseline);
    let (status, body) = put_json_status(
        &client,
        &format!("{}/conversations/{}/messages/{}", base_url, tree.conv_id, tree.branch_assistant),
        &json!({
            "content": EDIT_CONTENT,
            "branch_viewed_child_variant": payload,
        }),
    )
    .await;

    assert_canonical_400(
        status,
        &body,
        &format!(
            "branch_viewed_child_variant references unknown node(s) in conversation {}: {}",
            tree.conv_id, unknown
        ),
    );

    let count = message_count(&client, &base_url, &tree.conv_id).await;
    assert_eq!(
        count, 3,
        "test_unknown_key_edit: message count of conversation {} changed after the \
         rejected edit (expected 3, got {count}) — a rejected op must write nothing",
        tree.conv_id
    );
}

/// 5. unknown_key × delete: DELETE carries a payload with one unknown key
///    → check 1 rejects with the canonical unknown-node(s) string. The
///    rejection writes nothing: the message count is still exactly 3.
#[tokio::test]
async fn test_unknown_key_delete() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let (_guard, tree) = setup(&client, &base_url).await;

    let (payload, unknown) = unknown_key_payload(&tree.baseline);
    let (status, body) = delete_json_status(
        &client,
        &format!("{}/conversations/{}/messages/{}", base_url, tree.conv_id, tree.root_assistant),
        &json!({
            "delete_sibling_set": false,
            "branch_viewed_child_variant": payload,
        }),
    )
    .await;

    assert_canonical_400(
        status,
        &body,
        &format!(
            "branch_viewed_child_variant references unknown node(s) in conversation {}: {}",
            tree.conv_id, unknown
        ),
    );

    let count = message_count(&client, &base_url, &tree.conv_id).await;
    assert_eq!(
        count, 3,
        "test_unknown_key_delete: message count of conversation {} changed after the \
         rejected delete (expected 3, got {count}) — a rejected op must write nothing",
        tree.conv_id
    );
}

/// 6. unknown_key × fork: POST /fork carries a payload with one unknown key
///    → check 1 rejects with the canonical unknown-node(s) string. The
///    rejection creates no conversation: the conversation count is
///    unchanged (relative before/after).
#[tokio::test]
async fn test_unknown_key_fork() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let (_guard, tree) = setup(&client, &base_url).await;
    let convs_before = conversation_count(&client, &base_url).await;

    let (payload, unknown) = unknown_key_payload(&tree.baseline);
    let (status, body) = post_json_status(
        &client,
        &format!("{}/conversations/{}/fork", base_url, tree.conv_id),
        &json!({
            "forking_point_id": tree.branch_assistant,
            "branch_viewed_child_variant": payload,
        }),
    )
    .await;

    assert_canonical_400(
        status,
        &body,
        &format!(
            "branch_viewed_child_variant references unknown node(s) in conversation {}: {}",
            tree.conv_id, unknown
        ),
    );

    let convs_after = conversation_count(&client, &base_url).await;
    assert_eq!(
        convs_after, convs_before,
        "test_unknown_key_fork: conversation count changed after the rejected fork \
         (before {convs_before}, after {convs_after}) — a rejected fork must create \
         no conversation"
    );
}

/// 7. dangling_variant × edit: PUT carries a payload pointing root_user at
///    variant 3 (no such child exists — children are v1 and v2) → check 3
///    rejects with the canonical no-child-with-that-variant string. The
///    rejection writes nothing: the message count is still exactly 3.
#[tokio::test]
async fn test_dangling_variant_edit() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let (_guard, tree) = setup(&client, &base_url).await;

    let (status, body) = put_json_status(
        &client,
        &format!("{}/conversations/{}/messages/{}", base_url, tree.conv_id, tree.branch_assistant),
        &json!({
            "content": EDIT_CONTENT,
            "branch_viewed_child_variant": dangling_variant_payload(&tree.baseline, &tree.root_user, 3),
        }),
    )
    .await;

    assert_canonical_400(
        status,
        &body,
        &format!(
            "branch_viewed_child_variant[{}] = 3 but no child with that variant exists in conversation {}",
            tree.root_user, tree.conv_id
        ),
    );

    let count = message_count(&client, &base_url, &tree.conv_id).await;
    assert_eq!(
        count, 3,
        "test_dangling_variant_edit: message count of conversation {} changed after the \
         rejected edit (expected 3, got {count}) — a rejected op must write nothing",
        tree.conv_id
    );
}

/// 8. dangling_variant × delete: DELETE carries a payload pointing root_user
///    at variant 3 → check 3 rejects with the canonical no-child-with-that-
///    variant string (before the edge rejections, which would otherwise need
///    a valid viewed sibling). The rejection writes nothing: the message
///    count is still exactly 3.
#[tokio::test]
async fn test_dangling_variant_delete() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let (_guard, tree) = setup(&client, &base_url).await;

    let (status, body) = delete_json_status(
        &client,
        &format!("{}/conversations/{}/messages/{}", base_url, tree.conv_id, tree.root_assistant),
        &json!({
            "delete_sibling_set": false,
            "branch_viewed_child_variant": dangling_variant_payload(&tree.baseline, &tree.root_user, 3),
        }),
    )
    .await;

    assert_canonical_400(
        status,
        &body,
        &format!(
            "branch_viewed_child_variant[{}] = 3 but no child with that variant exists in conversation {}",
            tree.root_user, tree.conv_id
        ),
    );

    let count = message_count(&client, &base_url, &tree.conv_id).await;
    assert_eq!(
        count, 3,
        "test_dangling_variant_delete: message count of conversation {} changed after the \
         rejected delete (expected 3, got {count}) — a rejected op must write nothing",
        tree.conv_id
    );
}

/// 9. dangling_variant × fork: POST /fork carries a payload pointing
///    root_user at variant 3 → check 3 rejects with the canonical
///    no-child-with-that-variant string (before the root→down walk, which
///    would otherwise dangle). The rejection creates no conversation: the
///    conversation count is unchanged (relative before/after).
#[tokio::test]
async fn test_dangling_variant_fork() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let (_guard, tree) = setup(&client, &base_url).await;
    let convs_before = conversation_count(&client, &base_url).await;

    let (status, body) = post_json_status(
        &client,
        &format!("{}/conversations/{}/fork", base_url, tree.conv_id),
        &json!({
            "forking_point_id": tree.branch_assistant,
            "branch_viewed_child_variant": dangling_variant_payload(&tree.baseline, &tree.root_user, 3),
        }),
    )
    .await;

    assert_canonical_400(
        status,
        &body,
        &format!(
            "branch_viewed_child_variant[{}] = 3 but no child with that variant exists in conversation {}",
            tree.root_user, tree.conv_id
        ),
    );

    let convs_after = conversation_count(&client, &base_url).await;
    assert_eq!(
        convs_after, convs_before,
        "test_dangling_variant_fork: conversation count changed after the rejected fork \
         (before {convs_before}, after {convs_after}) — a rejected fork must create \
         no conversation"
    );
}

/// 10. unknown_key × chat (C4): POST / carries a payload with one key that
///     is not a node of the conversation (random UUID) → check 1 rejects
///     with the canonical unknown-node(s) string. The parent (branch_
///     assistant, the viewed leaf) is a legitimate chat parent — the
///     payload is the only defect. The rejection writes nothing: the
///     message count is still exactly 3.
#[tokio::test]
async fn test_unknown_key_chat() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let (_guard, tree) = setup(&client, &base_url).await;

    let (payload, unknown) = unknown_key_payload(&tree.baseline);
    let (status, body) = post_json_status(
        &client,
        &base_url,
        &json!({
            "conversation_id": tree.conv_id,
            "message": CHAT_MESSAGE,
            "model_id": "test-model",
            "parent_id": tree.branch_assistant,
            "branch_viewed_child_variant": payload,
        }),
    )
    .await;

    assert_canonical_400(
        status,
        &body,
        &format!(
            "branch_viewed_child_variant references unknown node(s) in conversation {}: {}",
            tree.conv_id, unknown
        ),
    );

    let count = message_count(&client, &base_url, &tree.conv_id).await;
    assert_eq!(
        count, 3,
        "test_unknown_key_chat: message count of conversation {} changed after the \
         rejected chat (expected 3, got {count}) — a rejected op must write nothing",
        tree.conv_id
    );
}

/// 11. dangling_variant × chat (C5): POST / carries a payload pointing
///     root_user at variant 3 (no such child exists — children are v1 and
///     v2) → check 3 rejects with the canonical no-child-with-that-variant
///     string. The parent (branch_assistant, the viewed leaf) is a
///     legitimate chat parent — the payload is the only defect. The
///     rejection writes nothing: the message count is still exactly 3.
#[tokio::test]
async fn test_dangling_variant_chat() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let (_guard, tree) = setup(&client, &base_url).await;

    let (status, body) = post_json_status(
        &client,
        &base_url,
        &json!({
            "conversation_id": tree.conv_id,
            "message": CHAT_MESSAGE,
            "model_id": "test-model",
            "parent_id": tree.branch_assistant,
            "branch_viewed_child_variant": dangling_variant_payload(&tree.baseline, &tree.root_user, 3),
        }),
    )
    .await;

    assert_canonical_400(
        status,
        &body,
        &format!(
            "branch_viewed_child_variant[{}] = 3 but no child with that variant exists in conversation {}",
            tree.root_user, tree.conv_id
        ),
    );

    let count = message_count(&client, &base_url, &tree.conv_id).await;
    assert_eq!(
        count, 3,
        "test_dangling_variant_chat: message count of conversation {} changed after the \
         rejected chat (expected 3, got {count}) — a rejected op must write nothing",
        tree.conv_id
    );
}

/// 12. unknown_key × branch (B2): POST /conversations/{id}/branch carries a
///     payload with one key that is not a node of the conversation (random
///     UUID) → check 1 rejects with the canonical unknown-node(s) string.
///     The target (branch_assistant, the viewed leaf) is a legitimate
///     branch target — the payload is the only defect. The rejection writes
///     nothing: the message count is still exactly 3.
#[tokio::test]
async fn test_unknown_key_branch() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let (_guard, tree) = setup(&client, &base_url).await;

    let (payload, unknown) = unknown_key_payload(&tree.baseline);
    let (status, body) = post_json_status(
        &client,
        &format!("{}/conversations/{}/branch", base_url, tree.conv_id),
        &json!({
            "run_id": format!("r_{}", tree.branch_assistant),
            "branch_viewed_child_variant": payload,
        }),
    )
    .await;

    assert_canonical_400(
        status,
        &body,
        &format!(
            "branch_viewed_child_variant references unknown node(s) in conversation {}: {}",
            tree.conv_id, unknown
        ),
    );

    let count = message_count(&client, &base_url, &tree.conv_id).await;
    assert_eq!(
        count, 3,
        "test_unknown_key_branch: message count of conversation {} changed after the \
         rejected branch (expected 3, got {count}) — a rejected op must write nothing",
        tree.conv_id
    );
}

/// 13. dangling_variant × branch (B3): POST /conversations/{id}/branch
///     carries a payload pointing root_user at variant 3 (no such child
///     exists) → check 3 rejects with the canonical no-child-with-that-
///     variant string. The target (branch_assistant, the viewed leaf) is a
///     legitimate branch target — the payload is the only defect. The
///     rejection writes nothing: the message count is still exactly 3.
#[tokio::test]
async fn test_dangling_variant_branch() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let (_guard, tree) = setup(&client, &base_url).await;

    let (status, body) = post_json_status(
        &client,
        &format!("{}/conversations/{}/branch", base_url, tree.conv_id),
        &json!({
            "run_id": format!("r_{}", tree.branch_assistant),
            "branch_viewed_child_variant": dangling_variant_payload(&tree.baseline, &tree.root_user, 3),
        }),
    )
    .await;

    assert_canonical_400(
        status,
        &body,
        &format!(
            "branch_viewed_child_variant[{}] = 3 but no child with that variant exists in conversation {}",
            tree.root_user, tree.conv_id
        ),
    );

    let count = message_count(&client, &base_url, &tree.conv_id).await;
    assert_eq!(
        count, 3,
        "test_dangling_variant_branch: message count of conversation {} changed after the \
         rejected branch (expected 3, got {count}) — a rejected op must write nothing",
        tree.conv_id
    );
}
