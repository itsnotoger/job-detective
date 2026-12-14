use super::*;
use crate::testkit::mock;
use crate::testkit::seed_conversation;
use crate::testkit::{Forest, ForestGrow, TreeSpec};

#[tokio::test]
async fn branch_status_line_carries_the_provisional_node_and_promotes_on_completion() {
    let forest = Forest::fresh().await;

    let spec = TreeSpec::new("provisional_node_lifecycle").root_user("hello").root_assy("mock: hello");
    let forest = forest.grow(spec).await;
    let tree = forest.first_tree();
    let conv_id = tree.conversation_id.clone();
    let u_id = tree.sole_id("user");
    let head_id = tree.sole_head_id("assistant");
    let run_id = format!("r_{head_id}");
    let bvcv: serde_json::Value = serde_json::Map::from_iter(
        tree.branch_viewed_child_variant.iter().map(|(k, v)| (k.clone(), serde_json::json!(v))),
    )
    .into();

    let branch_body = serde_json::json!({
        "run_id": run_id,
        "generate_reasoning": true,
        "branch_viewed_child_variant": bvcv,
    });
    let branch_lines =
        post_run_stream(&forest.client, &format!("{}/conversations/{}/branch", forest.base_url, conv_id), &branch_body)
            .await;
    assert_eq!(branch_lines.len(), 3, "exactly 3 lines (status, head A + final): {branch_lines:?}");

    let status_line = &branch_lines[0];
    assert_eq!(status_line["type"], "status", "line 0 is the status line: {status_line}");
    assert_eq!(status_line["stage"], "started", "line 0 is the started stage: {status_line}");
    assert_eq!(status_line["seq"], 1, "the status line is seq 1: {status_line}");
    let node = &status_line["node"];
    assert!(node.is_object(), "the status line carries the provisional node: {status_line}");
    let node_id = node["id"].as_str().expect("the provisional node's id: {node}");
    assert_eq!(node["provisional"], true, "the provisional node is flagged: {node}");
    assert_eq!(node["role"], "assistant", "a quiet branch's provisional node is the head slot (assistant): {node}");
    assert_eq!(
        node["parent_message_id"],
        u_id.to_string(),
        "the provisional node hangs off the U (the branch point): {node}"
    );
    assert_eq!(node["variant"], 2, "the provisional node is the next variant under the U (2): {node}");
    assert_eq!(
        node["run_id"],
        format!("r_{node_id}"),
        "the provisional node carries the new branch run's run_id (r_<its own id>): {node}"
    );

    let head_line = &branch_lines[1];
    assert_eq!(head_line["type"], "message", "line 1 is a relayed message line: {head_line}");
    assert_eq!(head_line["message"]["role"], "assistant", "line 1 is the head A: {head_line}");
    assert_eq!(head_line["seq"], 2, "the head A is seq 2: {head_line}");
    assert_eq!(
        head_line["message"]["id"], node["id"],
        "the id-match: the promoted head's id == the provisional node's id: {head_line} vs {node}"
    );
    assert_eq!(
        head_line["message"]["provisional"], false,
        "promotion clears the provisional flag on the relayed head: {head_line}"
    );

    let branch_final = &branch_lines[2];
    assert!(branch_final.get("type").is_none(), "line 2 is the final (type-less) line: {branch_final}");
    assert_eq!(branch_final["seq"], 3, "the final line is seq 3: {branch_final}");
    assert_eq!(
        branch_final["variant"], 2,
        "the branch final line carries the new branch's variant (2): {branch_final}"
    );
    assert_eq!(
        branch_final["assistant_message_id"], node["id"],
        "the branch head id == the provisional node's id: {branch_final} vs {node}"
    );

    let tree2 = Tree::from_api(&forest.client, &forest.base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert!(!tree2.provisional(node_id), "the head is promoted (provisional=false) in the view");
    assert_eq!(tree2.messages.get(node_id).unwrap().variant, 2, "the head is variant 2 in the view");
}

#[tokio::test]
async fn mid_generation_get_carries_the_provisional_head_and_promotion_recommits_the_same_id() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "provisional_node").await;

    let mut mf = start_mid_flight_branch(&client, &conv_id, &base_url).await;

    let (status, view) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    asserts::status(status, StatusCode::OK);
    assert!(
        view["active_generation_seq"].is_u64(),
        "the mid-flight snapshot reports an ACTIVE generation (the 0125 reload window), not idle: {view}"
    );
    let provisional = view["messages"]
        .as_array()
        .expect("the view carries the messages: {view}")
        .iter()
        .find(|m| m["id"].as_str() == Some(mf.node_id.as_str()))
        .unwrap_or_else(|| panic!("the mid-flight snapshot carries the provisional node: {view}"));
    assert_eq!(
        provisional["role"].as_str(),
        Some("assistant"),
        "the provisional node is the head slot (assistant) in the snapshot: {provisional}"
    );
    assert_eq!(
        provisional["provisional"], true,
        "the provisional node is FLAGGED in the mid-flight snapshot: {provisional}"
    );
    assert!(
        provisional["content"].as_array().is_some_and(|a| a.is_empty()),
        "the provisional node is EMPTY (no final content yet) in the snapshot: {provisional}"
    );
    assert_eq!(
        provisional["parent_message_id"].as_str(),
        Some(mf.u_id.as_str()),
        "the provisional node hangs off the U (the branch point) in the snapshot: {provisional}"
    );
    assert_eq!(
        provisional["variant"].as_i64(),
        Some(mf.variant),
        "the provisional node is the head-slot variant in the snapshot: {provisional}"
    );
    assert_eq!(
        provisional["run_id"].as_str(),
        Some(mf.run_id.as_str()),
        "the provisional node carries the branch run's run_id in the snapshot: {provisional}"
    );

    let head_line = next_line(&mut mf.resp, &mut mf.buf).await.expect("the promoted head is relayed");
    assert_eq!(head_line["type"].as_str(), Some("message"), "the head is a relayed message line: {head_line}");
    assert_eq!(
        head_line["message"]["id"].as_str(),
        Some(mf.node_id.as_str()),
        "the WIRE CONTRACT: the promoted head's id == the provisional node's id (the same-id in-place update): {head_line} vs {node_id}",
        node_id = mf.node_id
    );
    assert_eq!(
        head_line["message"]["provisional"], false,
        "promotion CLEARS the provisional flag on the relayed head: {head_line}"
    );
    assert_eq!(head_line["message"]["role"].as_str(), Some("assistant"), "the promoted head is assistant: {head_line}");
    assert!(
        head_line["message"]["content"].as_array().is_some_and(|a| !a.is_empty()),
        "the relayed head carries the FINAL (non-empty) content, not the empty provisional: {head_line}"
    );

    let final_line = next_line(&mut mf.resp, &mut mf.buf).await.expect("the final BranchResponse is relayed");
    assert!(final_line.get("type").is_none(), "the final line is type-less: {final_line}");
    assert_eq!(
        final_line["assistant_message_id"].as_str(),
        Some(mf.node_id.as_str()),
        "the final line carries the head id (== the provisional node's id): {final_line} vs {node_id}",
        node_id = mf.node_id
    );
    assert!(next_line(&mut mf.resp, &mut mf.buf).await.is_none(), "the stream ends after the final line");

    let (status, view) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    asserts::status(status, StatusCode::OK);
    let head_node = view["messages"]
        .as_array()
        .expect("the view carries the messages: {view}")
        .iter()
        .find(|m| m["id"].as_str() == Some(mf.node_id.as_str()))
        .expect("the head node is in the view: {view}");
    assert_eq!(head_node["provisional"], false, "the head is promoted (provisional=false) in the DB: {head_node}");
    assert!(
        head_node["content"].as_array().is_some_and(|a| !a.is_empty()),
        "the head carries the FINAL content in the DB: {head_node}"
    );
}

#[tokio::test]
async fn branch_provisional_node_rolls_back_on_stop() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "provisional_node").await;

    let chat_lines = post_run_stream(
        &client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": mock::hang(),
            "model_id": "mock-chat-v1",
            "generate_reasoning": true,
        }),
    )
    .await;
    let chat_final = chat_lines
        .iter()
        .find(|l| l.get("type").is_none())
        .expect("the chat completes with a final line: {chat_lines:?}");
    let head_id =
        chat_final["assistant_message_id"].as_str().expect("the chat final line carries the head A id: {chat_final}");
    let run_id = format!("r_{head_id}");
    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    let u_id = tree.sole_id("user");

    let branch_body = serde_json::json!({
        "run_id": run_id,
        "generate_reasoning": true,
        "branch_viewed_child_variant": chat_final["branch_viewed_child_variant"],
    });
    let mut branch = client
        .post(format!("{base_url}/conversations/{conv_id}/branch"))
        .header("content-type", "application/json")
        .body(branch_body.to_string())
        .send()
        .await
        .expect("the branch request succeeds");
    asserts::status(branch.status(), StatusCode::OK);
    let mut buf: Vec<u8> = Vec::new();

    let status_line = next_line(&mut branch, &mut buf).await.expect("the branch relays its status line");
    assert_eq!(status_line["type"], "status", "line 0 is the status line: {status_line}");
    assert_eq!(status_line["stage"], "started", "line 0 is the started stage: {status_line}");
    assert_eq!(status_line["seq"], 1, "the status line is seq 1: {status_line}");
    let node_id = status_line["node"]["id"]
        .as_str()
        .expect("the status line carries the provisional node's id: {status_line}")
        .to_string();
    assert_eq!(status_line["node"]["provisional"], true, "the provisional node is flagged: {status_line}");

    let provisional_count: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ? AND provisional = 1", &node_id)
            .fetch_one(&pool)
            .await
            .expect("the provisional count query runs");
    assert_eq!(provisional_count, 1, "the provisional node is persisted mid-flight: {node_id}");

    let (status, text) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/stop"), &serde_json::json!({})).await;
    asserts::status(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&text).expect("the stop response is JSON"),
        serde_json::json!({ "status": "stopped", "conversation_id": conv_id }),
        "the stop response confirms the stop: {text}"
    );

    let stopped_line = next_line(&mut branch, &mut buf).await.expect("the stopped line is relayed");
    assert_eq!(stopped_line["type"], "stopped", "the terminal line is `stopped`: {stopped_line}");
    assert!(
        next_line(&mut branch, &mut buf).await.is_none(),
        "the stream ends after the stopped line (the channel closed on task exit)"
    );

    let remaining: i64 = sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ?", &node_id)
        .fetch_one(&pool)
        .await
        .expect("the remaining-count query runs");
    assert_eq!(remaining, 0, "the provisional node is deleted after the rollback: {node_id}");

    let u_bvcv: i64 =
        sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?", u_id)
            .fetch_one(&pool)
            .await
            .expect("the U's bvcv query runs");
    assert_eq!(u_bvcv, 1, "the U's stored bvcv clamps to the max survivor (1) after the rollback: {u_bvcv}");

    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("user").len(), 1, "U is committed");
    assert_eq!(
        tree.ids_by_role("assistant").len(),
        1,
        "only the chat head A is committed (the provisional was rolled back)"
    );
    assert_eq!(tree.ids_by_role("synthetic").len(), 0, "no synthetic row (a quiet branch)");
    assert_eq!(tree.ids_by_role("tool_use").len(), 0, "no tool node is committed");
    assert_eq!(tree.ids_by_role("tool_result").len(), 0, "no result node is committed");
}

#[tokio::test]
async fn rollback_repacks_to_the_source_not_the_max_survivor() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "provisional_node").await;

    let chat_lines = post_run_stream(
        &client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": mock::hang(),
            "model_id": "mock-chat-v1",
            "generate_reasoning": true,
        }),
    )
    .await;
    let chat_final = chat_lines
        .iter()
        .find(|l| l.get("type").is_none())
        .expect("the chat completes with a final line: {chat_lines:?}");
    let head_id = chat_final["assistant_message_id"].as_str().expect("the head A_1 id: {chat_final}").to_string();
    let run_id = format!("r_{head_id}");
    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    let u_id = tree.sole_id("user");

    let branch1_body = serde_json::json!({
        "run_id": run_id,
        "generate_reasoning": true,
        "branch_viewed_child_variant": chat_final["branch_viewed_child_variant"],
    });
    let branch1_lines =
        post_run_stream(&client, &format!("{base_url}/conversations/{conv_id}/branch"), &branch1_body).await;
    let branch1_final = branch1_lines
        .iter()
        .find(|l| l.get("type").is_none())
        .expect("the first branch completes with a final line: {branch1_lines:?}");
    let a2_id = branch1_final["assistant_message_id"].as_str().expect("the head A_2 id: {branch1_final}").to_string();
    assert_ne!(a2_id, head_id, "the first branch created a NEW head (A_2), distinct from A_1: {a2_id} vs {head_id}");

    let u_bvcv_after_branch1: i64 =
        sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?", u_id)
            .fetch_one(&pool)
            .await
            .expect("the U's bvcv query runs");
    assert_eq!(
        u_bvcv_after_branch1, 2,
        "after the first branch the U's stored bvcv is 2 (A_2, the max survivor): {u_bvcv_after_branch1}"
    );

    let branch2_body = serde_json::json!({
        "run_id": run_id,
        "generate_reasoning": true,
        "branch_viewed_child_variant": serde_json::json!({ u_id.clone(): 1 }),
    });
    let mut branch2 = client
        .post(format!("{base_url}/conversations/{conv_id}/branch"))
        .header("content-type", "application/json")
        .body(branch2_body.to_string())
        .send()
        .await
        .expect("the second branch request succeeds");
    asserts::status(branch2.status(), StatusCode::OK);
    let mut buf: Vec<u8> = Vec::new();
    let status_line = next_line(&mut branch2, &mut buf).await.expect("the second branch relays its status line");
    assert_eq!(status_line["type"], "status", "line 0 is the status line: {status_line}");
    assert_eq!(status_line["stage"], "started", "line 0 is the started stage: {status_line}");
    let provisional_id =
        status_line["node"]["id"].as_str().expect("the provisional node's id: {status_line}").to_string();
    let provisional_variant =
        status_line["node"]["variant"].as_i64().expect("the provisional node's variant: {status_line}");
    assert_eq!(provisional_variant, 3, "the second branch's provisional node is the next variant (3): {status_line}");

    let source_variant: Option<i64> =
        sqlx::query_scalar!("SELECT source_variant FROM conversation_messages WHERE id = ?", &provisional_id)
            .fetch_one(&pool)
            .await
            .expect("the source_variant query runs");
    assert_eq!(
        source_variant,
        Some(1),
        "the provisional node's source_variant is 1 (the source sibling A_1, not the max survivor A_2): {source_variant:?}"
    );

    let u_bvcv_mid: i64 =
        sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?", u_id)
            .fetch_one(&pool)
            .await
            .expect("the U's bvcv query runs");
    assert_eq!(
        u_bvcv_mid, 3,
        "mid-flight the U's stored bvcv is re-pointed to the provisional's variant (3): {u_bvcv_mid}"
    );

    let (status, _text) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/stop"), &serde_json::json!({})).await;
    asserts::status(status, StatusCode::OK);
    let stopped_line = next_line(&mut branch2, &mut buf).await.expect("the stopped line is relayed");
    assert_eq!(stopped_line["type"], "stopped", "the terminal line is `stopped`: {stopped_line}");
    assert!(
        next_line(&mut branch2, &mut buf).await.is_none(),
        "the stream ends after the stopped line (the channel closed on task exit)"
    );

    let remaining: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ?", &provisional_id)
            .fetch_one(&pool)
            .await
            .expect("the remaining-count query runs");
    assert_eq!(remaining, 0, "the provisional node is deleted after the rollback: {provisional_id}");

    let u_bvcv_final: i64 =
        sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?", u_id)
            .fetch_one(&pool)
            .await
            .expect("the U's bvcv query runs");
    assert_eq!(
        u_bvcv_final, 1,
        "the U's stored bvcv re-packs to the source (1, A_1), not the max survivor (2, A_2): {u_bvcv_final}"
    );

    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("user").len(), 1, "U is committed");
    assert_eq!(
        tree.ids_by_role("assistant").len(),
        2,
        "A_1 and A_2 are committed (the provisional A_3 was rolled back)"
    );
}
