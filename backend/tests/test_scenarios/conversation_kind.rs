use reqwest::{Client, StatusCode};
use serde_json::json;

use crate::testkit::{asserts, check_backend, get_backend_url, get_parsed, post_json_status, post_run, ConvGuard};

const ROOT_USER_MSG: &str = "hello from the kind acceptance probe";
const STORED_MODEL: &str = "kind-test-stored-model";

#[tokio::test]
async fn test_chat_post_with_gated_kind_creates_conversation_of_that_kind() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let mut guard = ConvGuard::new();
    for kind in ["import", "onboarding"] {
        let chat: serde_json::Value = post_run(
            &client,
            &base_url,
            &json!({
                "message": format!("hello {kind}"),
                "model_id": STORED_MODEL,
                "tools": [],
                "generate_reasoning": true,
                "kind": kind,
            }),
        )
        .await;

        let conv_id = chat["conversation_id"].as_str().expect("conversation_id").to_string();
        guard.track(&conv_id);

        let (status, list) = get_parsed(&client, &format!("{}/conversations", base_url)).await;
        asserts::status(status, StatusCode::OK);
        let items = list.as_array().expect("the conversation list is an array");
        let item = items
            .iter()
            .find(|item| item["id"].as_str() == Some(conv_id.as_str()))
            .unwrap_or_else(|| panic!("conversation {conv_id} (kind '{kind}') is missing from GET /conversations"));
        asserts::field(item, "/kind", &json!(kind));
    }
}

#[tokio::test]
async fn test_invalid_kind_is_rejected_with_the_four_kind_error() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, body) = post_json_status(
        &client,
        &base_url,
        &json!({
            "message": ROOT_USER_MSG,
            "model_id": STORED_MODEL,
            "tools": [],
            "generate_reasoning": true,
            "kind": "bogus",
        }),
    )
    .await;

    asserts::status(status, StatusCode::BAD_REQUEST);
    assert!(
        body.contains("kind must be one of 'chat', 'insight', 'import', 'onboarding' (got 'bogus')"),
        "expected the canonical four-kind error in the body, got: {body}"
    );
}
