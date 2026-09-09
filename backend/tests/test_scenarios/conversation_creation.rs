//! Conversation creation paths (POST /): pin the model_id semantics of the
//! three creation-adjacent request shapes:
//!
//! 1. new conversation + model_id Some → 200; the response echoes the
//!    requested model_id (the conversation is created under it).
//! 2. new conversation + neither field → 400 "model_id is required when
//!    creating a new conversation" — rejected before any row is written.
//! 3. existing conversation + a DIFFERENT model_id → the response carries
//!    the STORED model_id, not the request's — the conversation's stored
//!    model is authoritative.
//!
//! Cleanup: each successful test mints a fresh conversation (server-
//! generated UUID per run); a `ConvGuard` deletes it on drop — success or
//! panic — so no test row is left in the dev DB (messages cascade).

use reqwest::Client;
use serde_json::json;

use crate::testkit::{check_backend, get_backend_url, get_db_pool, post_json, post_json_status};

const ROOT_USER_MSG: &str = "We're planning the team offsite for October — what should it be?";
const FOLLOWUP_MSG: &str = "What if the roadmap owners push back on a retreat?";
const STORED_MODEL: &str = "creation-test-stored-model";
const FOREIGN_MODEL: &str = "creation-test-foreign-model";

/// RAII cleanup for the server-generated conversation a successful test
/// creates: deletes it (messages first, then the row) on drop — success or
/// panic — mirroring `ConvGuard` in `malformed_bvcv.rs`. Only the two
/// successful tests arm one; the rejected test writes nothing.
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

/// 1. New conversation with a model_id: the POST succeeds and the response
///    echoes the requested model_id — the conversation is created under the
///    caller's model, not a default.
#[tokio::test]
async fn test_create_with_model_id_echoes() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let chat: serde_json::Value = post_json(
        &client,
        &base_url,
        &json!({
            "message": ROOT_USER_MSG,
            "model_id": STORED_MODEL,
        }),
    )
    .await;

    let conv_id = chat["conversation_id"].as_str().expect("conversation_id").to_string();
    let _guard = ConvGuard::new(conv_id.clone());
    assert!(!conv_id.is_empty(), "new conversation should carry a generated id");
    assert_eq!(
        chat["model_id"].as_str(),
        Some(STORED_MODEL),
        "test_create_with_model_id_echoes: response model_id should echo the \
         requested model_id (got {:?})",
        chat["model_id"]
    );
}

/// 2. New conversation with NEITHER conversation_id nor model_id: the
///    creation path rejects with the canonical 400 — a conversation cannot
///    be created without knowing which model serves it.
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
        }),
    )
    .await;

    assert_eq!(status.as_u16(), 400, "expected 400, got {status}: {body}");
    assert!(
        body.contains("model_id is required when creating a new conversation"),
        "expected the canonical creation error in the body, got: {body}"
    );
}

/// 3. Follow-up chat on an EXISTING conversation carrying a different
///    model_id: the response model_id is the STORED one — a follow-up
///    request cannot retarget a conversation's model; the stored value is
///    authoritative (and the follow-up stays in the same conversation).
#[tokio::test]
async fn test_existing_conversation_ignores_request_model_id() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // Create the conversation under STORED_MODEL.
    let chat: serde_json::Value = post_json(
        &client,
        &base_url,
        &json!({
            "message": ROOT_USER_MSG,
            "model_id": STORED_MODEL,
        }),
    )
    .await;
    let conv_id = chat["conversation_id"].as_str().expect("conversation_id").to_string();
    let _guard = ConvGuard::new(conv_id.clone());
    let root_user = chat["user_message_id"].as_str().expect("user_message_id").to_string();
    let root_assistant = chat["assistant_message_id"].as_str().expect("assistant_message_id").to_string();

    // Follow-up chat with FOREIGN_MODEL: the dense bvcv payload is the
    // complete post-creation map ({ root_user: 1 }) — the stored map — and
    // the parent is the root assistant (the viewed leaf).
    let root_user_key = root_user.clone(); // json! consumes the key variable
    let followup: serde_json::Value = post_json(
        &client,
        &base_url,
        &json!({
            "conversation_id": conv_id,
            "message": FOLLOWUP_MSG,
            "model_id": FOREIGN_MODEL,
            "parent_id": root_assistant,
            "branch_viewed_child_variant": { root_user_key: 1 },
        }),
    )
    .await;

    assert_eq!(
        followup["model_id"].as_str(),
        Some(STORED_MODEL),
        "test_existing_conversation_ignores_request_model_id: the stored model_id \
         must be authoritative (got {:?}, expected {:?})",
        followup["model_id"], STORED_MODEL
    );
    assert_eq!(
        followup["conversation_id"].as_str(),
        Some(conv_id.as_str()),
        "the follow-up chat stays in the same conversation"
    );
}
