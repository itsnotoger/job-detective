//! PoC Native Tool Call: the first native tool-calling vertical slice
//! (plan 0041) — root chat with a non-empty enabled tool set and the
//! `[MOCK_NATIVE_TOOL]` marker in the root user message exercises the
//! backend's native tool loop end-to-end over the public API.
//!
//! The mock provider's native branch (llm.rs) fires when the enabled set is
//! non-empty AND the FIRST user message carries the marker:
//! - first call (no tool results yet) → a single `tool_use` block
//!   (`id: "mock_tu_1"`, name = first enabled tool, input `{"text":"poc-echo-arg"}`);
//! - second call (the `poc_echo` tool echoes its `text` input verbatim) →
//!   the final text reply `poc final: echoed <tool result content>`.
//!
//! The persisted tool turn is a 4-node linear chain (roles stay
//! user/assistant; `content_type` discriminates the block kind):
//!
//!   $root_user (v1, text)
//!     "Check the weather in Paris. [MOCK_NATIVE_TOOL]"
//!     └── $root_tool_use_1 (v1, tool_use)
//!           {"type":"tool_use","id":"mock_tu_1","name":"poc_echo","input":{"text":"poc-echo-arg"}}
//!           └── $root_tool_result_1 (v1, tool_result)
//!                 {"type":"tool_result","tool_use_id":"mock_tu_1","content":"poc-echo-arg"}
//!                 └── $root_assistant (v1, text)
//!                     "poc final: echoed poc-echo-arg"
//!
//! The dense persisted bvcv is exactly the chain's non-leaf nodes
//! { $root_user: 1, $root_tool_use_1: 1, $root_tool_result_1: 1 }; the
//! assistant leaf carries no entry. The selected path is the full chain,
//! all variants 1: [1, 1, 1, 1].
//!
//! A fourth scenario exercises the REAL provider's mixed block shape (the
//! `[MOCK_NATIVE_TOOL_MIXED]` marker): Anthropic emits the assistant's
//! tool_use message as a MIXED array — an (often empty) text block
//! alongside the tool block. The transcript keystone pins it: the
//! assistant(tool_use) node persists BOTH blocks verbatim, in order — and
//! the turn still completes to the final text.
//!
//! The two silent controls prove the native branch is gated on BOTH the
//! enabled set and the marker: either one missing → the ordinary 2-node
//! text/text root pair, bvcv { $root_user: 1 }.

use std::collections::HashMap;

use serde_json::json;

use crate::testkit::{get_json_status, Forest, ForestAssert, ForestGrow, Tree, TreeSpec};

/// Find the GET-boundary message object for a UUID, or panic.
fn message_with_id<'a>(messages: &'a [serde_json::Value], id: &str) -> &'a serde_json::Value {
    messages
        .iter()
        .find(|m| m["id"] == id)
        .unwrap_or_else(|| panic!("message {id} not in GET response"))
}

/// Resolve a label to its UUID through the tree's label map, or panic.
fn node_id<'a>(tree: &'a Tree, label: &str) -> &'a str {
    tree.ctx
        .label_to_id
        .get(label)
        .map(String::as_str)
        .unwrap_or_else(|| panic!("label {label} not registered in tree"))
}

/// 1. The vertical slice: root chat with `poc_echo` enabled and the marker
///    in the root user text → the backend's native tool loop runs, and the
///    persisted chain is the full 4-node tool turn with the exact wire
///    payloads, the dense bvcv, and the selected path — all over the public
///    API, and stable across a re-fetch.
#[tokio::test]
async fn test_native_tool_call_vertical_slice() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("PoC Native Tool Call")
                .root_user("Check the weather in Paris. [MOCK_NATIVE_TOOL]")
                .root_assy("ignored — the mock decides")
                .root_tools(["poc_echo"]),
        )
        .await;

    let tree = forest.first_tree();

    // The tool turn is a 4-node linear chain with the exact content types.
    assert_eq!(tree.message_count(), 4, "the tool turn persists a 4-node chain");
    tree.assert_content_type("$root_user", "text")
        .assert_content_type("$root_tool_use_1", "tool_use")
        .assert_content_type("$root_tool_result_1", "tool_result")
        .assert_content_type("$root_assistant", "text");

    // Linear tail: each node is the sole child (variant 1) of its predecessor.
    tree.assert_parent("$root_tool_use_1", "$root_user")
        .assert_variant("$root_tool_use_1", 1)
        .assert_parent("$root_tool_result_1", "$root_tool_use_1")
        .assert_variant("$root_tool_result_1", 1)
        .assert_parent("$root_assistant", "$root_tool_result_1")
        .assert_variant("$root_assistant", 1);

    // The final reply is the mock's echo of the tool result's content.
    tree.assert_content_eq("$root_assistant", "poc final: echoed poc-echo-arg");

    // The tool payload lives in the content-block array — assert it through
    // the GET boundary (the same data the frontend renders).
    let conv_id = forest.first_conv_id();
    let (status, body_str) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    assert!(status.is_success(), "GET conversation returned {status}");
    let body: serde_json::Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let tool_use_block = &message_with_id(messages, node_id(tree, "$root_tool_use_1"))["content"][0];
    assert_eq!(tool_use_block["type"], "tool_use");
    assert_eq!(tool_use_block["id"], "mock_tu_1");
    assert_eq!(tool_use_block["name"], "poc_echo");
    assert_eq!(tool_use_block["input"], json!({"text": "poc-echo-arg"}));

    let tool_result_block = &message_with_id(messages, node_id(tree, "$root_tool_result_1"))["content"][0];
    assert_eq!(tool_result_block["type"], "tool_result");
    assert_eq!(tool_result_block["tool_use_id"], "mock_tu_1");
    assert_eq!(tool_result_block["content"], "poc-echo-arg");

    // Dense persisted bvcv: exactly the chain's non-leaf nodes, all =1.
    forest.assert_persisted_bvcv(&[
        ("$root_user", 1),
        ("$root_tool_use_1", 1),
        ("$root_tool_result_1", 1),
    ]);
    // The assistant leaf carries no bvcv entry.
    assert!(
        !tree.branch_viewed_child_variant.contains_key(node_id(tree, "$root_assistant")),
        "the assistant leaf must carry no bvcv entry"
    );

    // The selected path is the full chain, every node at variant 1.
    tree.assert_selected_path(&[1, 1, 1, 1]);

    // Persistence: a fresh re-fetch returns the identical chain — same node
    // count, content types, final reply, and dense bvcv key set.
    let refetch = Tree::from_api(&forest.client, &forest.base_url, &conv_id, tree.ctx.clone()).await;
    assert_eq!(refetch.message_count(), 4, "re-fetch should return the same 4 nodes");
    refetch.assert_content_type("$root_user", "text")
        .assert_content_type("$root_tool_use_1", "tool_use")
        .assert_content_type("$root_tool_result_1", "tool_result")
        .assert_content_type("$root_assistant", "text");
    refetch.assert_content_eq("$root_assistant", "poc final: echoed poc-echo-arg");
    let expected_bvcv: HashMap<String, i64> = ["$root_user", "$root_tool_use_1", "$root_tool_result_1"]
        .iter()
        .map(|l| (tree.ctx.label_to_id[*l].clone(), 1))
        .collect();
    assert_eq!(
        refetch.branch_viewed_child_variant, expected_bvcv,
        "re-fetch bvcv key set must match the persisted dense map"
    );
}

/// 2. Silent control: tools enabled but NO marker in the root user text →
///    the native branch does not fire; the root chat stays the ordinary
///    2-node text/text pair.
#[tokio::test]
async fn test_tools_without_marker_stays_silent() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("PoC Tool Silent - No Marker")
                .root_user("Check the weather in Paris.")
                .root_assy("ignored — the mock decides")
                .root_tools(["poc_echo"]),
        )
        .await;

    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 2, "no tool turn: exactly the user + assistant pair");
    tree.assert_content_type("$root_user", "text")
        .assert_content_type("$root_assistant", "text");
    tree.assert_parent("$root_assistant", "$root_user")
        .assert_variant("$root_assistant", 1);
    forest.assert_persisted_bvcv(&[("$root_user", 1)]);
    tree.assert_selected_path(&[1, 1]);
}

/// 3. Silent control: marker in the root user text but NO enabled tools
///    (the default empty list, still sent dense in) → the native branch does
///    not fire; the root chat stays the ordinary 2-node text/text pair.
#[tokio::test]
async fn test_marker_without_tools_stays_silent() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("PoC Tool Silent - No Tools")
                .root_user("Check the weather in Paris. [MOCK_NATIVE_TOOL]")
                .root_assy("ignored — the mock decides"),
        )
        .await;

    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 2, "no tool turn: exactly the user + assistant pair");
    tree.assert_content_type("$root_user", "text")
        .assert_content_type("$root_assistant", "text");
    tree.assert_parent("$root_assistant", "$root_user")
        .assert_variant("$root_assistant", 1);
    forest.assert_persisted_bvcv(&[("$root_user", 1)]);
    tree.assert_selected_path(&[1, 1]);
}

/// 4. Mixed block shape (the real-provider form): `[MOCK_NATIVE_TOOL_MIXED]`
///    makes the mock emit the assistant's tool_use message with a text block
///    alongside the tool block (an empty preamble, like Anthropic's). The
///    transcript keystone pins the shape: the persisted assistant(tool_use)
///    node carries BOTH blocks verbatim, in order, under content_type
///    tool_use — and the turn still completes to the final text.
#[tokio::test]
async fn test_native_tool_call_mixed_blocks() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("PoC Tool Mixed Blocks")
                .root_user("Check the weather in Paris. [MOCK_NATIVE_TOOL_MIXED]")
                .root_assy("ignored — the mock decides")
                .root_tools(["poc_echo"]),
        )
        .await;

    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 4, "the mixed tool turn persists a 4-node chain");
    tree.assert_content_type("$root_user", "text")
        .assert_content_type("$root_tool_use_1", "tool_use")
        .assert_content_type("$root_tool_result_1", "tool_result")
        .assert_content_type("$root_assistant", "text");
    tree.assert_content_eq("$root_assistant", "poc final: echoed poc-echo-arg");

    // The assistant(tool_use) node's content array is the provider
    // transcript VERBATIM through the GET boundary: the empty text preamble
    // AND the tool block, in order.
    let conv_id = forest.first_conv_id();
    let (status, body_str) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    assert!(status.is_success(), "GET conversation returned {status}");
    let body: serde_json::Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let tool_use_content = &message_with_id(messages, node_id(tree, "$root_tool_use_1"))["content"];
    assert_eq!(
        tool_use_content,
        &json!([
            { "type": "text", "text": "" },
            {
                "type": "tool_use",
                "id": "mock_tu_1",
                "name": "poc_echo",
                "input": { "text": "poc-echo-arg" }
            }
        ]),
        "the tool_use node persists the mixed block array verbatim"
    );
}
