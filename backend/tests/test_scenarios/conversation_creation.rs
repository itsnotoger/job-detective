use reqwest::{Client, StatusCode};
use serde_json::json;

use crate::testkit::{asserts, check_backend, get_backend_url, get_db_pool, post_json_status, post_run};

const ROOT_USER_MSG: &str = "We're planning the team offsite for October — what should it be?";
const FOLLOWUP_MSG: &str = "What if the roadmap owners push back on a retreat?";
const STORED_MODEL: &str = "creation-test-stored-model";
const FOREIGN_MODEL: &str = "creation-test-foreign-model";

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

#[tokio::test]
async fn test_create_with_model_id_echoes() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let chat: serde_json::Value = post_run(
        &client,
        &base_url,
        &json!({
            "message": ROOT_USER_MSG,
            "model_id": STORED_MODEL,
            "generate_reasoning": true,
        }),
    )
    .await;

    let conv_id = chat["conversation_id"].as_str().expect("conversation_id").to_string();
    let _guard = ConvGuard::new(conv_id.clone());
    assert!(!conv_id.is_empty(), "new conversation should carry a generated id");
    asserts::field(&chat, "/model_id", &json!(STORED_MODEL));
}

#[tokio::test]
async fn test_create_without_model_id_rejected() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, body) = post_json_status(
        &client,
        &base_url,
        &json!({
            "message": ROOT_USER_MSG,
            "generate_reasoning": true,
        }),
    )
    .await;

    asserts::status(status, StatusCode::BAD_REQUEST);
    assert!(
        body.contains("model_id is required when creating a new conversation"),
        "expected the canonical creation error in the body, got: {body}"
    );
}

#[tokio::test]
async fn test_existing_conversation_ignores_request_model_id() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let chat: serde_json::Value = post_run(
        &client,
        &base_url,
        &json!({
            "message": ROOT_USER_MSG,
            "model_id": STORED_MODEL,
            "generate_reasoning": true,
        }),
    )
    .await;
    let conv_id = chat["conversation_id"].as_str().expect("conversation_id").to_string();
    let _guard = ConvGuard::new(conv_id.clone());
    let root_user = chat["user_message_id"].as_str().expect("user_message_id").to_string();
    let root_assistant = chat["assistant_message_id"].as_str().expect("assistant_message_id").to_string();

    let root_user_key = root_user.clone(); // json! consumes the key variable
    let followup: serde_json::Value = post_run(
        &client,
        &base_url,
        &json!({
            "conversation_id": conv_id,
            "message": FOLLOWUP_MSG,
            "model_id": FOREIGN_MODEL,
            "parent_id": root_assistant,
            "generate_reasoning": true,
            "branch_viewed_child_variant": { root_user_key: 1 },
        }),
    )
    .await;

    asserts::field(&followup, "/model_id", &json!(STORED_MODEL));
    asserts::field(&followup, "/conversation_id", &json!(conv_id));
}
