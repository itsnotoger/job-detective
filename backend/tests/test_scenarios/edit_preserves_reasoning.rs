//! Edit preserves Reasoning (plan 0071, F1): editing an assistant message's
//! visible text through the PUBLIC API (PUT /conversations/:id/messages/:id —
//! the exact call the frontend's edit flow issues) rebuilds the Text block but
//! must CARRY OVER any persisted Reasoning blocks — including the Anthropic
//! `signature`, which is non-recoverable once dropped (a text edit must not
//! silently destroy it).
//!
//! The Reasoning blocks are produced by the established mock mechanisms
//! (see reasoning_persistence.rs for the full pinning):
//! - `[MOCK_REASONING] [MOCK_ANTHROPIC]` — the REAL Anthropic-dialect round
//!   trip persists a SIGNED Reasoning block (`signature: "mock-sig-1"`)
//!   FIRST, alongside the Text block.
//! - `[MOCK_REASONING]` (OpenAI/LM Studio dialect) — an UNSIGNED Reasoning
//!   block (`signature: null`) FIRST, alongside the Text block.
//!
//! The assertions read the GET boundary — the same decoded content array the
//! frontend renders — so they pin what a user actually sees after an edit,
//! not internal tree state.

use reqwest::StatusCode;
use serde_json::json;

use crate::testkit::mock;
use crate::testkit::{asserts, get_json_status, Forest, ForestGrow, Tree, TreeSpec};

/// Find the GET-boundary message object for a UUID, or panic.
fn message_with_id<'a>(messages: &'a [serde_json::Value], id: &str) -> &'a serde_json::Value {
    messages.iter().find(|m| m["id"] == id).unwrap_or_else(|| panic!("message {id} not in GET response"))
}

/// Resolve a label to its UUID through the tree's label map, or panic.
fn node_id<'a>(tree: &'a Tree, label: &str) -> &'a str {
    tree.ctx
        .label_to_id
        .get(label)
        .map(String::as_str)
        .unwrap_or_else(|| panic!("label {label} not registered in tree"))
}

/// F1 (signed): a reasoned assistant turn (the Anthropic dialect carries the
/// provider signature `mock-sig-1`) is edited through the public edit
/// endpoint; the signed Reasoning block SURVIVES the edit verbatim — FIRST,
/// signature included — alongside the rebuilt Text block.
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

    // The edit persisted: the A node is still a text node, and the plain-text
    // view (Text blocks only) is the NEW text — the Reasoning block is
    // invisible to it.
    tree.assert_content_type("$root_assistant", "text");
    tree.assert_content_eq("$root_assistant", "edited visible text");

    // GET boundary: the signed Reasoning block is carried over verbatim,
    // FIRST, with the rebuilt Text block — the non-recoverable signature
    // included.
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

/// F1 (unsigned): the OpenAI-dialect Reasoning block (`signature: null`)
/// survives an assistant edit the same way.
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
