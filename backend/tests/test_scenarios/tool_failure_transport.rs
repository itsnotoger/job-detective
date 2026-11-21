//! Tool failure transport (plan 0069): a tool-execution error — or a tool_use
//! whose name is not in the offered set — no longer aborts the run. Instead the
//! error's raw `Display` text becomes a FAILED `tool_result`
//! (`is_error: true`) and the loop CONTINUES, so the model can react to the
//! failure and correct it. Pre-0069 either case returned an `Err` out of
//! `run_tool_loop` and the whole request wrote zero rows ("divergence E") —
//! these scenarios pin the new behavior end to end over the public API.
//!
//! The `query_sql` tool (plan 0046) rejects non-SELECT input via
//! `validate_query`: a write query yields an `AppError::ValidationError`
//! whose `Display` text is the safety message (the failure a real model
//! would read and react to). The mock providers below are pure functions of
//! the input messages (see the mock doc in llm.rs):
//!
//! - `[MOCK_NATIVE_TOOL: <query>]` (OpenAI dialect): the round-1 `query` is
//!   parametric — the TEST picks the input the model emits. A write query is
//!   rejected by `validate_query`, so `query_sql` runs a bad input and fails.
//! - `[MOCK_HALLUCINATED_TOOL]` (OpenAI dialect): a `tool_use` for a name NOT
//!   in the offered set (`poc_echo` — the deliberate "tool that no longer
//!   exists" fixture, removed from the registry in plan 0069). The guard
//!   transports a failed tool_result naming the offered set.
//! - `[MOCK_SHAPE]`: the echo probe — the shape echo gives a distinct token
//!   (`tr!`) for a failed tool_result (`is_error: true`) versus a success
//!   (`tr`). (The Anthropic `is_error`-always-explicit wire property is NOT
//!   exercised here — no scenario in this file runs the Anthropic dialect; it
//!   is pinned by a byte-exact unit test on `anthropic_body` in llm.rs.)
//!
//! The two scenarios (see the plan's "Tests" section):
//!
//! 1. Simple failure — a test-specified bad input (a write query) produces a
//!    failed tool_result, the run still ends in a final text (no abort), and
//!    the shape echo distinguishes the failed result in the R slot.
//! 2. Hallucinated / not-offered tool — the guard transports a failed
//!    tool_result naming the offered set; the removed-tool name reads back
//!    intact through the GET boundary.

use reqwest::StatusCode;
use serde_json::json;

use crate::testkit::mock;
use crate::testkit::{asserts, get_json_status, ChatOp, Forest, ForestGrow, TreeSpec};

/// Find the GET-boundary message object for a UUID, or panic (the same data
/// the frontend renders — the tool payload and the failed-result flag are
/// asserted here, not through the tree's internal state).
fn message_with_id<'a>(messages: &'a [serde_json::Value], id: &str) -> &'a serde_json::Value {
    messages.iter().find(|m| m["id"] == id).unwrap_or_else(|| panic!("message {id} not in GET response"))
}

/// `query_sql`'s exact rejection message for a non-SELECT input —
/// `AppError::ValidationError`'s `Display` prepends "Validation error: " to
/// the raw message. Pinned here so an edit to the message (the contract a
/// real model reads to react to the failure) is caught.
const WRITE_REJECTED_ERROR: &str = "Validation error: Only SELECT statements are allowed for safety.";

/// The write query the test-specified `[MOCK_NATIVE_TOOL: <query>]` marker
/// carries: rejected by `validate_query` (not a SELECT), so `query_sql` runs
/// a bad input and fails.
const WRITE_QUERY: &str = "DELETE FROM applications WHERE id = 'x'";

/// 1. Simple failure (OpenAI dialect). The `[MOCK_NATIVE_TOOL: <query>]`
///    marker carries a WRITE query, so the `query_sql` tool runs a bad input
///    and fails (`validate_query` rejects non-SELECT). The failure is
///    TRANSPORTED as a failed tool_result
///    (`is_error: true`, content = the validation message) and the run
///    STILL ends in a final text (pre-0069 this aborted with zero rows — the
///    key behavior). The follow-up `[MOCK_SHAPE]` echo shows the failure token
///    (`tr!`) in the R slot, proving the failed content reached the next LLM
///    call.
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
                // The follow-up probes the shape of the LLM input the prior
                // failed turn left behind. Tools stay ENABLED so the prior
                // C/R are kept in the input (the shape echo reflects the run).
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

    // The root run is the full tool turn U -> C -> R -> A: the failed result
    // did NOT abort the run — the final A node exists (pre-0069 zero rows).
    assert_eq!(tree.message_count(), 6, "U -> C -> R -> A, plus the follow-up pair");
    tree.assert_role("$root_user", "user")
        .assert_role("$root_tool_use_1", "tool_use")
        .assert_role("$root_tool_result_1", "tool_result")
        .assert_role("$root_assistant", "assistant");

    // The run ends in a final text (no abort): the A node is a text node whose
    // content echoes the FAILED result's error text (the mock's final template
    // is "poc final: <last tool result content>").
    tree.assert_content_type("$root_assistant", "text");
    tree.assert_content_eq("$root_assistant", &format!("poc final: {WRITE_REJECTED_ERROR}"));

    // The failed tool_result via the GET boundary (the same data the frontend
    // renders): `is_error: true` and content = the exact validation message.
    let (status, body_str) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    asserts::status(status, StatusCode::OK);
    let body: serde_json::Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let c_id = tree.ctx.require_id("$root_tool_use_1");
    let r_id = tree.ctx.require_id("$root_tool_result_1");

    // The C node carries the test-specified bad input `{"query": <write query>}`.
    let tool_use_block = &message_with_id(messages, &c_id)["content"][0];
    assert_eq!(tool_use_block["type"], "tool_use");
    assert_eq!(tool_use_block["id"], "mock_tu_1");
    assert_eq!(tool_use_block["name"], "query_sql");
    assert_eq!(tool_use_block["input"], json!({"query": WRITE_QUERY}));

    // The R node is the FAILED result: `is_error: true`, validation message content.
    let tool_result_block = &message_with_id(messages, &r_id)["content"][0];
    assert_eq!(tool_result_block["type"], "tool_result");
    assert_eq!(tool_result_block["tool_use_id"], "mock_tu_1");
    assert_eq!(tool_result_block["content"], WRITE_REJECTED_ERROR);
    assert_eq!(tool_result_block["is_error"], true, "a failed tool result carries is_error: true");

    // The shape echo distinguishes the failed result (`tr!`) in the R slot —
    // proof the failed content reached the next LLM call.
    tree.assert_content_eq("$shape_fail", "shape: S:t U:t C:tu R:tr! A:t U:t");
}

/// 3. Hallucinated / not-offered tool name (the removed-tool read-back).
///    `[MOCK_HALLUCINATED_TOOL]` emits a `tool_use` for `poc_echo` — a name NOT
///    in the offered set (and one no longer in the registry after plan 0069).
///    The enforcement guard transports a FAILED tool_result naming the offered
///    set (no abort), the run ends in a final text, and the `tool_use` node
///    reads back with `name: "poc_echo"` intact through the GET boundary — a
///    tool that no longer exists, served verbatim.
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

    // The run is U -> C -> R -> A: the not-offered tool_use did NOT abort the
    // run — the failed result is transported and the final A exists.
    assert_eq!(tree.message_count(), 4, "U -> C -> R -> A");
    tree.assert_role("$root_user", "user")
        .assert_role("$root_tool_use_1", "tool_use")
        .assert_role("$root_tool_result_1", "tool_result")
        .assert_role("$root_assistant", "assistant");

    // The run ends in a final text (no correction / second round — the mock
    // emits a final text once a tool_result is present).
    tree.assert_content_type("$root_assistant", "text");
    tree.assert_content_eq("$root_assistant", "mock hallucinated tool: run ended (no correction)");

    // The payload via the GET boundary.
    let (status, body_str) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    asserts::status(status, StatusCode::OK);
    let body: serde_json::Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let c_id = tree.ctx.require_id("$root_tool_use_1");
    let r_id = tree.ctx.require_id("$root_tool_result_1");

    // The C node reads back with the removed tool name INTACT (the registry no
    // longer knows `poc_echo`, but the read path is name-opaque).
    let tool_use_block = &message_with_id(messages, &c_id)["content"][0];
    assert_eq!(tool_use_block["type"], "tool_use");
    assert_eq!(tool_use_block["id"], "mock_tu_1");
    assert_eq!(tool_use_block["name"], "poc_echo", "the removed-tool name reads back verbatim");
    assert_eq!(tool_use_block["input"], json!({"code": "XXXX"}));

    // The R node is the FAILED result the guard transported: content names the
    // offered set, `is_error: true`.
    let tool_result_block = &message_with_id(messages, &r_id)["content"][0];
    assert_eq!(tool_result_block["type"], "tool_result");
    assert_eq!(tool_result_block["tool_use_id"], "mock_tu_1");
    assert_eq!(
        tool_result_block["content"],
        "tool 'poc_echo' was requested but is not in the offered set (offered: query_sql)"
    );
    assert_eq!(tool_result_block["is_error"], true, "a not-offered tool is a failed result");
}
