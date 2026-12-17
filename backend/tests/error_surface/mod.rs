use reqwest::{Client, StatusCode};
use serde_json::json;

use crate::testkit::{asserts, check_backend, get_backend_url, get_json_status, post_json_status, post_run};

fn random_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn details(body: &str) -> String {
    let value: serde_json::Value = serde_json::from_str(body).expect("error body is valid JSON");
    value["details"].as_str().expect("details field is a string").to_string()
}

async fn root_chat(client: &Client, base_url: &str) -> (String, String, String) {
    let value: serde_json::Value = post_run(
        client,
        &format!("{base_url}/"),
        &json!({ "message": "error surface probe", "model_id": "mock-chat-v1", "generate_reasoning": true }),
    )
    .await;
    let field = |name: &str| {
        value[name].as_str().unwrap_or_else(|| panic!("{name} is a string in the chat response: {value}")).to_string()
    };
    (field("conversation_id"), field("user_message_id"), field("assistant_message_id"))
}

async fn conversation_body(client: &Client, base_url: &str, conv_id: &str) -> serde_json::Value {
    let (status, text) = get_json_status(client, &format!("{base_url}/conversations/{conv_id}")).await;
    asserts::status(status, StatusCode::OK);
    serde_json::from_str(&text).expect("conversation body is valid JSON")
}

#[tokio::test]
async fn fork_missing_forking_point_is_400() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (conv_id, _, _) = root_chat(&client, &base_url).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);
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

    asserts::status(status, StatusCode::BAD_REQUEST);
    assert!(
        details(&text).contains(&format!("forking point {forking_point_id} not found")),
        "the 400 must name the missing forking point: {text}"
    );
}

#[tokio::test]
async fn branch_missing_target_is_404() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (conv_id, _, _) = root_chat(&client, &base_url).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);
    let body = conversation_body(&client, &base_url, &conv_id).await;
    let bvcv = body["branch_viewed_child_variant"].clone();

    let head_id = random_id();
    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/branch"),
        &json!({
            "run_id": format!("r_{head_id}"),
            "generate_reasoning": true,
            "branch_viewed_child_variant": bvcv,
        }),
    )
    .await;

    asserts::status(status, StatusCode::NOT_FOUND);
    assert!(
        details(&text).contains(&format!("run head not found for run_id r_{head_id} (head id {head_id})")),
        "the 404 must name the missing run head: {text}"
    );
}

/// Cross-conversation branch targets used to be silently operated on
/// (200); this pins the 404 that names both conversations.
#[tokio::test]
async fn branch_cross_conversation_is_404() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (conv_a, _, _) = root_chat(&client, &base_url).await;
    let (conv_b, _, assistant_b) = root_chat(&client, &base_url).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_a);
    guard.track(&conv_b);
    let body_a = conversation_body(&client, &base_url, &conv_a).await;
    let bvcv_a = body_a["branch_viewed_child_variant"].clone();

    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_a}/branch"),
        &json!({
            "run_id": format!("r_{assistant_b}"),
            "generate_reasoning": true,
            "branch_viewed_child_variant": bvcv_a,
        }),
    )
    .await;

    asserts::status(status, StatusCode::NOT_FOUND);
    assert!(
        details(&text).contains(&format!(
            "run {assistant_b} (run_id r_{assistant_b}) is in conversation {conv_b}, not conversation {conv_a}"
        )),
        "the 404 must name the run and both conversations: {text}"
    );
}

#[tokio::test]
async fn fork_cross_conversation_is_400() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (conv_a, _, _) = root_chat(&client, &base_url).await;
    let (conv_b, _, assistant_b) = root_chat(&client, &base_url).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_a);
    guard.track(&conv_b);
    let body_a = conversation_body(&client, &base_url, &conv_a).await;
    let bvcv_a = body_a["branch_viewed_child_variant"].clone();

    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_a}/fork"),
        &json!({
            "forking_point_id": assistant_b,
            "branch_viewed_child_variant": bvcv_a,
        }),
    )
    .await;

    asserts::status(status, StatusCode::BAD_REQUEST);
    assert!(
        details(&text).contains(&format!("forking point {assistant_b} is not in conversation {conv_a}")),
        "the 400 must name the forking point and the target conversation: {text}"
    );
}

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
            "model_id": "mock-chat-v1",
            "generate_reasoning": true,
        }),
    )
    .await;

    asserts::status(status, StatusCode::BAD_REQUEST);
    assert!(
        details(&text).contains(&format!("conversation not found: {conversation_id}")),
        "the 400 must name the missing conversation: {text}"
    );
}
