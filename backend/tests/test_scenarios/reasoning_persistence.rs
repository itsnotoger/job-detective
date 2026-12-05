use reqwest::StatusCode;
use serde_json::json;

use crate::testkit::mock;
use crate::testkit::{asserts, get_json_status, ChatOp, Forest, ForestAssert, ForestGrow, Tree, TreeSpec};

fn reasoning_block() -> serde_json::Value {
    json!({ "type": "reasoning", "text": "mock reasoning trace", "signature": null })
}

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
async fn reasoning_persisted_and_refed() {
    let shape_probe = format!("what now? {}", mock::shape());
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Reasoning Persist + Refeed")
                .root_user(format!("Explain why the sky is blue. {}", mock::reasoning()))
                .root_assy("ignored — the mock decides")
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: &shape_probe,
                    user: "",
                    assy: "$shape",
                    tools: vec![],
                }),
        )
        .await;

    let tree = forest.first_tree();

    tree.assert_content_type("$root_assistant", "text");

    tree.assert_content_eq(
        "$root_assistant",
        "mock llm response for user message: Explain why the sky is blue. [MOCK_REASONING]",
    );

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
            reasoning_block(),
            { "type": "text", "text": "mock llm response for user message: Explain why the sky is blue. [MOCK_REASONING]" }
        ]),
        "the final A node persists the Reasoning block first, then the Text block"
    );

    forest.assert_reply_eq("$shape", "shape: S:t U:t A:r+t U:t");
}

#[tokio::test]
async fn reasoning_persisted_when_toggle_off() {
    let shape_probe = format!("what now? {}", mock::shape());
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Reasoning Toggle Off")
                .root_user(format!("Explain why the sky is blue. {}", mock::reasoning()))
                .root_assy("ignored — the mock decides")
                .root_generate_reasoning(false)
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: &shape_probe,
                    user: "",
                    assy: "$shape_off",
                    tools: vec![],
                }),
        )
        .await;

    let tree = forest.first_tree();

    tree.assert_content_type("$root_assistant", "text");
    tree.assert_content_eq(
        "$root_assistant",
        "mock llm response for user message: Explain why the sky is blue. [MOCK_REASONING]",
    );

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
            reasoning_block(),
            { "type": "text", "text": "mock llm response for user message: Explain why the sky is blue. [MOCK_REASONING]" }
        ]),
        "toggle OFF: the final A node STILL persists the Reasoning block first"
    );

    forest.assert_reply_eq("$shape_off", "shape: S:t U:t A:r+t U:t");
}

#[tokio::test]
async fn c_node_reasoning_round_trip() {
    let shape_probe = format!("what now? {}", mock::shape());
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("C Node Reasoning Round Trip")
                .root_user(format!("Check the weather in Paris. {} {}", mock::reasoning(), mock::native_tool(None)))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_sql"])
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: &shape_probe,
                    user: "",
                    assy: "$shape_c",
                    tools: vec!["query_sql".to_string()],
                }),
        )
        .await;

    let tree = forest.first_tree();

    assert_eq!(tree.message_count(), 6, "the tool turn (4) plus the shape-probe follow-up (2) persist a 6-node chain");
    tree.assert_content_type("$root_tool_use_1", "tool_use").assert_content_type("$root_assistant", "text");
    tree.assert_content_eq("$root_tool_use_1", "");

    let conv_id = forest.first_conv_id();
    let (status, body_str) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    asserts::status(status, StatusCode::OK);
    let body: serde_json::Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let c_content = message_with_id(messages, node_id(tree, "$root_tool_use_1"))["content"].clone();
    assert_eq!(
        c_content,
        json!([
            reasoning_block(),
            {
                "type": "tool_use",
                "id": "mock_tu_1",
                "name": "query_sql",
                "input": { "query": "SELECT 1 AS one FROM applications LIMIT 0" }
            }
        ]),
        "the C node persists the Reasoning block first, then the ToolUse block"
    );

    let a_content = message_with_id(messages, node_id(tree, "$root_assistant"))["content"].clone();
    assert_eq!(
        a_content,
        json!([
            reasoning_block(),
            { "type": "text", "text": "poc final: []" }
        ]),
        "the final A node persists the Reasoning block first, then the Text block"
    );

    let refetch = Tree::from_api(&forest.client, &forest.base_url, &conv_id, tree.ctx.clone()).await;
    assert_eq!(refetch.message_count(), 6, "re-fetch should return the same 6 nodes");

    let (status, body_str) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    asserts::status(status, StatusCode::OK);
    let body: serde_json::Value = serde_json::from_str(&body_str).expect("re-fetch GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let c_content_refetch = message_with_id(messages, node_id(&refetch, "$root_tool_use_1"))["content"].clone();
    assert_eq!(c_content_refetch, c_content, "the C node's content array is stable across a re-fetch");

    let a_content_refetch = message_with_id(messages, node_id(&refetch, "$root_assistant"))["content"].clone();
    assert_eq!(a_content_refetch, a_content, "the final A node's content array is stable across a re-fetch");

    forest.assert_reply_eq("$shape_c", "shape: S:t U:t C:r+tu R:tr A:r+t U:t");
}

#[tokio::test]
async fn anthropic_dialect_thinking_round_trip() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Anthropic Dialect Thinking Round Trip")
                .root_user(format!("Explain why the sky is blue. {} {}", mock::reasoning(), mock::anthropic()))
                .root_assy("ignored — the mock decides")
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: "what now?",
                    user: "",
                    assy: "$anthro_follow",
                    tools: vec![],
                }),
        )
        .await;

    let tree = forest.first_tree();

    tree.assert_content_type("$root_assistant", "text");
    tree.assert_content_eq("$root_assistant", "anthropic: K:enabled S:t U:t");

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
            { "type": "text", "text": "anthropic: K:enabled S:t U:t" }
        ]),
        "the final A node persists the signed Reasoning block first, then the Text block"
    );

    forest.assert_reply_eq("$anthro_follow", "anthropic: K:enabled S:t U:t A:r(sig=mock-sig-1)+t U:t");
}

#[tokio::test]
async fn anthropic_dialect_knob_off() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Anthropic Dialect Knob Off")
                .root_user(format!("Explain why the sky is blue. {} {}", mock::reasoning(), mock::anthropic()))
                .root_assy("ignored — the mock decides")
                .root_generate_reasoning(false),
        )
        .await;

    let tree = forest.first_tree();

    tree.assert_content_type("$root_assistant", "text");
    forest.assert_reply_eq("$root_assistant", "anthropic: K:disabled S:t U:t");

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
            { "type": "text", "text": "anthropic: K:disabled S:t U:t" }
        ]),
        "knob OFF: the final A node has NO Reasoning block (the knob gates generation)"
    );
}

#[tokio::test]
async fn anthropic_dialect_redacted_skipped() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Anthropic Dialect Redacted Skipped")
                .root_user(format!(
                    "Explain why the sky is blue. {} {} {}",
                    mock::reasoning(),
                    mock::anthropic(),
                    mock::redacted()
                ))
                .root_assy("ignored — the mock decides"),
        )
        .await;

    let tree = forest.first_tree();

    tree.assert_content_type("$root_assistant", "text");
    forest.assert_reply_eq("$root_assistant", "anthropic: K:enabled S:t U:t");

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
            { "type": "text", "text": "anthropic: K:enabled S:t U:t" }
        ]),
        "the redacted_thinking block is skipped — the content array is [Reasoning, Text] only"
    );
}
