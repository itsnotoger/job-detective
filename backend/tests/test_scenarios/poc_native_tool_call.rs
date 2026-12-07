use std::collections::HashMap;

use reqwest::StatusCode;
use serde_json::json;

use crate::testkit::mock;
use crate::testkit::{
    asserts, get_json_status, BranchOp, ChatOp, DeleteMode, Forest, ForestAssert, ForestGrow, Tree, TreeSpec,
};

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

    assert_eq!(tree.message_count(), 4, "the tool turn persists a 4-node chain");

    tree.assert_role("$root_user", "user")
        .assert_role("$root_tool_use_1", "tool_use")
        .assert_role("$root_tool_result_1", "tool_result")
        .assert_role("$root_assistant", "assistant");

    tree.assert_content_type("$root_user", "text")
        .assert_content_type("$root_tool_use_1", "tool_use")
        .assert_content_type("$root_tool_result_1", "tool_result")
        .assert_content_type("$root_assistant", "text");

    tree.assert_parent("$root_tool_use_1", "$root_user")
        .assert_parent("$root_tool_result_1", "$root_tool_use_1")
        .assert_parent("$root_assistant", "$root_tool_result_1");

    tree.assert_variant("$root_user", 0)
        .assert_variant("$root_tool_use_1", 1)
        .assert_variant("$root_tool_result_1", 0)
        .assert_variant("$root_assistant", 0);

    tree.assert_run_id_null("$root_user");
    tree.assert_same_run("$root_tool_use_1", &["$root_tool_result_1", "$root_assistant"]);

    tree.assert_content_eq("$root_assistant", "poc final: []");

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

    forest.assert_persisted_bvcv(&[("$root_user", 1)]);

    tree.assert_selected_path(&[0, 1, 0, 0]);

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
    tree.assert_run_id_null("$root_user");
    tree.assert_same_run("$root_assistant", &[]);
    forest.assert_persisted_bvcv(&[("$root_user", 1)]);
    tree.assert_selected_path(&[0, 1]);
}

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

    let forked_conv_id =
        forest.name_to_id.get("Forked PoC").expect("forked conversation registered under its name").clone();
    let forked = forest.trees.get(&forked_conv_id).expect("forked tree present");
    let source_tree = forest.first_tree();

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

    // Read the fork's own map (assert_persisted_bvcv is first-conversation-only).
    let mut expected_fork_bvcv = HashMap::new();
    expected_fork_bvcv.insert(forked.ctx.label_to_id["$root_user"].clone(), 1);
    assert_eq!(
        forked.branch_viewed_child_variant, expected_fork_bvcv,
        "the fork's persisted bvcv must be the U-only map ($root_user -> 1)"
    );

    let source_head_id =
        source_tree.ctx.label_to_id.get("$root_tool_use_1").expect("source head label registered").clone();
    let source_run = source_tree.messages.get(&source_head_id).expect("source head message present").run_id.clone();
    let fork_head_id = forked.ctx.label_to_id.get("$root_tool_use_1").expect("fork head label registered").clone();
    let fork_run = forked.messages.get(&fork_head_id).expect("fork head message present").run_id.clone();
    assert_ne!(source_run, fork_run, "the forked run must carry a fresh run_id distinct from the source");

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

    tree.assert_child_count("$root_user", 2);

    tree.assert_same_run("$root_tool_use_1", &["$root_tool_result_1", "$root_assistant"]);

    tree.assert_same_run(
        "$root_assistant_branch_0_tool_use_1",
        &["$root_assistant_branch_0_tool_result_1", "$branch_run"],
    );

    tree.assert_run_id_null("$root_user");

    let old_head_id = tree.ctx.label_to_id.get("$root_tool_use_1").expect("old head label registered").clone();
    let new_head_id =
        tree.ctx.label_to_id.get("$root_assistant_branch_0_tool_use_1").expect("new head label registered").clone();
    let old_run = tree.messages.get(&old_head_id).expect("old head message present").run_id.clone();
    let new_run = tree.messages.get(&new_head_id).expect("new head message present").run_id.clone();
    assert_ne!(old_run, new_run, "the branched run must carry a fresh run_id");

    tree.assert_content_eq("$branch_run", "poc final: []");

    forest.assert_persisted_bvcv(&[("$root_user", 2)]);

    tree.assert_selected_path(&[0, 2, 0, 0]);
}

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

    tree.assert_child_count("$root_user", 2);

    tree.assert_variant("$branch_text", 2)
        .assert_content_type("$branch_text", "text")
        .assert_role("$branch_text", "assistant");
    tree.assert_same_run("$branch_text", &[]);

    tree.assert_same_run("$root_tool_use_1", &["$root_tool_result_1", "$root_assistant"]);

    tree.assert_run_id_null("$root_user");

    forest.assert_persisted_bvcv(&[("$root_user", 2)]);

    tree.assert_selected_path(&[0, 2]);
}

/// Prior-turn shaping probe: `[MOCK_SHAPE]` on a NON-first user message is
/// checked before the native gate (mock.rs).
#[tokio::test]
async fn test_prior_turn_shaping_probe() {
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

    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 4, "the rejected branch must not mutate the tree");
    forest.assert_persisted_bvcv(&[("$root_user", 1)]);
}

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

    forest.assert_node_count(1);

    forest.assert_absent("$root_tool_use_1").assert_absent("$root_tool_result_1").assert_absent("$root_assistant");

    let tree = forest.first_tree();
    tree.assert_child_count("$root_user", 0);
    forest.assert_persisted_bvcv(&[]);
}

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

    forest.assert_node_count(4);

    let tree = forest.first_tree();
    tree.assert_same_run("$root_tool_use_1", &["$root_tool_result_1", "$root_assistant"]);
    tree.assert_variant("$root_tool_use_1", 1);

    forest
        .assert_absent("$root_assistant_branch_0_tool_use_1")
        .assert_absent("$root_assistant_branch_0_tool_result_1")
        .assert_absent("$branch_run");

    forest.assert_persisted_bvcv(&[("$root_user", 1)]);
}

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

    forest.assert_node_count(1);

    forest
        .assert_absent("$root_tool_use_1")
        .assert_absent("$root_tool_result_1")
        .assert_absent("$root_assistant")
        .assert_absent("$root_assistant_branch_0_tool_use_1")
        .assert_absent("$root_assistant_branch_0_tool_result_1")
        .assert_absent("$branch_run");

    let tree = forest.first_tree();
    tree.assert_child_count("$root_user", 0);
    forest.assert_persisted_bvcv(&[]);
}
