//! PoC Native Tool Call: the first native tool-calling vertical slice
//! (plan 0041), rewritten against the role-based message model (plan 0050).
//! These tests assert the run-as-unit-of-operation model end to end and are
//! expected GREEN with increment 2 (backend rewrite + migration 0016).
//!
//! The node kind IS the `role` (plan 0087 inc 1 dropped the `content_type`
//! column): `user` (U), `assistant` (A), `tool_use` (C), `tool_result` (R),
//! plus `synthetic` for notices. Block kinds are independent of the node kind
//! (plan 0087 inc 2): each message's blocks live in `content_blocks` — one
//! row per block, each with its own `content_type` (text / reasoning /
//! tool_use / tool_result).
//!
//! `run_id`: `Some("r_" + <head node id>)` on EVERY member of a run; `None` on
//! the U node that OWNS the run. A "run" is the assistant-side tail
//! `C -> R -> ... -> A` under one U node; its HEAD is the first run member
//! (the C node, or the lone A for a plain-text run).
//!
//! `variant`: U nodes = 0 (singleton, not a branch point). Run heads = dense
//! 1..M (siblings under their U node). Run-internal members (R, and A when not
//! a head) = 0. So a plain tool turn `U -> C -> R -> A` has variants
//! `[0, 1, 0, 0]`, and a plain text turn `U -> A` has `[0, 1]`.
//!
//! `branch_viewed_child_variant` (persisted, U-keyed): keys = EXACTLY the U
//! nodes that have >=1 child; value = the viewed child (run head) variant.
//! Interior (C/R/A) keys are GONE. A single tool turn persists
//! `{ $root_user: 1 }` only.
//!
//! The mock provider's native branch (llm.rs) fires when the enabled tool set
//! is non-empty AND the FIRST user message carries the marker. The seam
//! drives the REAL `query_sql` tool (the enabled tool), executed for real by
//! the handler:
//! - first call (no tool results yet) -> a single `tool_use` block
//!   (`id: "mock_tu_1"`, name = first enabled tool, input
//!   `{"query":"SELECT 1 AS one FROM applications LIMIT 0"}` — the default
//!   query, which passes `validate_query` and always returns zero rows);
//! - second call (a ToolResult is present) -> the final text reply
//!   `poc final: <last tool result content>` (for the default query, the
//!   deterministic `poc final: []`).
//!
//! The persisted tool turn is a 4-node linear chain:
//!
//!   $root_user (role user, v0)
//!     "Check the weather in Paris. [MOCK_NATIVE_TOOL]"
//!     └── $root_tool_use_1 (role tool_use, v1)  [run head, run_id r_<self>]
//!           {"type":"tool_use","id":"mock_tu_1","name":"query_sql","input":{"query":"SELECT 1 AS one FROM applications LIMIT 0"}}
//!           └── $root_tool_result_1 (role tool_result, v0)
//!                 {"type":"tool_result","tool_use_id":"mock_tu_1","content":"[]","is_error":false}
//!                 └── $root_assistant (role assistant, v0)
//!                     "poc final: []"
//!
//! A mixed-block scenario (`[MOCK_NATIVE_TOOL_MIXED]`) pins the REAL provider's
//! shape: the assistant(tool_use) node persists BOTH the empty text preamble AND
//! the tool block, in order, verbatim.
//!
//! The two silent controls prove the native branch is gated on BOTH the enabled
//! set and the marker: either one missing -> the ordinary 2-node U → A pair,
//! variants `[0, 1]`, bvcv { $root_user: 1 }.

use std::collections::HashMap;

use reqwest::StatusCode;
use serde_json::json;

use crate::testkit::mock;
use crate::testkit::{
    asserts, get_json_status, BranchOp, ChatOp, DeleteMode, Forest, ForestAssert, ForestGrow, Tree, TreeSpec,
};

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

/// 1. The vertical slice: root chat with `query_sql` enabled and the marker
///    in the root user text -> the backend's native tool loop runs, and the
///    persisted chain is the full 4-node tool turn with the four roles,
///    the run_id pins, the U-only bvcv, and the selected path — all over the
///    public API, and stable across a re-fetch.
#[tokio::test]
async fn test_native_tool_call_vertical_slice() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("PoC Native Tool Call")
                .root_user(format!("Check the weather in Paris. {}", mock::native_tool(None)))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_sql"]),
        )
        .await;

    let tree = forest.first_tree();

    // The tool turn is a 4-node linear chain U -> C -> R -> A.
    assert_eq!(tree.message_count(), 4, "the tool turn persists a 4-node chain");

    // Roles: the node kind IS the `role` (plan 0087 inc 1 dropped `content_type`).
    tree.assert_role("$root_user", "user")
        .assert_role("$root_tool_use_1", "tool_use")
        .assert_role("$root_tool_result_1", "tool_result")
        .assert_role("$root_assistant", "assistant");

    // content_type is derived from the role (tool_use/tool_result map to
    // themselves, every other role to text).
    tree.assert_content_type("$root_user", "text")
        .assert_content_type("$root_tool_use_1", "tool_use")
        .assert_content_type("$root_tool_result_1", "tool_result")
        .assert_content_type("$root_assistant", "text");

    // Linear tail: C <- U, R <- C, A <- R.
    tree.assert_parent("$root_tool_use_1", "$root_user")
        .assert_parent("$root_tool_result_1", "$root_tool_use_1")
        .assert_parent("$root_assistant", "$root_tool_result_1");

    // Variants: U = 0 (singleton run owner), run head C = 1, interior R/A = 0.
    tree.assert_variant("$root_user", 0)
        .assert_variant("$root_tool_use_1", 1)
        .assert_variant("$root_tool_result_1", 0)
        .assert_variant("$root_assistant", 0);

    // run_id: the U node OWNS the run (run_id None); the run is the
    // assistant-side tail C -> R -> A, all sharing the head's run_id.
    tree.assert_run_id_null("$root_user");
    tree.assert_same_run("$root_tool_use_1", &["$root_tool_result_1", "$root_assistant"]);

    // The final reply is the mock's echo of the tool result's content.
    tree.assert_content_eq("$root_assistant", "poc final: []");

    // The tool payload lives in the content-block array — assert it through
    // the GET boundary (the same data the frontend renders).
    let conv_id = forest.first_conv_id();
    let (status, body_str) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    asserts::status(status, StatusCode::OK);
    let body: serde_json::Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let tool_use_block = &message_with_id(messages, node_id(tree, "$root_tool_use_1"))["content"][0];
    assert_eq!(tool_use_block["type"], "tool_use");
    assert_eq!(tool_use_block["id"], "mock_tu_1");
    assert_eq!(tool_use_block["name"], "query_sql");
    assert_eq!(tool_use_block["input"], json!({"query": "SELECT 1 AS one FROM applications LIMIT 0"}));

    let tool_result_block = &message_with_id(messages, node_id(tree, "$root_tool_result_1"))["content"][0];
    assert_eq!(tool_result_block["type"], "tool_result");
    assert_eq!(tool_result_block["tool_use_id"], "mock_tu_1");
    assert_eq!(tool_result_block["content"], "[]");
    assert_eq!(tool_result_block["is_error"], false);

    // bvcv is U-keyed ONLY: interior C/R/A keys are GONE; exactly the one
    // U node with a child -> viewed run head variant 1.
    forest.assert_persisted_bvcv(&[("$root_user", 1)]);

    // The selected path is the full chain: [0, 1, 0, 0].
    tree.assert_selected_path(&[0, 1, 0, 0]);

    // Persistence: a fresh re-fetch returns the identical chain — same node
    // count, roles, content types, final reply, run ids, and U-only bvcv.
    let refetch = Tree::from_api(&forest.client, &forest.base_url, &conv_id, tree.ctx.clone()).await;
    assert_eq!(refetch.message_count(), 4, "re-fetch should return the same 4 nodes");
    refetch
        .assert_role("$root_user", "user")
        .assert_role("$root_tool_use_1", "tool_use")
        .assert_role("$root_tool_result_1", "tool_result")
        .assert_role("$root_assistant", "assistant");
    refetch
        .assert_content_type("$root_user", "text")
        .assert_content_type("$root_tool_use_1", "tool_use")
        .assert_content_type("$root_tool_result_1", "tool_result")
        .assert_content_type("$root_assistant", "text");
    refetch.assert_content_eq("$root_assistant", "poc final: []");
    refetch.assert_run_id_null("$root_user");
    refetch.assert_same_run("$root_tool_use_1", &["$root_tool_result_1", "$root_assistant"]);
    let mut expected_bvcv = HashMap::new();
    expected_bvcv.insert(refetch.ctx.label_to_id["$root_user"].clone(), 1);
    assert_eq!(
        refetch.branch_viewed_child_variant, expected_bvcv,
        "re-fetch bvcv must be the U-only map ($root_user -> 1)"
    );
}

/// 2. Silent control: tools enabled but NO marker in the root user text ->
///    the native branch does not fire; the root chat stays the ordinary
///    2-node U → A pair (variants [0, 1], A is a 1-node run head).
#[tokio::test]
async fn test_tools_without_marker_stays_silent() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("PoC Tool Silent - No Marker")
                .root_user("Check the weather in Paris.")
                .root_assy("ignored — the mock decides")
                .root_tools(["query_sql"]),
        )
        .await;

    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 2, "no tool turn: exactly the user + assistant pair");
    tree.assert_role("$root_user", "user").assert_role("$root_assistant", "assistant");
    tree.assert_content_type("$root_user", "text").assert_content_type("$root_assistant", "text");
    tree.assert_parent("$root_assistant", "$root_user");
    tree.assert_variant("$root_user", 0).assert_variant("$root_assistant", 1);
    // The U node owns the run (run_id None); the lone A is a 1-node run head.
    tree.assert_run_id_null("$root_user");
    tree.assert_same_run("$root_assistant", &[]);
    forest.assert_persisted_bvcv(&[("$root_user", 1)]);
    tree.assert_selected_path(&[0, 1]);
}

/// 3. Silent control: marker in the root user text but NO enabled tools
///    (the default empty list, still sent dense in) -> the native branch does
///    not fire; the root chat stays the ordinary 2-node U → A pair.
#[tokio::test]
async fn test_marker_without_tools_stays_silent() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("PoC Tool Silent - No Tools")
                .root_user(format!("Check the weather in Paris. {}", mock::native_tool(None)))
                .root_assy("ignored — the mock decides"),
        )
        .await;

    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 2, "no tool turn: exactly the user + assistant pair");
    tree.assert_role("$root_user", "user").assert_role("$root_assistant", "assistant");
    tree.assert_content_type("$root_user", "text").assert_content_type("$root_assistant", "text");
    tree.assert_parent("$root_assistant", "$root_user");
    tree.assert_variant("$root_user", 0).assert_variant("$root_assistant", 1);
    tree.assert_run_id_null("$root_user");
    tree.assert_same_run("$root_assistant", &[]);
    forest.assert_persisted_bvcv(&[("$root_user", 1)]);
    tree.assert_selected_path(&[0, 1]);
}

/// 4. Mixed block shape (the real-provider form): `[MOCK_NATIVE_TOOL_MIXED]`
///    makes the mock emit the assistant's tool_use message with a text block
///    alongside the tool block (an empty preamble, like Anthropic's). The
///    transcript keystone pins the shape: the persisted assistant(tool_use)
///    node carries BOTH blocks verbatim, in order, under role
///    tool_use — and the turn still completes to the final text.
#[tokio::test]
async fn test_native_tool_call_mixed_blocks() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("PoC Tool Mixed Blocks")
                .root_user(format!("Check the weather in Paris. {}", mock::native_tool_mixed()))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_sql"]),
        )
        .await;

    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 4, "the mixed tool turn persists a 4-node chain");
    tree.assert_role("$root_user", "user")
        .assert_role("$root_tool_use_1", "tool_use")
        .assert_role("$root_tool_result_1", "tool_result")
        .assert_role("$root_assistant", "assistant");
    tree.assert_content_type("$root_user", "text")
        .assert_content_type("$root_tool_use_1", "tool_use")
        .assert_content_type("$root_tool_result_1", "tool_result")
        .assert_content_type("$root_assistant", "text");
    tree.assert_content_eq("$root_assistant", "poc final: []");
    tree.assert_variant("$root_user", 0)
        .assert_variant("$root_tool_use_1", 1)
        .assert_variant("$root_tool_result_1", 0)
        .assert_variant("$root_assistant", 0);
    tree.assert_run_id_null("$root_user");
    tree.assert_same_run("$root_tool_use_1", &["$root_tool_result_1", "$root_assistant"]);
    forest.assert_persisted_bvcv(&[("$root_user", 1)]);
    tree.assert_selected_path(&[0, 1, 0, 0]);

    // The assistant(tool_use) node's content array is the provider
    // transcript VERBATIM through the GET boundary: the empty text preamble
    // AND the tool block, in order.
    let conv_id = forest.first_conv_id();
    let (status, body_str) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    asserts::status(status, StatusCode::OK);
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
                "name": "query_sql",
                "input": { "query": "SELECT 1 AS one FROM applications LIMIT 0" }
            }
        ]),
        "the tool_use node persists the mixed block array verbatim"
    );
}

/// 5. Forking a run: `.fork()` clones the viewed path (the full tool turn)
///    into a NEW conversation. The clone reuses the same `$` labels mapped
///    onto the CLONE's uuids, keeps the 4-node role-based shape, and the cloned
///    run carries a FRESH run_id distinct from the source run's.
#[tokio::test]
async fn test_fork_clones_run() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("PoC Fork Clones Run")
                .root_user(format!("Check the weather in Paris. {}", mock::native_tool(None)))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_sql"])
                .fork("$root_assistant", "Forked PoC"),
        )
        .await;

    // Reach the forked conversation (reuses the same `$` labels -> clone uuids).
    let forked_conv_id =
        forest.name_to_id.get("Forked PoC").expect("forked conversation registered under its name").clone();
    let forked = forest.trees.get(&forked_conv_id).expect("forked tree present");
    let source_tree = forest.first_tree();

    // The forked run is the full 4-node chain with the same roles/variants.
    assert_eq!(forked.message_count(), 4, "the fork persists the full 4-node tool turn");
    forked
        .assert_role("$root_user", "user")
        .assert_role("$root_tool_use_1", "tool_use")
        .assert_role("$root_tool_result_1", "tool_result")
        .assert_role("$root_assistant", "assistant");
    forked
        .assert_variant("$root_user", 0)
        .assert_variant("$root_tool_use_1", 1)
        .assert_variant("$root_tool_result_1", 0)
        .assert_variant("$root_assistant", 0);
    forked.assert_selected_path(&[0, 1, 0, 0]);
    forked.assert_run_id_null("$root_user");
    forked.assert_same_run("$root_tool_use_1", &["$root_tool_result_1", "$root_assistant"]);

    // The fork's bvcv is U-only { $root_user -> 1 } (read the fork's own map;
    // assert_persisted_bvcv is first-conversation-only).
    let mut expected_fork_bvcv = HashMap::new();
    expected_fork_bvcv.insert(forked.ctx.label_to_id["$root_user"].clone(), 1);
    assert_eq!(
        forked.branch_viewed_child_variant, expected_fork_bvcv,
        "the fork's persisted bvcv must be the U-only map ($root_user -> 1)"
    );

    // The cloned run is a NEW run: its head carries a run_id distinct from the
    // source run's head run_id.
    let source_head_id =
        source_tree.ctx.label_to_id.get("$root_tool_use_1").expect("source head label registered").clone();
    let source_run = source_tree.messages.get(&source_head_id).expect("source head message present").run_id.clone();
    let fork_head_id = forked.ctx.label_to_id.get("$root_tool_use_1").expect("fork head label registered").clone();
    let fork_run = forked.messages.get(&fork_head_id).expect("fork head message present").run_id.clone();
    assert_ne!(source_run, fork_run, "the forked run must carry a fresh run_id distinct from the source");

    // Content verbatim in the fork (raw-JSON GET against the FORKED conv id,
    // resolved to the clone uuids): the clone's tool_use block, the clone's
    // tool_result content, and the clone's final A text.
    let (status, body_str) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, forked_conv_id)).await;
    asserts::status(status, StatusCode::OK);
    let body: serde_json::Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let tool_use_block = &message_with_id(messages, node_id(forked, "$root_tool_use_1"))["content"][0];
    assert_eq!(tool_use_block["type"], "tool_use");
    assert_eq!(tool_use_block["id"], "mock_tu_1");
    assert_eq!(tool_use_block["name"], "query_sql");
    assert_eq!(tool_use_block["input"], json!({"query": "SELECT 1 AS one FROM applications LIMIT 0"}));

    let tool_result_block = &message_with_id(messages, node_id(forked, "$root_tool_result_1"))["content"][0];
    assert_eq!(tool_result_block["type"], "tool_result");
    assert_eq!(tool_result_block["content"], "[]");
    assert_eq!(tool_result_block["is_error"], false);

    let final_text_block = &message_with_id(messages, node_id(forked, "$root_assistant"))["content"][0];
    assert_eq!(final_text_block["type"], "text");
    assert_eq!(final_text_block["text"], "poc final: []");
}

/// 6. Branching WITH tools: `.branch()` with a non-empty enabled set re-fires
///    the native branch and grows a FRESH C -> R -> A run as a sibling run head
///    under the same U node. The OLD run stays intact with its run_id; the U
///    now owns two run heads and bvcv points at the new one (variant 2).
#[tokio::test]
async fn test_branch_with_tools_reruns_run() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("PoC Branch Reruns Run")
                .root_user(format!("Check the weather in Paris. {}", mock::native_tool(None)))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_sql"])
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$branch_run",
                    tools: vec!["query_sql".to_string()],
                }),
        )
        .await;

    let tree = forest.first_tree();

    // The U node now owns TWO run heads.
    tree.assert_child_count("$root_user", 2);

    // The OLD run is intact and keeps its original run_id.
    tree.assert_same_run("$root_tool_use_1", &["$root_tool_result_1", "$root_assistant"]);

    // The NEW run is a fresh C -> R -> A tool turn (auto labels), variant 2.
    tree.assert_same_run(
        "$root_assistant_branch_0_tool_use_1",
        &["$root_assistant_branch_0_tool_result_1", "$branch_run"],
    );

    tree.assert_run_id_null("$root_user");

    // The new run carries a distinct run_id from the old run.
    let old_head_id = tree.ctx.label_to_id.get("$root_tool_use_1").expect("old head label registered").clone();
    let new_head_id =
        tree.ctx.label_to_id.get("$root_assistant_branch_0_tool_use_1").expect("new head label registered").clone();
    let old_run = tree.messages.get(&old_head_id).expect("old head message present").run_id.clone();
    let new_run = tree.messages.get(&new_head_id).expect("new head message present").run_id.clone();
    assert_ne!(old_run, new_run, "the branched run must carry a fresh run_id");

    // The new run's final A is the mock's echo (the native branch re-fires:
    // marker in the first user message + non-empty enabled set).
    tree.assert_content_eq("$branch_run", "poc final: []");

    // bvcv now points the U node at the newly-viewed run head (variant 2).
    forest.assert_persisted_bvcv(&[("$root_user", 2)]);

    // The selected path ends at the new run: [0, 2, 0, 0].
    tree.assert_selected_path(&[0, 2, 0, 0]);
}

/// 7. Branching with tools DISABLED: `.branch()` with an empty enabled set
///    grows a SINGLE text A as the new run (a 1-node lone-head run) at variant
///    2. The OLD tool run stays intact; bvcv points at the new head (2).
#[tokio::test]
async fn test_branch_tools_disabled_single_run() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("PoC Branch Single Run")
                .root_user(format!("Check the weather in Paris. {}", mock::native_tool(None)))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_sql"])
                .branch(BranchOp { target: "$root_assistant", assy: "$branch_text", tools: vec![] }),
        )
        .await;

    let tree = forest.first_tree();

    // The U node now owns TWO run heads.
    tree.assert_child_count("$root_user", 2);

    // The new run is a SINGLE text A: lone-head run (variant 2, no run members).
    tree.assert_variant("$branch_text", 2)
        .assert_content_type("$branch_text", "text")
        .assert_role("$branch_text", "assistant");
    tree.assert_same_run("$branch_text", &[]);

    // The OLD tool run is intact.
    tree.assert_same_run("$root_tool_use_1", &["$root_tool_result_1", "$root_assistant"]);

    tree.assert_run_id_null("$root_user");

    // bvcv now points the U node at the new run head (variant 2).
    forest.assert_persisted_bvcv(&[("$root_user", 2)]);

    // The selected path ends at the new single-node run: [0, 2].
    tree.assert_selected_path(&[0, 2]);
}

/// 8. Prior-turn shaping probe: `[MOCK_SHAPE]` on a NON-first user message is
///    checked before the native gate and echoes the SHAPE of the LLM input
///    (role sequence). Probe A (tools ENABLED for the follow-up) keeps the
///    prior C/R in the input; Probe B (tools DISABLED) drops them.
#[tokio::test]
async fn test_prior_turn_shaping_probe() {
    // Probe A: tools ENABLED for the follow-up chat -> the prior C/R are kept
    // in the LLM input; the shape echo reflects the full prior run.
    let shape_msg_on = format!("what now? {}", mock::shape());
    let on = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("PoC Shape - On")
                .root_user(format!("Check the weather in Paris. {}", mock::native_tool(None)))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_sql"])
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: &shape_msg_on,
                    user: "",
                    assy: "$shape_on",
                    tools: vec!["query_sql".to_string()],
                }),
        )
        .await;
    on.assert_reply_eq("$shape_on", "shape: S:t U:t C:tu R:tr A:t U:t");

    // Probe B: tools DISABLED for the follow-up chat -> the prior C/R are
    // dropped from the LLM input; the shape echo reflects the pruned run.
    let shape_msg_off = format!("what now? {}", mock::shape());
    let off = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("PoC Shape - Off")
                .root_user(format!("Check the weather in Paris. {}", mock::native_tool(None)))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_sql"])
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: &shape_msg_off,
                    user: "",
                    assy: "$shape_off",
                    tools: vec![],
                }),
        )
        .await;
    off.assert_reply_eq("$shape_off", "shape: S:t U:t A:t U:t");
}

/// 9. Run-id namespacing boundary: the run surface rejects a BARE node id
///    (the wrong id kind — a node id, not an `r_`-prefixed run id) with a loud
///    400, never resolving it to a node. The error substring is a CONTRACT the
///    backend (M3a) must honor; the tree is left unchanged.
#[tokio::test]
async fn test_branch_run_id_namespacing_boundary() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("PoC Run Id Namespacing Boundary")
                .root_user(format!("Check the weather in Paris. {}", mock::native_tool(None)))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_sql"])
                .expect_branch_rejected("$root_assistant", "run_id must start with 'r_'"),
        )
        .await;

    // The rejected attempt (a bare node id, wrong id kind) must leave the
    // tree unchanged: still the 4-node tool turn, U-only bvcv at variant 1.
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 4, "the rejected branch must not mutate the tree");
    forest.assert_persisted_bvcv(&[("$root_user", 1)]);
}

/// 10. Delete kills the whole run (plan 0050, increment 3). A 1-run tool turn
///    (U -> C -> R -> A) is deleted via the runs route (`DELETE /runs/{run_id}`,
///    keyed on the run head's id). The whole run is removed and the U node is
///    left a leaf: 1 message remains, the U node has 0 children, and the
///    dense bvcv is empty (a leaf U node carries no entry).
#[tokio::test]
async fn test_delete_run_kills_whole_run() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("PoC Delete Kills Run")
                .root_user(format!("Check the weather in Paris. {}", mock::native_tool(None)))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_sql"])
                .delete("$root_assistant", DeleteMode::Single),
        )
        .await;

    // Only the U node survives the run's deletion.
    forest.assert_node_count(1);

    // Every run member is gone.
    forest.assert_absent("$root_tool_use_1").assert_absent("$root_tool_result_1").assert_absent("$root_assistant");

    // The U node is now a leaf (no run heads) -> no bvcv entry.
    let tree = forest.first_tree();
    tree.assert_child_count("$root_user", 0);
    forest.assert_persisted_bvcv(&[]);
}

/// 11. Delete of the NEW run repacks the old run (plan 0050, increment 3). A
///    2-run turn (U -> [C1 -> R1 -> A1], [C2 -> R2 -> A2]) is grown; deleting
///    the new run (A2, via the runs route) removes C2's whole subtree and
///    repacks the surviving old run head C1 to variant 1. 4 messages remain;
///    the old run is intact with its run_id; bvcv points the U node at the
///    surviving run head (variant 1).
#[tokio::test]
async fn test_delete_run_two_runs_repacks_old() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("PoC Delete Repacks Old Run")
                .root_user(format!("Check the weather in Paris. {}", mock::native_tool(None)))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_sql"])
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$branch_run",
                    tools: vec!["query_sql".to_string()],
                })
                .delete("$branch_run", DeleteMode::Single),
        )
        .await;

    // 7 nodes (U + 3 + 3) minus the deleted new run's 3 = 4 (U + old run).
    forest.assert_node_count(4);

    // The old run survives intact, repacked to variant 1.
    let tree = forest.first_tree();
    tree.assert_same_run("$root_tool_use_1", &["$root_tool_result_1", "$root_assistant"]);
    tree.assert_variant("$root_tool_use_1", 1);

    // The new run's members are gone.
    forest
        .assert_absent("$root_assistant_branch_0_tool_use_1")
        .assert_absent("$root_assistant_branch_0_tool_result_1")
        .assert_absent("$branch_run");

    // bvcv points the U node at its sole surviving run head (variant 1).
    forest.assert_persisted_bvcv(&[("$root_user", 1)]);
}

/// 12. Sibling-set delete of a run (plan 0050, increment 3). A 2-run turn is
///    grown; a sibling-set delete of the new run (A2) deletes ALL of the U
///    node's children (both run heads C1 and C2, with their subtrees). Only
///    the U node remains: 1 message, 0 children, empty bvcv.
#[tokio::test]
async fn test_delete_run_sibling_set() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("PoC Delete Sibling Set Run")
                .root_user(format!("Check the weather in Paris. {}", mock::native_tool(None)))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_sql"])
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$branch_run",
                    tools: vec!["query_sql".to_string()],
                })
                .delete("$branch_run", DeleteMode::SiblingSet),
        )
        .await;

    // Both runs are deleted (the whole sibling set under the U node).
    forest.assert_node_count(1);

    // All six run members are gone.
    forest
        .assert_absent("$root_tool_use_1")
        .assert_absent("$root_tool_result_1")
        .assert_absent("$root_assistant")
        .assert_absent("$root_assistant_branch_0_tool_use_1")
        .assert_absent("$root_assistant_branch_0_tool_result_1")
        .assert_absent("$branch_run");

    // The U node is now a leaf (no run heads) -> no bvcv entry.
    let tree = forest.first_tree();
    tree.assert_child_count("$root_user", 0);
    forest.assert_persisted_bvcv(&[]);
}
