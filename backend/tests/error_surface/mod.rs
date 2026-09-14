//! Error surface pins (plan 0029, S1–S3): a missing or cross-referenced id
//! on the edit endpoints must carry the raw detail, never a 500 — the
//! pre-fix behavior was a `fetch_one` RowNotFound mapped to
//! `DatabaseError` → 500, and a cross-conversation branch target silently
//! operated on the other conversation. Under the run_id contract (plan
//! 0050), a missing run head and a cross-conversation run are 404s (the head
//! lookup / conversation guard fire before any bvcv validation); the missing
//! forking point and the missing chat conversation remain 400s.
//!
//! Plain `#[tokio::test]`s against a running backend (mock provider), in the
//! style of the insights module — public API only. Tests that create a
//! conversation clean it up via direct SQL: the public API has no
//! conversation DELETE endpoint, and this is the testkit's own convention
//! (`cleanup_test_conversation`, `Forest::drop`) — message rows go first,
//! the messages→conversations FK makes the order load-bearing.
//!
//! The dense bvcv payloads are the real maps captured from
//! `GET /conversations/{id}` — never guessed.

use reqwest::{Client, StatusCode};
use serde_json::json;

use crate::testkit::{
    check_backend, get_backend_url, get_db_pool, get_json_status, post_json_status,
};

/// A fresh random UUID — a legitimate public-API input naming a row that
/// does not exist.
fn random_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// The `details` field of an error body (`{"error": …, "details": …}`) —
/// the raw message the no-obfuscation policy requires.
fn details(body: &str) -> String {
    let value: serde_json::Value =
        serde_json::from_str(body).expect("error body is valid JSON");
    value["details"]
        .as_str()
        .expect("details field is a string")
        .to_string()
}

/// Root chat (no conversation_id) → 200; returns the
/// (conversation_id, user_message_id, assistant_message_id) triple.
async fn root_chat(client: &Client, base_url: &str) -> (String, String, String) {
    let (status, text) = post_json_status(
        client,
        &format!("{base_url}/"),
        &json!({ "message": "error surface probe", "model_id": "test-model" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "root chat must succeed: {text}");
    let value: serde_json::Value =
        serde_json::from_str(&text).expect("chat response body is valid JSON");
    let field = |name: &str| {
        value[name]
            .as_str()
            .unwrap_or_else(|| panic!("{name} is a string in the chat response: {value}"))
            .to_string()
    };
    (
        field("conversation_id"),
        field("user_message_id"),
        field("assistant_message_id"),
    )
}

/// GET /conversations/{id} → 200; the body carries the dense
/// `branch_viewed_child_variant` map every edit op requires.
async fn conversation_body(client: &Client, base_url: &str, conv_id: &str) -> serde_json::Value {
    let (status, text) =
        get_json_status(client, &format!("{base_url}/conversations/{conv_id}")).await;
    assert_eq!(status, StatusCode::OK, "GET conversation must succeed: {text}");
    serde_json::from_str(&text).expect("conversation body is valid JSON")
}

/// Cleanup: delete a test conversation and its messages. The public API has
/// no conversation DELETE endpoint — direct SQL is the testkit's own
/// convention (`cleanup_test_conversation`, `Forest::drop`).
async fn cleanup_conv(conv_id: &str) {
    let pool = get_db_pool().await;
    sqlx::query!(
        "DELETE FROM conversation_messages WHERE conversation_id = ?",
        conv_id
    )
    .execute(&pool)
    .await
    .expect("cleanup: delete conversation messages");
    sqlx::query!("DELETE FROM conversations WHERE id = ?", conv_id)
        .execute(&pool)
        .await
        .expect("cleanup: delete conversation");
}

/// T3a (S1): fork with a nonexistent forking point → 400 naming it (was
/// 500). The request carries the source conversation's real dense bvcv —
/// the missing-id check fires before the bvcv validation, but the payload
/// must still be a genuine public-API shape.
#[tokio::test]
async fn fork_missing_forking_point_is_400() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (conv_id, _, _) = root_chat(&client, &base_url).await;
    let body = conversation_body(&client, &base_url, &conv_id).await;
    let bvcv = body["branch_viewed_child_variant"].clone();

    let forking_point_id = random_id();
    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/fork"),
        &json!({
            "forking_point_id": forking_point_id,
            "branch_viewed_child_variant": bvcv,
        }),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {text}");
    assert!(
        details(&text)
            .contains(&format!("forking point {forking_point_id} not found")),
        "the 400 must name the missing forking point: {text}"
    );

    cleanup_conv(&conv_id).await;
}

/// T3b (S2): branch with a nonexistent run head → 404 naming the run_id
/// (was 500). Real conversation, real dense bvcv captured from the GET.
#[tokio::test]
async fn branch_missing_target_is_404() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (conv_id, _, _) = root_chat(&client, &base_url).await;
    let body = conversation_body(&client, &base_url, &conv_id).await;
    let bvcv = body["branch_viewed_child_variant"].clone();

    let head_id = random_id();
    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/branch"),
        &json!({
            "run_id": format!("r_{head_id}"),
            "branch_viewed_child_variant": bvcv,
        }),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND, "body: {text}");
    assert!(
        details(&text).contains(&format!(
            "run head not found for run_id r_{head_id} (head id {head_id})"
        )),
        "the 404 must name the missing run head: {text}"
    );

    cleanup_conv(&conv_id).await;
}

/// T3c (S2): branch on a run that belongs to ANOTHER conversation → 404
/// naming both conversations (was: a silent 200 operating on the other
/// conversation). Two real root chats; the target is B's assistant run, the
/// URL is A, the bvcv is A's real dense map.
#[tokio::test]
async fn branch_cross_conversation_is_404() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (conv_a, _, _) = root_chat(&client, &base_url).await;
    let (conv_b, _, assistant_b) = root_chat(&client, &base_url).await;
    let body_a = conversation_body(&client, &base_url, &conv_a).await;
    let bvcv_a = body_a["branch_viewed_child_variant"].clone();

    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_a}/branch"),
        &json!({
            "run_id": format!("r_{assistant_b}"),
            "branch_viewed_child_variant": bvcv_a,
        }),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND, "body: {text}");
    assert!(
        details(&text).contains(&format!(
            "run {assistant_b} (run_id r_{assistant_b}) is in conversation {conv_b}, not conversation {conv_a}"
        )),
        "the 404 must name the run and both conversations: {text}"
    );

    cleanup_conv(&conv_a).await;
    cleanup_conv(&conv_b).await;
}

/// T3d (S3): chat on a nonexistent conversation → 400 naming it (was 500).
/// No conversation is created — the check fires before any write, so there
/// is nothing to clean up.
#[tokio::test]
async fn chat_missing_conversation_is_400() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let conversation_id = random_id();
    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/"),
        &json!({
            "conversation_id": conversation_id,
            "message": "error surface probe",
            "model_id": "test-model",
        }),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {text}");
    assert!(
        details(&text).contains(&format!("conversation not found: {conversation_id}")),
        "the 400 must name the missing conversation: {text}"
    );
}

