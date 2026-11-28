//! `DELETE /conversations/:id` — deleting conversations (plan 0054, Inc 2
//! backend).
//!
//! - idle delete: the conversation is gone from `GET /conversations` and the
//!   load endpoint can no longer resolve it (its pre-existing load contract:
//!   400 naming the conversation — the DELETE endpoint itself is the one that
//!   carries the 404 for an unknown id);
//! - D5: delete while a generation is active → 409 with the raw details (no
//!   auto-stop); after stopping through the public `POST /conversations/:id/
//!   stop` API, the delete succeeds;
//! - linked applications are UNTOUCHED: the cascade removes the link rows and
//!   the messages, never the `applications` rows;
//! - unknown conversation id → 404 with the id in the details.
//!
//! Cleanup: `ConvGuard` (RAII) tracks every conversation a test creates. Its
//! drop-time delete is idempotent for a row the test already deleted (a
//! no-op, no error — deleting an absent row affects 0 rows), so a delete test
//! needs no un-tracking. Applications created through the public API are
//! deleted by the tests themselves: the guard only deletes apps still linked
//! to a tracked conversation, and by drop time the link rows have cascaded.

use reqwest::{Client, StatusCode};
use serde_json::json;

use crate::testkit::mock;
use crate::testkit::{
    asserts, check_backend, delete_app, delete_status, get_backend_url, get_db_pool, get_json_status, get_parsed,
    linked_app_ids, next_line, post_json_status, post_run, post_run_stream, seed_app, seed_conversation, AppSeed,
    ConvGuard,
};

/// Whether `GET /conversations` still lists the conversation.
async fn list_contains(client: &Client, base_url: &str, conv_id: &str) -> bool {
    let (status, list) = get_parsed(client, &format!("{base_url}/conversations")).await;
    asserts::status(status, StatusCode::OK);
    list.as_array().expect("conversations is an array").iter().any(|e| e["id"] == conv_id)
}

/// The U node id from a chat's relayed lines: the first `message` line is the
/// U (unit 0 — committed + relayed before the LLM call).
fn u_id_from_lines(lines: &[serde_json::Value]) -> String {
    lines
        .iter()
        .find(|line| line.get("type").is_some_and(|t| t == "message"))
        .and_then(|line| line["message"]["id"].as_str())
        .expect("the chat stream relays the U node (unit 0)")
        .to_string()
}

/// The authoritative post-chat dense bvcv from a chat's final (type-less)
/// line.
fn head_bvcv(lines: &[serde_json::Value]) -> serde_json::Value {
    lines.iter().find(|line| line.get("type").is_none()).expect("the chat completes with a final line")
        ["branch_viewed_child_variant"]
        .clone()
}

/// Happy path: a real conversation (mock provider) is deleted; it is gone
/// from the conversation list, and the load endpoint can no longer resolve
/// it (its pre-existing load contract: 400 naming the conversation).
#[tokio::test]
async fn delete_idle_conversation_removes_it_entirely() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // A real conversation through the public API (the mock provider answers
    // deterministically).
    let value: serde_json::Value =
        post_run(&client, &format!("{base_url}/"), &json!({ "message": "delete seed", "model_id": "mock-chat-v1" }))
            .await;
    let conv_id = value["conversation_id"].as_str().expect("response carries conversation_id").to_string();
    let mut guard = ConvGuard::new();
    guard.track(&conv_id);

    // Delete.
    let (status, body) = delete_status(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    asserts::status(status, StatusCode::OK);
    let ok: serde_json::Value =
        serde_json::from_str(&body).unwrap_or_else(|_| panic!("DELETE body is valid JSON: {body}"));
    asserts::field(&ok, "/status", &json!("ok"));
    asserts::field(&ok, "/id", &json!(conv_id));

    // Gone from the list — and the load endpoint can no longer resolve it.
    assert!(
        !list_contains(&client, &base_url, &conv_id).await,
        "the deleted conversation must be gone from GET /conversations"
    );
    let (status, text) = get_json_status(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    asserts::status(status, StatusCode::BAD_REQUEST);
    assert!(text.contains("Conversation not found"), "the load endpoint names the missing conversation: {text}");
}

/// D5: while a generation is active, the delete is REJECTED with a 409
/// (raw details; no auto-stop — the conversation survives); after stopping
/// through the public Stop API, the delete succeeds.
#[tokio::test]
async fn delete_while_generation_active_is_409_then_succeeds_after_stop() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "delete-active-gen").await;

    // ── Setup: a completed chat — the tree is U1 → A1. The first user
    // message carries the `[MOCK_HANG]` seam: the mock scans it in the
    // conversation's FIRST user message, so every later chat in this
    // conversation hangs its LLM call (bounded 3s sleep) as well.
    let chat1 = post_run_stream(
        &client,
        &format!("{base_url}/"),
        &json!({
            "conversation_id": conv_id,
            "message": format!("{} first question", mock::hang()),
            "model_id": "mock-chat-v1",
        }),
    )
    .await;
    let u1_id = u_id_from_lines(&chat1);
    let bvcv1 = head_bvcv(&chat1);
    assert_eq!(bvcv1, json!({ u1_id.clone(): 1 }), "the post-chat dense bvcv is {{ U1: 1 }}: {bvcv1}");

    // ── Mid-flight window: a second chat (U2 under A1) is held in the mock's
    // 3s LLM sleep. The U node is committed + relayed (unit 0) BEFORE the LLM
    // call, so once the first line is read the generation is in flight (the
    // registry entry is inserted synchronously in the handler, before the
    // spawn).
    let mut resp = client
        .post(format!("{base_url}/"))
        .header("content-type", "application/json")
        .body(
            json!({
                "conversation_id": conv_id,
                "message": "second question",
                "model_id": "mock-chat-v1",
                "branch_viewed_child_variant": bvcv1,
            })
            .to_string(),
        )
        .send()
        .await
        .expect("the hang chat request succeeds (transport error — is the backend running?)");
    asserts::status(resp.status(), StatusCode::OK);
    let mut buf: Vec<u8> = Vec::new();
    let first = next_line(&mut resp, &mut buf).await.expect("the U node is relayed first (unit 0)");
    assert_eq!(first["type"].as_str(), Some("message"), "the chat's first line is the U node: {first}");
    assert_eq!(first["message"]["role"].as_str(), Some("user"), "the first relayed node is the U: {first}");

    // (a) Delete while the generation is active → 409 (raw details; no
    // auto-stop — the conversation must still exist).
    let (status, text) = delete_status(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    asserts::status(status, StatusCode::CONFLICT);
    assert!(text.contains("a generation is already active"), "the 409 names the active generation: {text}");
    assert!(list_contains(&client, &base_url, &conv_id).await, "the 409 must not have deleted the conversation");

    // (b) Stop the generation — the explicit escape path (the public Stop
    // API the row's Stop button issues).
    let (status, _) = post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/stop"), &json!({})).await;
    asserts::status(status, StatusCode::OK);

    // (c) Drain the stream to completion: end of stream implies the
    // generation task exited and its registry entry was removed.
    while let Some(_line) = next_line(&mut resp, &mut buf).await {}

    // (d) Delete now succeeds — and the conversation is gone from the list.
    let (status, body) = delete_status(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    asserts::status(status, StatusCode::OK);
    let ok: serde_json::Value =
        serde_json::from_str(&body).unwrap_or_else(|_| panic!("DELETE body is valid JSON: {body}"));
    asserts::field(&ok, "/status", &json!("ok"));
    asserts::field(&ok, "/id", &json!(conv_id));
    assert!(
        !list_contains(&client, &base_url, &conv_id).await,
        "the deleted conversation must be gone from GET /conversations"
    );
}

/// A conversation with linked applications: the delete cascades the link rows
/// and the messages, but the linked `applications` rows are UNTOUCHED.
#[tokio::test]
async fn delete_preserves_linked_applications() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "delete-linked-apps").await;

    let app_id = seed_app(&client, &base_url, AppSeed::new("Delete Preserved Co")).await;

    // Link through the public endpoint (the one the frontend uses).
    let (status, _) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/applications/{app_id}"), &json!({}))
            .await;
    asserts::status(status, StatusCode::OK);
    let linked = linked_app_ids(&client, &base_url, &conv_id).await;
    assert_eq!(linked, vec![app_id.clone()], "the app is linked before the delete; linked: {linked:?}");

    // Delete the conversation.
    let (status, body) = delete_status(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    asserts::status(status, StatusCode::OK);
    let ok: serde_json::Value =
        serde_json::from_str(&body).unwrap_or_else(|_| panic!("DELETE body is valid JSON: {body}"));
    asserts::field(&ok, "/status", &json!("ok"));

    // The application row is UNTOUCHED.
    let (status, app) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&app, "/id", &json!(app_id));
    asserts::field(&app, "/company", &json!("Delete Preserved Co"));

    // The link row is gone (cascaded): the application no longer lists the
    // deleted conversation.
    let (status, convs) = get_parsed(&client, &format!("{base_url}/applications/{app_id}/conversations")).await;
    asserts::status(status, StatusCode::OK);
    assert!(
        convs.as_array().is_some_and(|a| a.is_empty()),
        "the cascaded link row is gone — the application lists no conversations: {convs}"
    );

    // Cleanup: the conversation is already deleted (the guard's drop-time
    // delete is a no-op for it) and the link row already cascaded (the guard
    // no longer finds it), so the test deletes the application itself.
    delete_app(&client, &base_url, &app_id).await;
}

/// An unknown conversation id is a 404 with the id in the details. No
/// conversation is created, so there is nothing to clean up.
#[tokio::test]
async fn delete_unknown_conversation_is_404() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let unknown_id = uuid::Uuid::new_v4().to_string();
    let (status, body) = delete_status(&client, &format!("{base_url}/conversations/{unknown_id}")).await;
    asserts::status(status, StatusCode::NOT_FOUND);
    assert!(body.contains(&unknown_id), "the 404 detail names the offending id, got: {body}");
}
