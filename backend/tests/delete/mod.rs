use reqwest::{Client, StatusCode};
use serde_json::json;

use crate::testkit::mock;
use crate::testkit::{
    asserts, check_backend, delete_app, delete_status, get_backend_url, get_db_pool, get_json_status, get_parsed,
    linked_app_ids, next_line, post_json_status, post_run, post_run_stream, seed_app, seed_conversation, AppSeed,
    ConvGuard,
};

async fn list_contains(client: &Client, base_url: &str, conv_id: &str) -> bool {
    let (status, list) = get_parsed(client, &format!("{base_url}/conversations")).await;
    asserts::status(status, StatusCode::OK);
    list.as_array().expect("conversations is an array").iter().any(|e| e["id"] == conv_id)
}

fn u_id_from_lines(lines: &[serde_json::Value]) -> String {
    lines
        .iter()
        .find(|line| line.get("type").is_some_and(|t| t == "message"))
        .and_then(|line| line["message"]["id"].as_str())
        .expect("the chat stream relays the U node (unit 0)")
        .to_string()
}

fn head_bvcv(lines: &[serde_json::Value]) -> serde_json::Value {
    lines.iter().find(|line| line.get("type").is_none()).expect("the chat completes with a final line")
        ["branch_viewed_child_variant"]
        .clone()
}

#[tokio::test]
async fn delete_idle_conversation_removes_it_entirely() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let value: serde_json::Value = post_run(
        &client,
        &format!("{base_url}/"),
        &json!({ "message": "delete seed", "model_id": "mock-chat-v1", "generate_reasoning": true }),
    )
    .await;
    let conv_id = value["conversation_id"].as_str().expect("response carries conversation_id").to_string();
    let mut guard = ConvGuard::new();
    guard.track(&conv_id);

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
    let (status, text) = get_json_status(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    asserts::status(status, StatusCode::BAD_REQUEST);
    assert!(text.contains("Conversation not found"), "the load endpoint names the missing conversation: {text}");
}

#[tokio::test]
async fn delete_while_generation_active_is_409_then_succeeds_after_stop() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "delete-active-gen").await;

    let chat1 = post_run_stream(
        &client,
        &format!("{base_url}/"),
        &json!({
            "conversation_id": conv_id,
            "message": format!("{} first question", mock::hang()),
            "model_id": "mock-chat-v1",
            "generate_reasoning": true,
        }),
    )
    .await;
    let u1_id = u_id_from_lines(&chat1);
    let bvcv1 = head_bvcv(&chat1);
    assert_eq!(bvcv1, json!({ u1_id.clone(): 1 }), "the post-chat dense bvcv is {{ U1: 1 }}: {bvcv1}");

    let mut resp = client
        .post(format!("{base_url}/"))
        .header("content-type", "application/json")
        .body(
            json!({
                "conversation_id": conv_id,
                "message": "second question",
                "model_id": "mock-chat-v1",
                "generate_reasoning": true,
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

    let (status, text) = delete_status(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    asserts::status(status, StatusCode::CONFLICT);
    assert!(text.contains("a generation is already active"), "the 409 names the active generation: {text}");
    assert!(list_contains(&client, &base_url, &conv_id).await, "the 409 must not have deleted the conversation");

    let (status, _) = post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/stop"), &json!({})).await;
    asserts::status(status, StatusCode::OK);

    while let Some(_line) = next_line(&mut resp, &mut buf).await {}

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

#[tokio::test]
async fn delete_preserves_linked_applications() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "delete-linked-apps").await;

    let app_id = seed_app(&client, &base_url, AppSeed::new("Delete Preserved Co")).await;

    let (status, _) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/applications/{app_id}"), &json!({}))
            .await;
    asserts::status(status, StatusCode::OK);
    let linked = linked_app_ids(&client, &base_url, &conv_id).await;
    assert_eq!(linked, vec![app_id.clone()], "the app is linked before the delete; linked: {linked:?}");

    let (status, body) = delete_status(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    asserts::status(status, StatusCode::OK);
    let ok: serde_json::Value =
        serde_json::from_str(&body).unwrap_or_else(|_| panic!("DELETE body is valid JSON: {body}"));
    asserts::field(&ok, "/status", &json!("ok"));

    let (status, app) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&app, "/id", &json!(app_id));
    asserts::field(&app, "/company_name", &json!("Delete Preserved Co"));

    let (status, convs) = get_parsed(&client, &format!("{base_url}/applications/{app_id}/conversations")).await;
    asserts::status(status, StatusCode::OK);
    assert!(
        convs.as_array().is_some_and(|a| a.is_empty()),
        "the cascaded link row is gone — the application lists no conversations: {convs}"
    );

    delete_app(&client, &base_url, &app_id).await;
}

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
