use reqwest::StatusCode;
use serde_json::json;

use crate::testkit::mock;
use crate::testkit::{asserts, get_json_status, Forest, ForestGrow, Tree, TreeSpec};

fn message_with_id<'a>(messages: &'a [serde_json::Value], id: &str) -> &'a serde_json::Value {
    messages.iter().find(|m| m["id"] == id).unwrap_or_else(|| panic!("message {id} not in GET response"))
}

fn node_id<'a>(tree: &'a Tree, label: &str) -> &'a str {
    tree.ctx
        .label_to_id
        .get(label)
        .map(String::as_str)
        .unwrap_or_else(|| panic!("label {label} not registered in tree"))
}

#[tokio::test]
async fn edit_preserves_signed_reasoning() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Edit Preserves Signed Reasoning")
                .root_user(format!("Explain why the sky is blue. {} {}", mock::reasoning(), mock::anthropic()))
                .root_assy("ignored — the mock decides")
                .edit("$root_assistant", "edited visible text"),
        )
        .await;

    let tree = forest.first_tree();

    tree.assert_content_type("$root_assistant", "text");
    tree.assert_content_eq("$root_assistant", "edited visible text");

    let conv_id = forest.first_conv_id();
    let (status, body_str) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    asserts::status(status, StatusCode::OK);
    let body: serde_json::Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let a_content = &message_with_id(messages, node_id(tree, "$root_assistant"))["content"];
    assert_eq!(
        a_content,
        &json!([
            { "type": "reasoning", "text": "mock anthropic thinking", "signature": "mock-sig-1" },
            { "type": "text", "text": "edited visible text" }
        ]),
        "an assistant edit must carry the persisted signed Reasoning block over"
    );
}

#[tokio::test]
async fn edit_preserves_unsigned_reasoning() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Edit Preserves Unsigned Reasoning")
                .root_user(format!("Explain why the sky is blue. {}", mock::reasoning()))
                .root_assy("ignored — the mock decides")
                .edit("$root_assistant", "edited visible text"),
        )
        .await;

    let tree = forest.first_tree();

    tree.assert_content_type("$root_assistant", "text");
    tree.assert_content_eq("$root_assistant", "edited visible text");

    let conv_id = forest.first_conv_id();
    let (status, body_str) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    asserts::status(status, StatusCode::OK);
    let body: serde_json::Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let a_content = &message_with_id(messages, node_id(tree, "$root_assistant"))["content"];
    assert_eq!(
        a_content,
        &json!([
            { "type": "reasoning", "text": "mock reasoning trace", "signature": null },
            { "type": "text", "text": "edited visible text" }
        ]),
        "an assistant edit must carry the persisted unsigned Reasoning block over"
    );
}
