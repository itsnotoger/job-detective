//! `PUT /conversations/:id/view` — durable navigation (plan 0033, Section 3).
//!
//! The view endpoint persists a dense bvcv with **no structural change**: it
//! runs the shared validator's first three checks (unknown keys, missing keys,
//! child-exists — `PathCheck::None`, since a pure navigation has no single
//! target to up-walk) and writes the stored `branch_viewed_child_variant` on
//! the affected parent nodes. Two tests pin its two faces:
//!
//! 1. **A navigated bvcv persists.** Sending `{root_user: 1}` (switch the view
//!    from the v2 branch back to the original assistant) returns 200 with the
//!    map echoed, and the *next* GET reflects it — `selected_path_variants`
//!    ends at `root_assistant (v1)`, not `branch_assistant (v2)`, and the
//!    stored dense bvcv is `{root_user: 1}`. This is the 0031 reload-revert
//!    limitation closed at the API level: the last *viewed* path is durable.
//! 2. **A bad map 400s and writes nothing.** Sending `{root_user: 3}` (a child
//!    variant that does not exist — the children are v1 and v2) returns 400 with
//!    the canonical check-3 string, and the stored dense bvcv is still
//!    `{root_user: 2}` — a rejected navigation changes nothing.
//!
//! Base tree (3 messages), grown per test over the pure public API:
//!
//!   root_user (v1)
//!   "We're planning the team offsite for October — what should it be?"
//!   ├── root_assistant (v1)  [leaf]
//!   └── branch_assistant (v2)  [leaf, branch of root_assistant]
//!
//! Baseline dense bvcv after the branch: `{root_user: 2}` (the branch moved the
//! view to v2). The navigation tests start from that stored state.

use std::collections::HashMap;

use reqwest::{Client, StatusCode};
use serde_json::json;

use crate::testkit::{check_backend, get_backend_url, get_db_pool, post_json, put_json_status};

const ROOT_USER_MSG: &str = "We're planning the team offsite for October — what should it be?";

/// RAII cleanup for the conversation setup creates: deletes it (messages first,
/// then the row) on drop — success or panic. Mirrors `ConvGuard` in
/// `malformed_bvcv.rs`.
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

/// The base tree grown over the pure public API, plus the authoritative dense
/// bvcv baseline read back via GET.
struct BaseTree {
    conv_id: String,
    root_user: String,
    root_assistant: String,
    branch_assistant: String,
    /// The complete valid dense map as stored after setup: { root_user: 2 }.
    baseline: HashMap<String, i64>,
}

/// Build the base tree exactly as a frontend user would — a root chat, then a
/// branch off the root assistant — and read the stored dense bvcv back via
/// GET. The returned [`ConvGuard`] deletes the conversation on drop.
async fn setup(client: &Client, base_url: &str) -> (ConvGuard, BaseTree) {
    // 1. Root chat: creates the conversation + root user (v1) + root assistant
    //    (v1). The public API generates the conversation id.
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

    // 3. GET the conversation: read the stored dense bvcv — the authoritative
    //    baseline the navigation is mutated from.
    let conv = fetch_conversation(client, base_url, &conv_id).await;
    let messages = conv["messages"].as_array().expect("messages array");
    assert_eq!(messages.len(), 3, "base tree must have exactly 3 messages");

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

/// Fetch `GET /conversations/{id}` and parse the body (panics on transport
/// failure — the backend is guaranteed up by `check_backend`).
async fn fetch_conversation(client: &Client, base_url: &str, conv_id: &str) -> serde_json::Value {
    let resp = client
        .get(format!("{base_url}/conversations/{conv_id}"))
        .send()
        .await
        .expect(&format!("GET /conversations/{conv_id} failed (transport error — is the backend running?)"));
    serde_json::from_str(&resp.text().await.expect("failed to read response body"))
        .expect("conversation response body is valid JSON")
}

/// The stored dense bvcv of a conversation (the `branch_viewed_child_variant`
/// object of `GET /conversations/{id}`).
async fn stored_bvcv(client: &Client, base_url: &str, conv_id: &str) -> HashMap<String, i64> {
    serde_json::from_value(fetch_conversation(client, base_url, conv_id).await["branch_viewed_child_variant"].clone())
        .expect("stored dense bvcv deserializes to HashMap<String, i64>")
}

/// The viewed path of a conversation, as `[(id, variant), ...]` in
/// root→leaf order (the `selected_path_variants` array of the GET).
async fn selected_path(
    client: &Client,
    base_url: &str,
    conv_id: &str,
) -> Vec<(String, i64)> {
    let conv = fetch_conversation(client, base_url, conv_id).await;
    conv["selected_path_variants"]
        .as_array()
        .expect("selected_path_variants array")
        .iter()
        .map(|pair| {
            let arr = pair.as_array().expect("selected_path_variants element is a 2-array");
            (
                arr[0].as_str().expect("path element id is a string").to_string(),
                arr[1].as_i64().expect("path element variant is an i64"),
            )
        })
        .collect()
}

/// 1. A navigated bvcv persists. Switching the view from the v2 branch back to
///    the original assistant (`{root_user: 1}`) is accepted, echoed, and —
///    crucially — survives a reload: the next GET's `selected_path_variants`
///    ends at `root_assistant (v1)` and the stored dense bvcv is
///    `{root_user: 1}`. This is the durable-navigation contract (plan 0033 §3).
#[tokio::test]
async fn test_navigated_bvcv_persists() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let (_guard, tree) = setup(&client, &base_url).await;

    // Pre-state: the view is on the v2 branch.
    let pre_path = selected_path(&client, &base_url, &tree.conv_id).await;
    assert_eq!(
        pre_path.last().map(|(id, _)| id.as_str()),
        Some(tree.branch_assistant.as_str()),
        "before the navigation the viewed path must end at branch_assistant"
    );

    // Navigate: switch root_user's viewed child from v2 back to v1 (the
    // original assistant). The payload is the COMPLETE dense map.
    let (status, body) = put_json_status(
        &client,
        &format!("{base_url}/conversations/{}/view", tree.conv_id),
        &json!({
            "branch_viewed_child_variant": { tree.root_user.clone(): 1 },
        }),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::OK,
        "a valid navigated bvcv must persist with 200, got {status}: {body}"
    );
    let resp: serde_json::Value =
        serde_json::from_str(&body).expect("view response body is valid JSON");
    assert_eq!(resp["status"].as_str(), Some("ok"));
    // Dense out: the response echoes the persisted map verbatim.
    let echoed: HashMap<String, i64> = serde_json::from_value(resp["branch_viewed_child_variant"].clone())
        .expect("echoed bvcv deserializes to HashMap<String, i64>");
    let mut expected = HashMap::new();
    expected.insert(tree.root_user.clone(), 1);
    assert_eq!(echoed, expected, "the view endpoint must echo the persisted map");

    // Reload restore: the next GET reflects the navigation — the viewed path
    // ends at root_assistant (v1), and the stored dense bvcv is {root_user: 1}.
    let post_path = selected_path(&client, &base_url, &tree.conv_id).await;
    assert_eq!(
        post_path.last().map(|(id, variant)| (id.as_str(), *variant)),
        Some((tree.root_assistant.as_str(), 1)),
        "after the navigation the viewed path must end at root_assistant (v1)"
    );
    let stored = stored_bvcv(&client, &base_url, &tree.conv_id).await;
    assert_eq!(stored, expected, "the stored dense bvcv must be {{root_user: 1}}");
}

/// 2. A bad map 400s and writes nothing. Pointing `root_user` at variant 3 (a
///    child variant that does not exist — the children are v1 and v2) is
///    rejected with the canonical check-3 string, and the stored dense bvcv is
///    unchanged (`{root_user: 2}`). A rejected navigation changes nothing.
#[tokio::test]
async fn test_bad_map_400s_and_writes_nothing() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let (_guard, tree) = setup(&client, &base_url).await;

    let (status, body) = put_json_status(
        &client,
        &format!("{base_url}/conversations/{}/view", tree.conv_id),
        &json!({
            "branch_viewed_child_variant": { tree.root_user.clone(): 3 },
        }),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a dangling variant must be rejected with 400, got {status}: {body}"
    );
    assert!(
        body.contains(&format!(
            "branch_viewed_child_variant[{}] = 3 but no child with that variant exists in conversation {}",
            tree.root_user, tree.conv_id
        )),
        "expected the canonical check-3 string in the body:\n  body: {body}"
    );

    // The rejection wrote nothing: the stored dense bvcv is still the baseline.
    let stored = stored_bvcv(&client, &base_url, &tree.conv_id).await;
    assert_eq!(stored, tree.baseline, "a rejected navigation must not change the stored bvcv");
}
