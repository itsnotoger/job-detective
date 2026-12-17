use reqwest::StatusCode;
use sqlx::sqlite::SqlitePool;

use crate::testkit::mock;
use crate::testkit::{
    asserts, get_db_pool, get_json_status, post_json_status, post_run_stream, seed_childless_u, seed_conversation,
    BranchOp, DeleteMode, Forest, ForestGrow, TreeSpec, MOCK_CONTINUATION_CONTENT,
};

async fn count_children(pool: &SqlitePool, parent_id: &str) -> i64 {
    sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE parent_message_id = ?", parent_id)
        .fetch_one(pool)
        .await
        .expect("count the node's children")
}

#[tokio::test]
async fn chat_rejects_childless_u_leaf() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;
    seed_childless_u(&pool, &conv_id, MOCK_CONTINUATION_CONTENT).await;

    let spec = TreeSpec::new("chat_rej_childless").pre_seeded_conv(&conv_id).expect_chat_rejected_with_tools(
        "$root_user",
        "hi",
        vec!["ask_calibration".to_string()],
        "childless U",
    );
    let forest = forest.grow(spec).await;

    let resp = forest.op_response("$root_user_chat_rejected_0").expect("the rejected chat op response is recorded");
    let err = resp["error"].as_str().unwrap_or_default();
    assert!(err.contains("childless U"), "names the actual leaf state (a childless U): {resp}");
    assert!(err.contains("has not started"), "names that the run has not started: {resp}");
    assert!(err.contains("continue"), "names the op that starts it (`continue`): {resp}");

    let tree = forest.first_tree();
    assert_eq!(tree.ids_by_role("user").len(), 1, "no new U was inserted");
    assert_eq!(tree.ids_by_role("tool_use").len(), 0, "no C was inserted");
}

#[tokio::test]
async fn chat_rejects_continuation_pause_leaf() {
    let forest = Forest::fresh().await;

    let spec = TreeSpec::new("chat_rej_pause")
        .root_user(mock::continuation(None))
        .root_tools(["ask_calibration"])
        .root_assy("ignored — the mock decides the reply")
        .expect_chat_rejected_with_tools(
            "$root_assistant",
            "hi",
            vec!["ask_calibration".to_string()],
            "continuation pause",
        );
    let forest = forest.grow(spec).await;

    let resp =
        forest.op_response("$root_assistant_chat_rejected_0").expect("the rejected chat op response is recorded");
    let err = resp["error"].as_str().unwrap_or_default();
    assert!(err.contains("continuation pause"), "names the state (a C at a continuation pause): {resp}");
    assert!(err.contains("mock_tu_1"), "names the pending continuation tool_use (mock_tu_1): {resp}");
    assert!(err.contains("answer it with `continue`"), "names the op that answers it (`continue`): {resp}");
}

#[tokio::test]
async fn chat_rejects_tools_pending_leaf() {
    let forest = Forest::fresh().await;

    let spec = TreeSpec::new("chat_rej_tools")
        .root_user(mock::native_tool(None))
        .root_tools(["query_sql"])
        .root_assy("poc final: []")
        .delete("$root_assistant", DeleteMode::Message)
        .delete("$root_tool_result_1", DeleteMode::Message)
        .expect_chat_rejected_with_tools(
            "$root_tool_use_1",
            "hi",
            vec!["query_sql".to_string()],
            "non-continuation tool_use",
        );
    let forest = forest.grow(spec).await;

    let resp =
        forest.op_response("$root_tool_use_1_chat_rejected_0").expect("the rejected chat op response is recorded");
    let err = resp["error"].as_str().unwrap_or_default();
    assert!(err.contains("non-continuation tool_use"), "names the state (pending non-continuation tool_use): {resp}");
    assert!(err.contains("mid-round"), "names that the run was interrupted mid-round: {resp}");
    assert!(err.contains("execute them with `continue`"), "names the op that executes them (`continue`): {resp}");
}

#[tokio::test]
async fn chat_rejects_r_node_leaf() {
    let forest = Forest::fresh().await;

    let spec = TreeSpec::new("chat_rej_r")
        .root_user(mock::native_tool(None))
        .root_tools(["query_sql"])
        .root_assy("poc final: []")
        .delete("$root_assistant", DeleteMode::Message)
        .expect_chat_rejected_with_tools("$root_tool_result_1", "hi", vec!["query_sql".to_string()], "R node");
    let forest = forest.grow(spec).await;

    let resp =
        forest.op_response("$root_tool_result_1_chat_rejected_0").expect("the rejected chat op response is recorded");
    let err = resp["error"].as_str().unwrap_or_default();
    assert!(err.contains("R node"), "names the state (an R node): {resp}");
    assert!(err.contains("between rounds"), "names that the run was interrupted between rounds: {resp}");
    assert!(err.contains("next LLM round with `continue`"), "names the op that advances it (`continue`): {resp}");
}

#[tokio::test]
async fn branch_under_continuation_pause_reruns_run() {
    let forest = Forest::fresh().await;
    let pool = get_db_pool().await;

    let spec = TreeSpec::new("branch_pause")
        .root_user(mock::continuation(None))
        .root_tools(["ask_calibration"])
        .root_assy("ignored — the mock decides the reply")
        .branch(BranchOp { target: "$root_assistant", assy: "", tools: vec!["ask_calibration".to_string()] });
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    let u_id = tree.sole_id("user");

    let root_chat = forest.op_response("root_chat").expect("the root chat op response is recorded");
    let relayed = root_chat["new_messages"].as_array().expect("new_messages is an array: {root_chat}");
    assert_eq!(relayed.len(), 2, "pre-branch: exactly 2 relayed nodes (U, C) — the U has one child: {root_chat}");
    assert_eq!(relayed[0]["role"], "user", "line 0 is U: {root_chat}");
    assert_eq!(relayed[1]["role"], "tool_use", "line 1 is the continuation-pause C: {root_chat}");

    let branch_resp = forest.op_response("$root_assistant_branch_0").expect("the branch op response is recorded");
    assert_eq!(branch_resp["variant"], 2, "the new head is a fresh sibling variant (2) under the U: {branch_resp}");

    assert_eq!(
        count_children(&pool, &u_id).await,
        2,
        "post-branch: the U has two children (the old C + the re-run's C)"
    );
    assert_eq!(tree.ids_by_role("tool_use").len(), 2, "the re-run produced a new head C (two tool_use nodes total)");
}

#[tokio::test]
async fn branch_under_r_leaf_reruns_run() {
    let forest = Forest::fresh().await;

    let spec = TreeSpec::new("branch_r")
        .root_user(mock::native_tool(None))
        .root_tools(["query_sql"])
        .root_assy("poc final: []")
        .delete("$root_assistant", DeleteMode::Message)
        .branch(BranchOp { target: "$root_tool_result_1", assy: "", tools: vec!["query_sql".to_string()] });
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    let branch_resp = forest.op_response("$root_tool_result_1_branch_0").expect("the branch op response is recorded");
    assert_eq!(branch_resp["variant"], 2, "the new head is a fresh sibling variant (2) under the U: {branch_resp}");
    tree.assert_child_count("$root_user", 2);
    assert_eq!(tree.ids_by_role("tool_use").len(), 2, "the re-run produced a new head C (two tool_use nodes total)");
}

#[tokio::test]
async fn branch_under_childless_u_has_no_run_to_target() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;
    seed_childless_u(&pool, &conv_id, MOCK_CONTINUATION_CONTENT).await;

    let spec = TreeSpec::new("branch_childless").pre_seeded_conv(&conv_id);
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    tree.assert_run_id_null("$root_user");
    tree.assert_child_count("$root_user", 0);
}

#[tokio::test]
async fn fork_rejects_childless_u_forking_point() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;
    seed_childless_u(&pool, &conv_id, MOCK_CONTINUATION_CONTENT).await;

    let spec =
        TreeSpec::new("fork_rej_childless").pre_seeded_conv(&conv_id).expect_fork_rejected("$root_user", "childless U");
    let forest = forest.grow(spec).await;

    let resp = forest.op_response("$root_user_fork_rejected_0").expect("the rejected fork op response is recorded");
    let err = resp["error"].as_str().unwrap_or_default();
    assert!(err.contains("childless U"), "names the actual leaf state (a childless U): {resp}");
    assert!(
        err.contains("not a divergence point"),
        "names why it is not a legal forking point (not a divergence point): {resp}"
    );
    assert!(err.contains("continue"), "names the escape hatch (`continue` to start it): {resp}");
}

/// Needs raw HTTP: the tree DSL's labelers reject an intermediate assistant
/// role (A1 sits mid-chain), and the DSL must not be hacked around.
#[tokio::test]
async fn fork_rejects_mid_run_a_forking_point() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;
    let client = &forest.client;
    let base_url = &forest.base_url;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;

    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": mock::trunc(1),
        "model_id": "mock-chat-v1",
        "tools": [],
        "generate_reasoning": true,
    });
    let lines = post_run_stream(client, &format!("{base_url}/"), &body).await;
    assert_eq!(lines.len(), 7, "the trunc(1) chat yields 7 lines (U, st, A1, N1, st, A2 + final): {lines:?}");

    let final_line =
        lines.iter().find(|l| l.get("new_messages").is_some()).expect("the final line carries new_messages");
    let new_messages = final_line["new_messages"].as_array().expect("new_messages is an array: {final_line}");
    assert_eq!(new_messages.len(), 4, "new_messages has 4 nodes (U, A1, N1, A2): {final_line}");
    let a1_id = new_messages[1]["id"].as_str().expect("A1 id is a string").to_string();
    let n1_id = new_messages[2]["id"].as_str().expect("N1 id is a string").to_string();
    assert_eq!(
        new_messages[1]["stop_reason"],
        serde_json::json!("max_tokens"),
        "A1 is the truncated run head: {new_messages:?}"
    );
    assert_eq!(
        new_messages[1]["run_id"], new_messages[2]["run_id"],
        "A1 and N1 share the run's run_id: {new_messages:?}"
    );

    let (status, text) = get_json_status(client, &format!("{base_url}/conversations/{conv_id}")).await;
    asserts::status(status, StatusCode::OK);
    let conv: serde_json::Value = serde_json::from_str(&text).expect("conversation body is valid JSON");
    let bvcv = conv["branch_viewed_child_variant"].clone();

    let (status, text) = post_json_status(
        client,
        &format!("{base_url}/conversations/{conv_id}/fork"),
        &serde_json::json!({
            "forking_point_id": a1_id,
            "branch_viewed_child_variant": bvcv,
        }),
    )
    .await;

    asserts::status(status, StatusCode::BAD_REQUEST);
    assert!(text.contains("not a run tail"), "the 400 names why the fork point is illegal: {text}");
    assert!(text.contains(&a1_id), "the 400 names the forking point: {text}");
    assert!(text.contains(&format!("r_{a1_id}")), "the 400 names the fork point's run group: {text}");
    assert!(text.contains(&n1_id), "the 400 names the later same-group member (the witness): {text}");
}

/// Insight-kind conversations are U-as-runs (see chat.rs persist_chat_unit0).
#[tokio::test]
async fn fork_rejects_u_whose_run_continues() {
    let forest = Forest::fresh().await;

    let spec = TreeSpec::new("fork_rej_u_run")
        .root_user("hi")
        .root_assy("first take")
        .root_kind("insight")
        .expect_fork_rejected("$root_user", "not a run tail");
    let forest = forest.grow(spec).await;

    let resp = forest.op_response("$root_user_fork_rejected_0").expect("the rejected fork op response is recorded");
    let err = resp["error"].as_str().unwrap_or_default();
    assert!(err.contains("not a run tail"), "names why the U is not a legal forking point: {resp}");

    let tree = forest.first_tree();
    tree.assert_same_run("$root_user", &["$root_notice"]);
}

#[tokio::test]
async fn fork_under_continuation_pause_clones_pending() {
    let forest = Forest::fresh().await;
    let pool = get_db_pool().await;

    let spec = TreeSpec::new("fork_pause")
        .root_user(mock::continuation(None))
        .root_tools(["ask_calibration"])
        .root_assy("ignored — the mock decides the reply")
        .fork("$root_assistant", "fork_pause_clone");
    let forest = forest.grow(spec).await;

    let fork_resp = forest.op_response("$root_assistant_fork_0").expect("the fork op response is recorded");
    let new_conv_id = fork_resp["id"].as_str().expect("the fork response has an id: {fork_resp}").to_string();

    let tree = forest.trees.get(&new_conv_id).expect("the forked conversation's tree is grown");
    assert_eq!(tree.ids_by_role("user").len(), 1, "the clone has one U node");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "the clone has one C node (the pending head)");
    let cloned_c_run_id: Option<String> = sqlx::query_scalar!(
        "SELECT run_id FROM conversation_messages WHERE conversation_id = ? AND role = 'tool_use'",
        &new_conv_id
    )
    .fetch_one(&pool)
    .await
    .expect("the cloned C node exists");
    assert!(
        cloned_c_run_id.is_some(),
        "the cloned C node carries the cloned run's run_id (resumable): {cloned_c_run_id:?}"
    );
}

#[tokio::test]
async fn fork_under_r_leaf_clones_pending() {
    let forest = Forest::fresh().await;

    let spec = TreeSpec::new("fork_r")
        .root_user(mock::native_tool(None))
        .root_tools(["query_sql"])
        .root_assy("poc final: []")
        .delete("$root_assistant", DeleteMode::Message)
        .fork("$root_tool_result_1", "fork_r_clone");
    let forest = forest.grow(spec).await;

    let fork_resp = forest.op_response("$root_tool_result_1_fork_0").expect("the fork op response is recorded");
    let new_conv_id = fork_resp["id"].as_str().expect("the fork response has an id: {fork_resp}").to_string();

    let tree = forest.trees.get(&new_conv_id).expect("the forked conversation's tree is grown");
    assert_eq!(tree.ids_by_role("user").len(), 1, "the clone has one U node");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "the clone has one C node");
    assert_eq!(tree.ids_by_role("tool_result").len(), 1, "the clone has one R node (the pending round)");
    let cloned_r = tree.messages.get(&tree.sole_id("tool_result")).expect("the cloned R node exists");
    assert!(
        cloned_r.run_id.is_some(),
        "the cloned R node carries the cloned run's run_id (resumable): {:?}",
        cloned_r.run_id
    );
}

#[tokio::test]
async fn delete_run_under_continuation_pause() {
    let forest = Forest::fresh().await;

    let spec = TreeSpec::new("del_pause")
        .root_user(mock::continuation(None))
        .root_tools(["ask_calibration"])
        .root_assy("ignored — the mock decides the reply")
        .delete("$root_assistant", DeleteMode::Single);
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    assert_eq!(tree.ids_by_role("tool_use").len(), 0, "the run subtree (the head C) is deleted");
    assert_eq!(tree.ids_by_role("user").len(), 1, "the U remains (now a childless leaf)");
}

#[tokio::test]
async fn delete_run_under_r_leaf() {
    let forest = Forest::fresh().await;

    let spec = TreeSpec::new("del_r")
        .root_user(mock::native_tool(None))
        .root_tools(["query_sql"])
        .root_assy("poc final: []")
        .delete("$root_assistant", DeleteMode::Message)
        .delete("$root_tool_result_1", DeleteMode::Single);
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    assert_eq!(tree.ids_by_role("tool_use").len(), 0, "the run subtree's head C is deleted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 0, "the run subtree's R node is deleted");
    assert_eq!(tree.ids_by_role("user").len(), 1, "the U remains (now a childless leaf)");
}

#[tokio::test]
async fn delete_childless_u_via_delete_message() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;
    seed_childless_u(&pool, &conv_id, MOCK_CONTINUATION_CONTENT).await;

    let spec = TreeSpec::new("del_childless").pre_seeded_conv(&conv_id).delete("$root_user", DeleteMode::Single);
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    assert_eq!(tree.ids_by_role("user").len(), 0, "the childless U is deleted (the conversation is now empty)");
}
