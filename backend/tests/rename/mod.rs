use serde_json::json;

use crate::testkit::{
    asserts, check_backend, get_backend_url, get_db_pool, get_parsed, patch_json_status, post_run, seed_conversation,
    ConvGuard,
};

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

#[tokio::test]
async fn rename_updates_the_title_without_bumping_updated_at_or_revision() {
    let client = reqwest::Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let value: serde_json::Value = post_run(
        &client,
        &format!("{base_url}/"),
        &json!({ "message": "rename seed", "model_id": "mock-chat-v1", "generate_reasoning": true }),
    )
    .await;
    let conv_id = value["conversation_id"].as_str().expect("response carries conversation_id").to_string();
    let mut guard = ConvGuard::new();
    guard.track(&conv_id);

    let new_title = format!("Renamed-{}", uuid::Uuid::new_v4());

    let before = list_entry(&client, &base_url, &conv_id).await;
    let old_title = before["title"].clone();
    let updated_at_before = before["updated_at"].clone();
    let revision_before = before["revision"].clone();

    let (status, body) =
        patch_json_status(&client, &format!("{base_url}/conversations/{conv_id}"), &json!({ "title": new_title }))
            .await;
    asserts::status(status, reqwest::StatusCode::OK);
    let ok: serde_json::Value =
        serde_json::from_str(&body).unwrap_or_else(|_| panic!("PATCH body is valid JSON: {body}"));
    asserts::field(&ok, "/status", &json!("ok"));
    asserts::field(&ok, "/id", &json!(conv_id));
    asserts::field(&ok, "/title", &json!(new_title));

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

    let entry = list_entry(&client, &base_url, &conv_id).await;
    asserts::field(&entry, "/title", &json!("rename-blank-seed"));
}

#[tokio::test]
async fn rename_oversized_title_is_400_and_the_cap_is_inclusive() {
    let client = reqwest::Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "rename-length-seed").await;

    let too_long = "a".repeat(201);
    let (status, body) =
        patch_json_status(&client, &format!("{base_url}/conversations/{conv_id}"), &json!({ "title": too_long })).await;
    asserts::status(status, reqwest::StatusCode::BAD_REQUEST);
    assert!(
        body.contains("200") && body.contains("201"),
        "the 400 detail names the limit and the actual length, got: {body}"
    );

    let at_limit = format!("b{}", "a".repeat(199));
    assert_eq!(at_limit.chars().count(), 200);
    let (status, _body) =
        patch_json_status(&client, &format!("{base_url}/conversations/{conv_id}"), &json!({ "title": at_limit })).await;
    asserts::status(status, reqwest::StatusCode::OK);
    let entry = list_entry(&client, &base_url, &conv_id).await;
    assert_eq!(entry["title"], json!(at_limit), "the exactly-200-char title reads back: {entry}");
}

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
