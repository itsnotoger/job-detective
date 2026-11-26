//! Reasoning block persistence + re-feed (plan 0052), pinned over the PUBLIC
//! API. Covers both the OpenAI/LM Studio path (inc 1) and the
//! Anthropic-dialect path (inc 3).
//!
//! ── OpenAI/LM Studio path (inc 1) ─────────────────────────────────
//! The `[MOCK_REASONING]` marker (an orthogonal modifier on the FIRST user
//! message — see the mock doc in llm.rs, not a precedence level) makes the
//! mock provider prepend a deterministic Reasoning block to its replies, so
//! these tests pin:
//!
//!   1. PERSISTED: a turn's final A node carries the Reasoning block
//!      VERBATIM in its GET-boundary content array, FIRST, alongside the
//!      Text block — and the node's role stays `assistant` (kind derived).
//!   2. RE-FED: a follow-up chat's LLM input carries the prior turn's
//!      Reasoning block — proven by the `[MOCK_SHAPE]` echo reporting the
//!      prior A as `A:r+t` (not `A:t`). The shape echo is a pure function of
//!      the LLM input, so `r` appearing there can only mean the re-fed block
//!      reached the next call.
//!   3. TOGGLE-AGNOSTIC: with `generate_reasoning: false` the A node STILL
//!      carries the Reasoning block and the follow-up STILL re-feeds it —
//!      the toggle only governs GENERATION (the `reasoning_effort` knob),
//!      which the mock ignores. The knob's wire value is NOT asserted: under
//!      the OPENAI dialect the mock returns before the wire body is built, so
//!      it is untestable under the mock — and faking it would be a lie.
//!   4. C NODE: in a native tool turn the C node (the assistant's tool-call
//!      turn) persists its Reasoning block too, stable across a re-fetch, and
//!      RE-FEEDS it — the follow-up's `[MOCK_SHAPE]` echo reports the C node
//!      as `C:r+tu` (not `C:tu`), proving the persisted block reached the
//!      next call's history (the follow-up re-enables the tool set so the
//!      prior C/R stay in the input — see the shaping probe in
//!      poc_native_tool_call.rs).
//!
//! ── Anthropic-dialect path (inc 3) ─────────────────────────────────
//! The `[MOCK_ANTHROPIC]` marker (a precedence level in the mock — see the
//! mock doc in llm.rs) drives the REAL Anthropic-dialect round trip: the
//! REAL body is built by `anthropic_body` (the exact wire bytes the
//! `AnthropicCompatible` arm sends), a PURE fake endpoint
//! (`mock_anthropic_endpoint`) decides the response from that wire body, and
//! the REAL `parse_anthropic_response` consumes it. The reply is an echo of
//! the WIRE body — `anthropic: K:<knob> <letter>:<kinds> …` where `K:` is the
//! wire thinking knob, `<letter>` is the wire role (system→S, any tool_use→C,
//! any tool_result→R, assistant→A, user→U) and `<kinds>` lists the wire block
//! types in order (thinking→`r(sig=…)`, text→`t`, tool_use→`tu`,
//! tool_result→`tr`). Each token is a pure function of the wire bytes, so it
//! proves those bytes:
//!   5. ROUND TRIP: `[MOCK_REASONING] [MOCK_ANTHROPIC]` persists a
//!      `Reasoning` block WITH the provider signature (`mock-sig-1`) FIRST in
//!      the final A's content array, and a marker-less follow-up's echo
//!      reports the prior A as `A:r(sig=mock-sig-1)+t` — the signature
//!      round-trips on the wire (the marker rides the wire via the root user
//!      message, so the follow-up stays in the dialect with the knob still on).
//!   6. KNOB OFF: `generate_reasoning: false` → the wire knob is `K:disabled`
//!      and the knob GATES GENERATION — the fake endpoint emits NO thinking
//!      block, so the final A's content array has NO Reasoning block. This is
//!      what makes the Anthropic knob's wire value testable, in contrast to
//!      the OpenAI-dialect knob in item 3.
//!   7. REDACTED SKIPPED: `[MOCK_REDACTED]` (orthogonal, rides the wire) makes
//!      the fake endpoint emit a `redacted_thinking` block between the
//!      thinking and text blocks; the REAL parser SKIPS it — the final A's
//!      content array is `[Reasoning, Text]` with no redacted block persisted
//!      (opaque by design; a placeholder would be fake data — plan 0052 Q4).
//!
//! The plain-text view (what the testkit stores and `assert_content_eq`
//! compares) concatenates Text blocks only — a leading Reasoning block is
//! invisible to it, so the Text assertions below hold unchanged.

use reqwest::StatusCode;
use serde_json::json;

use crate::testkit::mock;
use crate::testkit::{asserts, get_json_status, ChatOp, Forest, ForestAssert, ForestGrow, Tree, TreeSpec};

/// The mock's deterministic Reasoning block as it appears in a GET-boundary
/// content array (plan 0052): fixed trace text, `signature` null (the OpenAI
/// path carries no provider signature).
fn reasoning_block() -> serde_json::Value {
    json!({ "type": "reasoning", "text": "mock reasoning trace", "signature": null })
}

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

/// 1. Persistence + re-feed: a chat whose root user message carries
///    `[MOCK_REASONING]` (the toggle ABSENT → the documented default `true`)
///    persists the Reasoning block in the final A node's content array, and
///    a follow-up chat RE-FEEDS it — the `[MOCK_SHAPE]` echo reports the
///    prior A as `A:r+t`, not `A:t`.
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

    // The final A node is still a text node: the block kind is derived from
    // the role (assistant → text), and a Text block is present.
    tree.assert_content_type("$root_assistant", "text");

    // The plain-text view is the Text block's text alone — the leading
    // Reasoning block is invisible to it.
    tree.assert_content_eq(
        "$root_assistant",
        "mock llm response for user message: Explain why the sky is blue. [MOCK_REASONING]",
    );

    // The GET-boundary content array carries the Reasoning block FIRST,
    // verbatim, alongside the Text block.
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

    // RE-FEED: the follow-up's LLM input carried the prior A's Reasoning
    // block — the shape echo reports it as `A:r+t` (not `A:t`).
    forest.assert_reply_eq("$shape", "shape: S:t U:t A:r+t U:t");
}

/// 2. Toggle-agnostic: the SAME chat with `generate_reasoning: false` sent
///    explicitly. The A node STILL carries the Reasoning block and the
///    follow-up STILL re-feeds it — the toggle only governs GENERATION (the
///    `reasoning_effort` knob), which the mock ignores. The knob's wire value
///    is deliberately NOT asserted (untestable under the mock — see module
///    doc); asserting it would require faking the wire body.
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

    // The A node is still a text node, with the Text block's text alone in
    // the plain-text view.
    tree.assert_content_type("$root_assistant", "text");
    tree.assert_content_eq(
        "$root_assistant",
        "mock llm response for user message: Explain why the sky is blue. [MOCK_REASONING]",
    );

    // The Reasoning block is STILL persisted, first, in the content array.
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

    // STILL re-fed: the follow-up's shape echo reports the prior A as
    // `A:r+t` — persistence and re-feed do not depend on the toggle.
    forest.assert_reply_eq("$shape_off", "shape: S:t U:t A:r+t U:t");
}

/// 3. C node round trip: a native tool turn whose root user message carries
///    BOTH `[MOCK_REASONING]` and `[MOCK_NATIVE_TOOL]` (with `query_sql`
///    enabled). The C node (the assistant's tool-call turn) persists its
///    Reasoning block FIRST, then the ToolUse block; the final A node
///    persists its Reasoning block FIRST, then the Text block. Both are
///    stable across a re-fetch (the blocks are persisted, not synthesized on
///    read). A `[MOCK_SHAPE]` follow-up (tool set re-enabled so the prior
///    C/R stay in the LLM input) then proves the C node's Reasoning block is
///    RE-FED: the echo reports the C node as `C:r+tu`, not `C:tu`.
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

    // The tool turn is a 4-node linear chain U -> C -> R -> A; the
    // `[MOCK_SHAPE]` follow-up appends a U -> A pair, so the tree is 6 nodes.
    assert_eq!(tree.message_count(), 6, "the tool turn (4) plus the shape-probe follow-up (2) persist a 6-node chain");
    tree.assert_content_type("$root_tool_use_1", "tool_use").assert_content_type("$root_assistant", "text");
    // The C node's plain-text view is empty (no Text block) — the Reasoning
    // block is invisible to it, as is the ToolUse block.
    tree.assert_content_eq("$root_tool_use_1", "");

    // First fetch: the C node's content array carries the Reasoning block
    // FIRST, then the ToolUse block — verbatim.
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

    // Re-fetch stability: a fresh GET returns the identical C- and A-node
    // content arrays (the Reasoning blocks are persisted, not synthesized).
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

    // RE-FEED: the follow-up's `[MOCK_SHAPE]` echo is a pure function of the
    // LLM input — it reports the C node as `C:r+tu` (Reasoning + ToolUse),
    // not `C:tu`. The `r` can only appear there if the C node's persisted
    // Reasoning block flowed back into the next request's history. The
    // follow-up re-enables the tool set so the prior C/R stay in the input
    // (with it disabled the backend prunes them — see the shaping probe in
    // poc_native_tool_call.rs); the shape gate wins over the native-tool
    // gate, so the reply itself is a plain text turn.
    forest.assert_reply_eq("$shape_c", "shape: S:t U:t C:r+tu R:tr A:r+t U:t");
}

/// 5. Anthropic-dialect round trip: a chat whose root user message carries
///    `[MOCK_REASONING] [MOCK_ANTHROPIC]` (the toggle ABSENT → the documented
///    default `true`) drives the REAL Anthropic-dialect round trip (real body
///    construction → pure fake endpoint → real parser). The final A node
///    persists the Reasoning block FIRST, WITH the provider signature
///    (`mock-sig-1`), alongside the Text block. A marker-less follow-up stays
///    in the dialect (the marker rides the wire via the root user message) and
///    its echo reports the prior A as `A:r(sig=mock-sig-1)+t` — the signature
///    round-trips on the wire.
///
///    Echo derivation (root): the LLM input is [System(text), User(text)] —
///    the wire body is two messages, each a single `text` block, so the
///    endpoint echoes `S:t U:t`; the knob is `enabled` (toggle absent →
///    default `true`), so the reply is `anthropic: K:enabled S:t U:t`. The
///    `[MOCK_REASONING]` marker (scanned in the wire user text) makes the
///    endpoint emit a thinking block (signature `mock-sig-1`) before the text
///    block, which the parser persists as a `Reasoning` block FIRST.
///
///    Echo derivation (follow-up): the LLM input is [System, User(root),
///    Assistant(root A), User("what now?")]. The root A is re-fed as a wire
///    assistant message whose blocks are a `thinking` block (signature
///    `mock-sig-1`, round-tripped verbatim) then a `text` block — so its
///    token is `A:r(sig=mock-sig-1)+t`. The reply is
///    `anthropic: K:enabled S:t U:t A:r(sig=mock-sig-1)+t U:t`.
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

    // The final A node is still a text node: a Text block is present.
    tree.assert_content_type("$root_assistant", "text");
    // The plain-text view is the Text block's text alone — the leading
    // Reasoning block is invisible to it.
    tree.assert_content_eq("$root_assistant", "anthropic: K:enabled S:t U:t");

    // The GET-boundary content array carries the Reasoning block FIRST, WITH
    // the provider signature, alongside the Text block.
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

    // SIGNATURE ROUND TRIP: the follow-up's echo (a pure function of the LLM
    // input) reports the prior A as `A:r(sig=mock-sig-1)+t` — the persisted
    // signature flowed back into the next request's wire body verbatim.
    forest.assert_reply_eq("$anthro_follow", "anthropic: K:enabled S:t U:t A:r(sig=mock-sig-1)+t U:t");
}

/// 6. Anthropic-dialect knob off: the SAME chat with `generate_reasoning:
///    false` sent explicitly. The wire thinking knob is `K:disabled`, and the
///    knob GATES GENERATION — the fake endpoint emits NO thinking block, so
///    the final A's content array has NO Reasoning block. This is what makes
///    the Anthropic knob's wire value testable (the OpenAI-dialect knob, in
///    contrast, is untestable under the mock — see the module doc).
///
///    Echo derivation: the LLM input is [System(text), User(text)] → `S:t
///    U:t`; the knob is `disabled`, so the reply is
///    `anthropic: K:disabled S:t U:t`. `[MOCK_REASONING]` is present but the
///    knob is off, so no thinking block is emitted — the content array is
///    text-only.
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

    // The A node is a text node; the plain-text view is the Text block alone.
    tree.assert_content_type("$root_assistant", "text");
    forest.assert_reply_eq("$root_assistant", "anthropic: K:disabled S:t U:t");

    // The knob gated generation: NO Reasoning block in the content array.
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

/// 7. Anthropic-dialect redacted skipped: a chat whose root user message
///    carries `[MOCK_REASONING] [MOCK_ANTHROPIC] [MOCK_REDACTED]`. The
///    `[MOCK_REDACTED]` marker (orthogonal, rides the wire) makes the fake
///    endpoint emit a `redacted_thinking` block BETWEEN the thinking and text
///    blocks; the REAL parser SKIPS it — the final A's content array is
///    `[Reasoning, Text]` with no redacted block persisted (opaque by design;
///    a placeholder would be fake data — plan 0052 Q4).
///
///    Echo derivation: the redacted marker does not change the input tokens,
///    so the reply is the same as item 5's root: `anthropic: K:enabled S:t U:t`.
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

    // The A node is a text node; the plain-text view is the Text block alone.
    tree.assert_content_type("$root_assistant", "text");
    forest.assert_reply_eq("$root_assistant", "anthropic: K:enabled S:t U:t");

    // The redacted block is NOT persisted: the content array is
    // [Reasoning, Text] only.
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
