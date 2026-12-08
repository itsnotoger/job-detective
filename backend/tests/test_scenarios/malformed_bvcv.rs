//! Malformed dense bvcv payloads: pin the canonical 400 strings of the shared
//! validator (`src/handlers/bvcv.rs`) for the unknown-key, missing-key, and
//! dangling-variant checks. Raw HTTP is the faithful surface: the tree DSL
//! wholesale-syncs a dense map from backend responses, so it structurally cannot
//! emit these shapes. Each test builds the 3-node base tree over the public API,
//! reads the stored baseline back via GET, mutates EXACTLY ONE aspect, and asserts
//! the exact canonical string. Targets are chosen so the bvcv payload is the sole
//! defect (edit/fork/chat/branch target the viewed leaf, delete a non-viewed leaf);
//! the validator's checks run in a fixed order (unknown → missing → extra →
//! dangling-variant) and the shared validator runs before the op's own writes, so
//! the pinned check — not a downstream error — is what 400s.

use std::collections::HashMap;

use reqwest::{Client, StatusCode};
use serde_json::json;

use crate::testkit::{
    asserts, check_backend, delete_json_status, get_backend_url, get_db_pool, post_json_status, post_run,
    put_json_status,
};

const ROOT_USER_MSG: &str = "We're planning the team offsite for October — what should it be?";
const EDIT_CONTENT: &str = "Revised: keep the retreat, drop the roadmap work — the distance is the point.";
const CHAT_MESSAGE: &str = "What if the roadmap owners push back on a retreat?";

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
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_time().build() {
                rt.block_on(async {
                    let pool = get_db_pool().await;
                    let _ = sqlx::query!("DELETE FROM conversation_messages WHERE conversation_id = ?", conv_id)
                        .execute(&pool)
                        .await;
                    let _ = sqlx::query!("DELETE FROM conversations WHERE id = ?", conv_id).execute(&pool).await;
                });
            }
            let _ = tx.send(());
        });
        let _ = rx.recv();
    }
}

struct BaseTree {
    conv_id: String,
    root_user: String,
    root_assistant: String,
    branch_assistant: String,
    baseline: HashMap<String, i64>,
}

async fn setup(client: &Client, base_url: &str) -> (ConvGuard, BaseTree) {
    let chat: serde_json::Value = post_run(
        client,
        base_url,
        &json!({
            "message": ROOT_USER_MSG,
            "model_id": "mock-chat-v1",
        }),
    )
    .await;
    let conv_id = chat["conversation_id"].as_str().expect("conversation_id").to_string();
    let root_user = chat["user_message_id"].as_str().expect("user_message_id").to_string();
    let root_assistant = chat["assistant_message_id"].as_str().expect("assistant_message_id").to_string();

    let guard = ConvGuard::new(conv_id.clone());

    let root_user_key = root_user.clone();
    let branch: serde_json::Value = post_run(
        client,
        &format!("{base_url}/conversations/{conv_id}/branch"),
        &json!({
            "run_id": format!("r_{root_assistant}"),
            "branch_viewed_child_variant": { root_user_key: 1 },
        }),
    )
    .await;
    let branch_assistant = branch["assistant_message_id"].as_str().expect("assistant_message_id").to_string();
    asserts::field(&branch, "/variant", &json!(2));

    let resp =
        client.get(format!("{base_url}/conversations/{conv_id}")).send().await.unwrap_or_else(|_| {
            panic!("GET /conversations/{conv_id} failed (transport error — is the backend running?)")
        });
    let conv: serde_json::Value = serde_json::from_str(&resp.text().await.expect("failed to read response body"))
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

    let baseline: HashMap<String, i64> = serde_json::from_value(conv["branch_viewed_child_variant"].clone())
        .expect("stored dense bvcv must deserialize to HashMap<String, i64>");
    asserts::field(&conv, "/branch_viewed_child_variant", &json!({ root_user.clone(): 2 }));

    (guard, BaseTree { conv_id, root_user, root_assistant, branch_assistant, baseline })
}

fn assert_canonical_400(status: StatusCode, body: &str, expected: &str) {
    asserts::status(status, StatusCode::BAD_REQUEST);
    assert!(
        body.contains(expected),
        "expected the canonical bvcv error string in the body:\n  expected: {expected}\n  body:     {body}"
    );
}

async fn message_count(client: &Client, base_url: &str, conv_id: &str) -> usize {
    let resp =
        client.get(format!("{base_url}/conversations/{conv_id}")).send().await.unwrap_or_else(|_| {
            panic!("GET /conversations/{conv_id} failed (transport error — is the backend running?)")
        });
    let conv: serde_json::Value = serde_json::from_str(&resp.text().await.expect("failed to read response body"))
        .expect("conversation response body is valid JSON");
    conv["messages"].as_array().expect("messages array").len()
}

async fn conversation_count(client: &Client, base_url: &str) -> usize {
    let resp = client
        .get(format!("{base_url}/conversations"))
        .send()
        .await
        .expect("GET /conversations failed (transport error — is the backend running?)");
    let list: serde_json::Value = serde_json::from_str(&resp.text().await.expect("failed to read response body"))
        .expect("conversation list response body is valid JSON");
    list.as_array().expect("conversation list response is a JSON array").len()
}

fn missing_key_payload(baseline: &HashMap<String, i64>, required_key: &str) -> serde_json::Value {
    let mut map = baseline.clone();
    map.remove(required_key);
    serde_json::to_value(&map).expect("dense bvcv map serializes to JSON")
}

fn unknown_key_payload(baseline: &HashMap<String, i64>) -> (serde_json::Value, String) {
    let unknown = uuid::Uuid::new_v4().to_string();
    let mut map = baseline.clone();
    map.insert(unknown.clone(), 1);
    (serde_json::to_value(&map).expect("dense bvcv map serializes to JSON"), unknown)
}

fn dangling_variant_payload(baseline: &HashMap<String, i64>, key: &str, variant: i64) -> serde_json::Value {
    let mut map = baseline.clone();
    map.insert(key.to_string(), variant);
    serde_json::to_value(&map).expect("dense bvcv map serializes to JSON")
}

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
            "branch_viewed_child_variant is missing entries for branching-point node(s) in conversation {}: {}",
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
            "branch_viewed_child_variant is missing entries for branching-point node(s) in conversation {}: {}",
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
            "branch_viewed_child_variant is missing entries for branching-point node(s) in conversation {}: {}",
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
            "model_id": "mock-chat-v1",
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
            "model_id": "mock-chat-v1",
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
