//! Tool failure transport (plan 0069): a tool-execution error — or a tool_use
//! whose name is not in the offered set — no longer aborts the run. Instead the
//! error's raw `Display` text becomes a FAILED `tool_result`
//! (`is_error: true`) and the loop CONTINUES, so the model can react to the
//! failure and correct it. Pre-0069 either case returned an `Err` out of
//! `run_tool_loop` and the whole request wrote zero rows ("divergence E") —
//! these scenarios pin the new behavior end to end over the public API.
//!
//! The `puzzle` tool (plan 0069) is failure-prone by design: a wrong `code`
//! yields an `AppError` whose `Display` text names how many positions are
//! wrong and, per wrong position, the expected character (the hint a model
//! reads to correct itself). The mock providers below are pure functions of
//! the input messages (see the mock doc in llm.rs):
//!
//! - `[MOCK_NATIVE_TOOL: XXXX]` (OpenAI dialect): the round-1 `code` is
//!   parametric — the TEST picks the input the model emits. `XXXX` is wrong
//!   (all four positions), so the puzzle runs a bad input and fails.
//! - `[MOCK_PUZZLE]` (OpenAI dialect): the failure→correction solver — the
//!   mock-as-model reads the puzzle's error hints (`pos i expected 'c'`) and
//!   corrects itself on round 2.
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
//! The three scenarios (see the plan's "Tests" section):
//!
//! 1. Simple failure — a test-specified wrong input produces a failed
//!    tool_result, the run still ends in a final text (no abort), and the
//!    shape echo distinguishes the failed result in the R slot.
//! 2. Puzzle failure→correction — the mock reads the hints, corrects the
//!    code on round 2, and the run completes; the shape echo shows the
//!    failed-then-success result pair.
//! 3. Hallucinated / not-offered tool — the guard transports a failed
//!    tool_result naming the offered set; the removed-tool name reads back
//!    intact through the GET boundary.

use serde_json::json;

use crate::testkit::{get_json_status, ChatOp, Forest, ForestGrow, TreeSpec};

/// Find the GET-boundary message object for a UUID, or panic (the same data
/// the frontend renders — the tool payload and the failed-result flag are
/// asserted here, not through the tree's internal state).
fn message_with_id<'a>(messages: &'a [serde_json::Value], id: &str) -> &'a serde_json::Value {
    messages
        .iter()
        .find(|m| m["id"] == id)
        .unwrap_or_else(|| panic!("message {id} not in GET response"))
}

/// The puzzle's exact error template for `code = "XXXX"` (all four positions
/// wrong) — `AppError::InternalError`'s `Display` prepends "Internal error: "
/// to the raw tool detail. Pinned here so an edit to the template (the
/// contract the mock parser and a real model both rely on) is caught.
const XXXX_ERROR: &str = "Internal error: puzzle: 4 of 4 positions wrong: \
    pos 0 expected 'P' (got 'X'), pos 1 expected '0' (got 'X'), \
    pos 2 expected 'C' (got 'X'), pos 3 expected '9' (got 'X')";

/// 1. Simple failure (OpenAI dialect). The `[MOCK_NATIVE_TOOL: XXXX]` marker
///    carries a WRONG round-1 code, so the `puzzle` tool runs a bad input and
///    fails. The failure is TRANSPORTED as a failed tool_result
///    (`is_error: true`, content = the puzzle's error template) and the run
///    STILL ends in a final text (pre-0069 this aborted with zero rows — the
///    key behavior). The follow-up `[MOCK_SHAPE]` echo shows the failure token
///    (`tr!`) in the R slot, proving the failed content reached the next LLM
///    call.
#[tokio::test]
async fn simple_failure_transports_failed_result_and_completes() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Tool Failure - Simple Failure")
                .root_user("Check the weather in Paris. [MOCK_NATIVE_TOOL: XXXX]")
                .root_assy("ignored — the mock decides")
                .root_tools(["puzzle"])
                // The follow-up probes the shape of the LLM input the prior
                // failed turn left behind. Tools stay ENABLED so the prior
                // C/R are kept in the input (the shape echo reflects the run).
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: "what now? [MOCK_SHAPE]",
                    user: "",
                    assy: "$shape_fail",
                    tools: vec!["puzzle".to_string()],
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
    tree.assert_content_eq("$root_assistant", &format!("poc final: {XXXX_ERROR}"));

    // The failed tool_result via the GET boundary (the same data the frontend
    // renders): `is_error: true` and content = the exact puzzle error template.
    let (status, body_str) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    assert!(status.is_success(), "GET conversation returned {status}");
    let body: serde_json::Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let c_id = tree.ctx.require_id("$root_tool_use_1");
    let r_id = tree.ctx.require_id("$root_tool_result_1");

    // The C node carries the test-specified wrong input `{"code": "XXXX"}`.
    let tool_use_block = &message_with_id(messages, &c_id)["content"][0];
    assert_eq!(tool_use_block["type"], "tool_use");
    assert_eq!(tool_use_block["id"], "mock_tu_1");
    assert_eq!(tool_use_block["name"], "puzzle");
    assert_eq!(tool_use_block["input"], json!({"code": "XXXX"}));

    // The R node is the FAILED result: `is_error: true`, error template content.
    let tool_result_block = &message_with_id(messages, &r_id)["content"][0];
    assert_eq!(tool_result_block["type"], "tool_result");
    assert_eq!(tool_result_block["tool_use_id"], "mock_tu_1");
    assert_eq!(tool_result_block["content"], XXXX_ERROR);
    assert_eq!(tool_result_block["is_error"], true, "a failed tool result carries is_error: true");

    // The shape echo distinguishes the failed result (`tr!`) in the R slot —
    // proof the failed content reached the next LLM call.
    tree.assert_content_eq("$shape_fail", "shape: S:t U:t C:tu R:tr! A:t U:t");
}

/// 2. Puzzle failure→correction (OpenAI dialect). The `[MOCK_PUZZLE]` marker
///    drives the failure→correction solver: round 1 emits a deliberately wrong
///    code (`XXXX`), the puzzle fails with the all-four-positions template, the
///    mock-as-model reads the `pos i expected 'c'` hints and corrects the code
///    on round 2 (`P0C9`), which succeeds. The run shape is
///    `C:tu R:tr! C:tu R:tr A:t` (error token on the first R). The final A text
///    is the mock's success line.
#[tokio::test]
async fn puzzle_failure_then_correction_completes() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Tool Failure - Puzzle Correction")
                .root_user("Open the lock. [MOCK_PUZZLE]")
                .root_assy("ignored — the mock decides")
                .root_tools(["puzzle"])
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: "what now? [MOCK_SHAPE]",
                    user: "",
                    assy: "$shape_puzzle",
                    tools: vec!["puzzle".to_string()],
                }),
        )
        .await;

    let tree = forest.first_tree();
    let conv_id = forest.first_conv_id();

    // The root run is the 6-node tool turn U -> C1 -> R1 -> C2 -> R2 -> A.
    assert_eq!(
        tree.message_count(),
        8,
        "U -> C1 -> R1 -> C2 -> R2 -> A, plus the follow-up pair"
    );
    tree.assert_role("$root_user", "user")
        .assert_role("$root_tool_use_1", "tool_use")
        .assert_role("$root_tool_result_1", "tool_result")
        .assert_role("$root_tool_use_2", "tool_use")
        .assert_role("$root_tool_result_2", "tool_result")
        .assert_role("$root_assistant", "assistant");

    // The run completes: the final A is the mock's success line.
    tree.assert_content_type("$root_assistant", "text");
    tree.assert_content_eq("$root_assistant", "lock open (mock solved it)");

    // The shape echo proves the full run shape AND that the failed content
    // (R1: tr!) reached the next LLM call: C:tu R:tr! C:tu R:tr A:t.
    tree.assert_content_eq(
        "$shape_puzzle",
        "shape: S:t U:t C:tu R:tr! C:tu R:tr A:t U:t",
    );

    // The per-block payload via the GET boundary.
    let (status, body_str) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    assert!(status.is_success(), "GET conversation returned {status}");
    let body: serde_json::Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    // Round 1: the mock's deliberately-wrong guess.
    let c1 = &message_with_id(messages, &tree.ctx.require_id("$root_tool_use_1"))["content"][0];
    assert_eq!(c1["type"], "tool_use");
    assert_eq!(c1["id"], "mock_tu_1");
    assert_eq!(c1["input"], json!({"code": "XXXX"}), "round 1 is a deliberately wrong code");

    // Round 1 result: FAILED, all four `pos i expected` clauses present.
    let r1 = &message_with_id(messages, &tree.ctx.require_id("$root_tool_result_1"))["content"][0];
    assert_eq!(r1["type"], "tool_result");
    assert_eq!(r1["tool_use_id"], "mock_tu_1");
    assert_eq!(r1["content"], XXXX_ERROR, "round 1 fails with the all-positions template");
    assert!(
        r1["content"].as_str().unwrap().contains("pos 0 expected 'P'")
            && r1["content"].as_str().unwrap().contains("pos 1 expected '0'")
            && r1["content"].as_str().unwrap().contains("pos 2 expected 'C'")
            && r1["content"].as_str().unwrap().contains("pos 3 expected '9'"),
        "the error template carries all four positional hints: {}",
        r1["content"]
    );
    assert_eq!(r1["is_error"], true, "round 1 is a failed result");

    // Round 2: the mock figured out the right code from the hints.
    let c2 = &message_with_id(messages, &tree.ctx.require_id("$root_tool_use_2"))["content"][0];
    assert_eq!(c2["type"], "tool_use");
    assert_eq!(c2["id"], "mock_tu_2");
    assert_eq!(c2["input"], json!({"code": "P0C9"}), "round 2 is the corrected code");

    // Round 2 result: SUCCESS (`is_error: false`, "lock open").
    let r2 = &message_with_id(messages, &tree.ctx.require_id("$root_tool_result_2"))["content"][0];
    assert_eq!(r2["type"], "tool_result");
    assert_eq!(r2["tool_use_id"], "mock_tu_2");
    assert_eq!(r2["content"], "lock open");
    assert_eq!(r2["is_error"], false, "round 2 is a success result");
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
                .root_user("Open the lock. [MOCK_HALLUCINATED_TOOL]")
                .root_assy("ignored — the mock decides")
                .root_tools(["puzzle"]),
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
    assert!(status.is_success(), "GET conversation returned {status}");
    let body: serde_json::Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let c_id = tree.ctx.require_id("$root_tool_use_1");
    let r_id = tree.ctx.require_id("$root_tool_result_1");

    // The C node reads back with the removed tool name INTACT (the registry no
    // longer knows `poc_echo`, but the read path is name-opaque).
    let tool_use_block = &message_with_id(messages, &c_id)["content"][0];
    assert_eq!(tool_use_block["type"], "tool_use");
    assert_eq!(tool_use_block["id"], "mock_tu_1");
    assert_eq!(
        tool_use_block["name"], "poc_echo",
        "the removed-tool name reads back verbatim"
    );
    assert_eq!(tool_use_block["input"], json!({"code": "XXXX"}));

    // The R node is the FAILED result the guard transported: content names the
    // offered set, `is_error: true`.
    let tool_result_block = &message_with_id(messages, &r_id)["content"][0];
    assert_eq!(tool_result_block["type"], "tool_result");
    assert_eq!(tool_result_block["tool_use_id"], "mock_tu_1");
    assert_eq!(
        tool_result_block["content"],
        "tool 'poc_echo' was requested but is not in the offered set (offered: puzzle)"
    );
    assert_eq!(
        tool_result_block["is_error"], true,
        "a not-offered tool is a failed result"
    );
}
