use reqwest::{Client, StatusCode};
use serde_json::json;

use crate::testkit::{asserts, check_backend, get_backend_url, get_db_pool, post_run, put_json_status};

const ROOT_USER_MSG: &str = "We're planning the team offsite for October — what should it be?";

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
    baseline: serde_json::Value,
}

async fn setup(client: &Client, base_url: &str) -> (ConvGuard, BaseTree) {
    let chat: serde_json::Value = post_run(
        client,
        base_url,
        &json!({
            "message": ROOT_USER_MSG,
            "model_id": "mock-chat-v1",
            "generate_reasoning": true,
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
            "generate_reasoning": true,
            "branch_viewed_child_variant": { root_user_key: 1 },
        }),
    )
    .await;
    let branch_assistant = branch["assistant_message_id"].as_str().expect("assistant_message_id").to_string();
    asserts::field(&branch, "/variant", &json!(2));

    let conv = fetch_conversation(client, base_url, &conv_id).await;
    let messages = conv["messages"].as_array().expect("messages array");
    assert_eq!(messages.len(), 3, "base tree must have exactly 3 messages");

    let baseline = conv["branch_viewed_child_variant"].clone();
    asserts::field(&conv, "/branch_viewed_child_variant", &json!({ root_user.clone(): 2 }));

    (guard, BaseTree { conv_id, root_user, root_assistant, branch_assistant, baseline })
}

async fn fetch_conversation(client: &Client, base_url: &str, conv_id: &str) -> serde_json::Value {
    let resp =
        client.get(format!("{base_url}/conversations/{conv_id}")).send().await.unwrap_or_else(|_| {
            panic!("GET /conversations/{conv_id} failed (transport error — is the backend running?)")
        });
    serde_json::from_str(&resp.text().await.expect("failed to read response body"))
        .expect("conversation response body is valid JSON")
}

async fn stored_bvcv(client: &Client, base_url: &str, conv_id: &str) -> serde_json::Value {
    fetch_conversation(client, base_url, conv_id).await["branch_viewed_child_variant"].clone()
}

async fn selected_path(client: &Client, base_url: &str, conv_id: &str) -> Vec<(String, i64)> {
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

#[tokio::test]
async fn test_navigated_bvcv_persists() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let (_guard, tree) = setup(&client, &base_url).await;

    let pre_path = selected_path(&client, &base_url, &tree.conv_id).await;
    assert_eq!(
        pre_path.last().map(|(id, _)| id.as_str()),
        Some(tree.branch_assistant.as_str()),
        "before the navigation the viewed path must end at branch_assistant"
    );

    let (status, body) = put_json_status(
        &client,
        &format!("{base_url}/conversations/{}/view", tree.conv_id),
        &json!({
            "branch_viewed_child_variant": { tree.root_user.clone(): 1 },
        }),
    )
    .await;

    asserts::status(status, StatusCode::OK);
    let resp: serde_json::Value = serde_json::from_str(&body).expect("view response body is valid JSON");
    asserts::field(&resp, "/status", &json!("ok"));
    asserts::field(&resp, "/branch_viewed_child_variant", &json!({ tree.root_user.clone(): 1 }));

    let post_path = selected_path(&client, &base_url, &tree.conv_id).await;
    assert_eq!(
        post_path.last().map(|(id, variant)| (id.as_str(), *variant)),
        Some((tree.root_assistant.as_str(), 1)),
        "after the navigation the viewed path must end at root_assistant (v1)"
    );
    let stored = stored_bvcv(&client, &base_url, &tree.conv_id).await;
    asserts::field(&stored, "", &json!({ tree.root_user.clone(): 1 }));
}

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

    asserts::status(status, StatusCode::BAD_REQUEST);
    assert!(
        body.contains(&format!(
            "branch_viewed_child_variant[{}] = 3 but no child with that variant exists in conversation {}",
            tree.root_user, tree.conv_id
        )),
        "expected the canonical check-3 string in the body:\n  body: {body}"
    );

    let stored = stored_bvcv(&client, &base_url, &tree.conv_id).await;
    asserts::field(&stored, "", &tree.baseline);
}
