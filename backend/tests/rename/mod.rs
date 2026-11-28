//! `PATCH /conversations/:id` — manual naming (plan 0054, Inc 1 backend).
//!
//! - happy path: a real conversation created through the public API (mock
//!   provider) is renamed; the new title reads back through `GET
//!   /conversations`, and — the D3 assertion — `updated_at` and `revision` are
//!   UNCHANGED (a rename is metadata-only: no content commit, no re-sort);
//! - blank/whitespace-only title → 400 with raw details, the title untouched;
//! - title over the 200-character limit → 400 with raw details (and exactly
//!   200 characters is accepted — the cap is inclusive);
//! - unknown conversation id → 404 with the id in the details.
//!
//! Cleanup: `ConvGuard` (RAII) deletes every conversation the tests create —
//! on both success and panic paths — so the run leaves no orphans.

use serde_json::json;

use crate::testkit::{
    asserts, check_backend, get_backend_url, get_db_pool, get_parsed, patch_json_status, post_run, seed_conversation,
    ConvGuard,
};

/// The list entry for a conversation id, or a panic with the full list.
async fn list_entry(client: &reqwest::Client, base_url: &str, conv_id: &str) -> serde_json::Value {
    let (status, list) = get_parsed(client, &format!("{base_url}/conversations")).await;
    asserts::status(status, reqwest::StatusCode::OK);
    let entries = list.as_array().expect("conversations is an array");
    entries
        .iter()
        .find(|e| e["id"] == conv_id)
        .cloned()
        .unwrap_or_else(|| panic!("conversation {conv_id} not in the list: {list}"))
}

/// Happy path + D3: create a conversation through the public API (mock
/// provider), PATCH a new title, and assert the new title reads back through
/// the conversation list with `updated_at` and `revision` UNCHANGED (plan
/// 0054 D3 — the list sorts `updated_at DESC` and the rename must not jiggle
/// the row; the rename is not a content commit, so `revision` stays).
#[tokio::test]
async fn rename_updates_the_title_without_bumping_updated_at_or_revision() {
    let client = reqwest::Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // A real conversation through the public API (the mock provider answers
    // deterministically).
    let value: serde_json::Value =
        post_run(&client, &format!("{base_url}/"), &json!({ "message": "rename seed", "model_id": "mock-chat-v1" }))
            .await;
    let conv_id = value["conversation_id"].as_str().expect("response carries conversation_id").to_string();
    let mut guard = ConvGuard::new();
    guard.track(&conv_id);

    let new_title = format!("Renamed-{}", uuid::Uuid::new_v4());

    // Baseline: the D3 columns (and the old title) BEFORE the rename.
    let before = list_entry(&client, &base_url, &conv_id).await;
    let old_title = before["title"].clone();
    let updated_at_before = before["updated_at"].clone();
    let revision_before = before["revision"].clone();

    // Rename.
    let (status, body) =
        patch_json_status(&client, &format!("{base_url}/conversations/{conv_id}"), &json!({ "title": new_title }))
            .await;
    asserts::status(status, reqwest::StatusCode::OK);
    let ok: serde_json::Value =
        serde_json::from_str(&body).unwrap_or_else(|_| panic!("PATCH body is valid JSON: {body}"));
    asserts::field(&ok, "/status", &json!("ok"));
    asserts::field(&ok, "/id", &json!(conv_id));
    asserts::field(&ok, "/title", &json!(new_title));

    // The new title reads back through the list — and the D3 columns are
    // untouched.
    let after = list_entry(&client, &base_url, &conv_id).await;
    assert_ne!(
        after["title"], old_title,
        "the rename actually changed the title (old: {old_title}, new: {})",
        after["title"]
    );
    assert_eq!(after["title"], json!(new_title), "the new title reads back through GET /conversations: {after}");
    assert_eq!(
        after["updated_at"], updated_at_before,
        "D3: a rename must not bump updated_at (the list sorts updated_at DESC — a rename must not jiggle the row): before={updated_at_before:?}, after={:?}",
        after["updated_at"]
    );
    assert_eq!(
        after["revision"], revision_before,
        "D3: a rename is not a content commit — revision must not bump: before={revision_before:?}, after={:?}",
        after["revision"]
    );
}

/// A whitespace-only title is rejected with a 400 carrying the raw detail,
/// and the stored title is left untouched. (Validation precedes the
/// existence check, so the 400 is asserted against a REAL conversation to
/// keep the 404-vs-400 precedence unambiguous.)
#[tokio::test]
async fn rename_blank_title_is_400() {
    let client = reqwest::Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "rename-blank-seed").await;

    let (status, body) =
        patch_json_status(&client, &format!("{base_url}/conversations/{conv_id}"), &json!({ "title": "    \t  " }))
            .await;
    asserts::status(status, reqwest::StatusCode::BAD_REQUEST);
    assert!(body.contains("non-empty"), "the 400 detail names the violation (non-empty after trimming), got: {body}");

    // The stored title is untouched.
    let entry = list_entry(&client, &base_url, &conv_id).await;
    asserts::field(&entry, "/title", &json!("rename-blank-seed"));
}

/// A title over the 200-character limit is rejected with a 400 naming the
/// limit and the actual length; exactly 200 characters is accepted (the cap
/// is inclusive).
#[tokio::test]
async fn rename_oversized_title_is_400_and_the_cap_is_inclusive() {
    let client = reqwest::Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "rename-length-seed").await;

    // 201 chars → 400 with raw details (the limit and the actual length).
    let too_long = "a".repeat(201);
    let (status, body) =
        patch_json_status(&client, &format!("{base_url}/conversations/{conv_id}"), &json!({ "title": too_long })).await;
    asserts::status(status, reqwest::StatusCode::BAD_REQUEST);
    assert!(
        body.contains("200") && body.contains("201"),
        "the 400 detail names the limit and the actual length, got: {body}"
    );

    // The boundary: exactly 200 chars → 200, and it reads back.
    let at_limit = format!("b{}", "a".repeat(199));
    assert_eq!(at_limit.chars().count(), 200);
    let (status, _body) =
        patch_json_status(&client, &format!("{base_url}/conversations/{conv_id}"), &json!({ "title": at_limit })).await;
    asserts::status(status, reqwest::StatusCode::OK);
    let entry = list_entry(&client, &base_url, &conv_id).await;
    assert_eq!(entry["title"], json!(at_limit), "the exactly-200-char title reads back: {entry}");
}

/// An unknown conversation id is a 404 with the id in the details. No
/// conversation is created, so there is nothing to clean up.
#[tokio::test]
async fn rename_unknown_conversation_is_404() {
    let client = reqwest::Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let unknown_id = uuid::Uuid::new_v4().to_string();
    let (status, body) =
        patch_json_status(&client, &format!("{base_url}/conversations/{unknown_id}"), &json!({ "title": "nope" }))
            .await;
    asserts::status(status, reqwest::StatusCode::NOT_FOUND);
    assert!(body.contains(&unknown_id), "the 404 detail names the offending id, got: {body}");
}
