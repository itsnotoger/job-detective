//! Pins end-to-end over the public API that a tool-execution error — or a tool_use whose name is not in the offered set — is transported as a FAILED tool_result (is_error: true) and the run continues instead of aborting.
//! This file exercises only the OpenAI dialect; the Anthropic is_error-always-explicit wire property is pinned by byte-exact unit tests in src/llm/anthropic.rs (tests at :203/:233).

use reqwest::StatusCode;
use serde_json::json;

use crate::testkit::mock;
use crate::testkit::{asserts, get_json_status, ChatOp, Forest, ForestGrow, TreeSpec};

fn message_with_id<'a>(messages: &'a [serde_json::Value], id: &str) -> &'a serde_json::Value {
    messages.iter().find(|m| m["id"] == id).unwrap_or_else(|| panic!("message {id} not in GET response"))
}

const WRITE_REJECTED_ERROR: &str = "Validation error: Only SELECT statements are allowed for safety.";

const WRITE_QUERY: &str = "DELETE FROM applications WHERE id = 'x'";

#[tokio::test]
async fn simple_failure_transports_failed_result_and_completes() {
    let shape_msg = format!("what now? {}", mock::shape());
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Tool Failure - Simple Failure")
                .root_user(format!("Check the weather in Paris. {}", mock::native_tool(Some(WRITE_QUERY))))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_sql"])
                // Tools stay enabled here: build_llm_input (src/handlers/tool_loop/persist.rs:220) filters tool_use/tool_result nodes out of the LLM input when no tools are offered — so the shape echo reflects the prior failed C/R only with tools on.
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: &shape_msg,
                    user: "",
                    assy: "$shape_fail",
                    tools: vec!["query_sql".to_string()],
                }),
        )
        .await;

    let tree = forest.first_tree();
    let conv_id = forest.first_conv_id();

    assert_eq!(tree.message_count(), 6, "U -> C -> R -> A, plus the follow-up pair");
    tree.assert_role("$root_user", "user")
        .assert_role("$root_tool_use_1", "tool_use")
        .assert_role("$root_tool_result_1", "tool_result")
        .assert_role("$root_assistant", "assistant");

    tree.assert_content_type("$root_assistant", "text");
    tree.assert_content_eq("$root_assistant", &format!("poc final: {WRITE_REJECTED_ERROR}"));

    let (status, body_str) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    asserts::status(status, StatusCode::OK);
    let body: serde_json::Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let c_id = tree.ctx.require_id("$root_tool_use_1");
    let r_id = tree.ctx.require_id("$root_tool_result_1");

    let tool_use_block = &message_with_id(messages, &c_id)["content"][0];
    assert_eq!(tool_use_block["type"], "tool_use");
    assert_eq!(tool_use_block["id"], "mock_tu_1");
    assert_eq!(tool_use_block["name"], "query_sql");
    assert_eq!(tool_use_block["input"], json!({"query": WRITE_QUERY}));

    let tool_result_block = &message_with_id(messages, &r_id)["content"][0];
    assert_eq!(tool_result_block["type"], "tool_result");
    assert_eq!(tool_result_block["tool_use_id"], "mock_tu_1");
    assert_eq!(tool_result_block["content"], WRITE_REJECTED_ERROR);
    assert_eq!(tool_result_block["is_error"], true, "a failed tool result carries is_error: true");

    tree.assert_content_eq("$shape_fail", "shape: S:t U:t C:tu R:tr! A:t U:t");
}

#[tokio::test]
async fn hallucinated_tool_transport_and_removed_name_reads_back() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Tool Failure - Hallucinated Tool")
                .root_user(format!("Open the lock. {}", mock::hallucinated_tool()))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_sql"]),
        )
        .await;

    let tree = forest.first_tree();
    let conv_id = forest.first_conv_id();

    assert_eq!(tree.message_count(), 4, "U -> C -> R -> A");
    tree.assert_role("$root_user", "user")
        .assert_role("$root_tool_use_1", "tool_use")
        .assert_role("$root_tool_result_1", "tool_result")
        .assert_role("$root_assistant", "assistant");

    tree.assert_content_type("$root_assistant", "text");
    tree.assert_content_eq("$root_assistant", "mock hallucinated tool: run ended (no correction)");

    let (status, body_str) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    asserts::status(status, StatusCode::OK);
    let body: serde_json::Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let c_id = tree.ctx.require_id("$root_tool_use_1");
    let r_id = tree.ctx.require_id("$root_tool_result_1");

    let tool_use_block = &message_with_id(messages, &c_id)["content"][0];
    assert_eq!(tool_use_block["type"], "tool_use");
    assert_eq!(tool_use_block["id"], "mock_tu_1");
    assert_eq!(tool_use_block["name"], "poc_echo", "the removed-tool name reads back verbatim");
    assert_eq!(tool_use_block["input"], json!({"code": "XXXX"}));

    let tool_result_block = &message_with_id(messages, &r_id)["content"][0];
    assert_eq!(tool_result_block["type"], "tool_result");
    assert_eq!(tool_result_block["tool_use_id"], "mock_tu_1");
    assert_eq!(
        tool_result_block["content"],
        "tool 'poc_echo' was requested but is not in the offered set (offered: query_sql)"
    );
    assert_eq!(tool_result_block["is_error"], true, "a not-offered tool is a failed result");
}
