use sqlx::sqlite::SqlitePool;

use crate::testkit::mock;
use crate::testkit::{
    asserts, get_db_pool, post_continue, post_run_stream, seed_conversation, BranchCtx, Forest, Tree,
};

fn bvcv_map(u_id: &str) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    m.insert(u_id.to_string(), serde_json::json!(1));
    serde_json::Value::Object(m)
}

async fn stop_reasons_by_role(pool: &SqlitePool, conv_id: &str, role: &str) -> Vec<Option<String>> {
    sqlx::query_scalar!(
        "SELECT stop_reason FROM conversation_messages WHERE conversation_id = ? AND role = ?",
        conv_id,
        role
    )
    .fetch_all(pool)
    .await
    .expect("query the role's stop reasons")
}

#[tokio::test]
async fn single_truncation_auto_continues_to_terminal_a() {
    let forest = Forest::fresh().await;
    let client = &forest.client;
    let base_url = &forest.base_url;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;

    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": mock::trunc(1),
        "model_id": "mock-chat-v1",
        "tools": [],
        "generate_reasoning": true,
    });

    let lines = post_run_stream(client, &format!("{base_url}/"), &body).await;

    assert_eq!(lines.len(), 7, "exactly 7 lines (U, st, A1, N1, st, A2 + final): {lines:?}");
    for i in [0usize, 2, 3, 5] {
        assert_eq!(lines[i]["type"], "message", "line {i} is a relayed message line: {lines:?}");
    }
    for i in [1usize, 4] {
        assert_eq!(lines[i]["type"], "status", "line {i} is a status line: {lines:?}");
        assert_eq!(lines[i]["stage"], "started", "line {i} is the started stage: {lines:?}");
    }
    assert!(lines[6].get("type").is_none(), "line 6 is the final (type-less) line: {lines:?}");

    assert_eq!(lines[0]["message"]["role"], "user", "line 0 is U: {lines:?}");
    assert_eq!(lines[2]["message"]["role"], "assistant", "line 2 is the truncated A1: {lines:?}");
    assert_eq!(lines[3]["message"]["role"], "synthetic", "line 3 is the truncation notice N1: {lines:?}");
    assert_eq!(lines[5]["message"]["role"], "assistant", "line 5 is the terminal A2: {lines:?}");

    let final_line = &lines[6];
    let new_messages = final_line["new_messages"].as_array().expect("new_messages is an array: {final_line}");
    assert_eq!(new_messages.len(), 4, "new_messages has 4 nodes (U, A1, N1, A2): {final_line}");

    let u_id = new_messages[0]["id"].as_str().expect("U id is a string");
    assert_eq!(new_messages[0]["role"], "user");
    assert!(new_messages[0]["stop_reason"].is_null(), "U carries NULL stop_reason: {new_messages:?}");

    let a1_id = new_messages[1]["id"].as_str().expect("A1 id is a string");
    assert_eq!(new_messages[1]["role"], "assistant");
    assert_eq!(new_messages[1]["stop_reason"], "max_tokens", "A1 is truncated (max_tokens): {new_messages:?}");
    assert_eq!(new_messages[1]["parent_message_id"], *u_id, "A1's parent is U: {new_messages:?}");
    assert_eq!(new_messages[1]["variant"], 1, "A1 (the head) is variant 1 under U: {new_messages:?}");

    let n1_id = new_messages[2]["id"].as_str().expect("N1 id is a string");
    assert_eq!(new_messages[2]["role"], "synthetic");
    assert!(new_messages[2]["stop_reason"].is_null(), "N1 carries NULL stop_reason: {new_messages:?}");
    assert_eq!(new_messages[2]["parent_message_id"], *a1_id, "N1's parent is the truncated A1: {new_messages:?}");
    assert_eq!(new_messages[2]["variant"], 0, "N1 (run-internal) is variant 0: {new_messages:?}");

    assert_eq!(new_messages[3]["role"], "assistant");
    assert_eq!(new_messages[3]["stop_reason"], "end_turn", "A2 is terminal (end_turn): {new_messages:?}");
    assert_eq!(new_messages[3]["parent_message_id"], *n1_id, "A2's parent is the notice N1: {new_messages:?}");
    assert_eq!(new_messages[3]["variant"], 0, "A2 (run-internal) is variant 0: {new_messages:?}");

    let run_id = format!("r_{a1_id}");
    for i in 1..4 {
        assert_eq!(new_messages[i]["run_id"], run_id, "run member {i} shares the run's run_id: {new_messages:?}");
    }

    for (i, &line_i) in [0usize, 2, 3, 5].iter().enumerate() {
        assert_eq!(
            lines[line_i]["message"], new_messages[i],
            "relay line {line_i} is byte-equivalent to new_messages[{i}]"
        );
    }

    assert_eq!(
        final_line["assistant_message_id"], new_messages[3]["id"],
        "the final leaf is the terminal A2: {final_line}"
    );
    assert_eq!(
        final_line["reply"], "mock truncation completed after 1 truncated turn(s)",
        "the reply is the complete turn's text: {final_line}"
    );

    let n1_content = new_messages[2]["content"].as_array().expect("N1 content is a block array: {new_messages:?}");
    assert_eq!(n1_content.len(), 1, "N1 carries exactly one text block: {n1_content:?}");
    assert_eq!(n1_content[0]["type"], "text");
    assert!(
        n1_content[0]["text"].as_str().unwrap_or_default().contains("truncated by the token limit"),
        "N1 carries the shared truncation-notice body: {n1_content:?}"
    );

    let tree = Tree::from_api(client, base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("assistant").len(), 2, "two A nodes (truncated + terminal)");
    assert_eq!(tree.ids_by_role("synthetic").len(), 1, "one truncation notice");
    let a_reasons = stop_reasons_by_role(&pool, &conv_id, "assistant").await;
    assert_eq!(a_reasons.len(), 2, "two A stop_reasons");
    let a_reasons = a_reasons.iter().map(|r| r.as_deref().unwrap_or_default()).collect::<Vec<_>>();
    assert!(a_reasons.contains(&"max_tokens"), "the head A is max_tokens: {a_reasons:?}");
    assert!(a_reasons.contains(&"end_turn"), "the terminal A is end_turn: {a_reasons:?}");
}

#[tokio::test]
async fn truncation_exhausting_the_cap_stops_at_truncated_leaf() {
    let forest = Forest::fresh().await;
    let client = &forest.client;
    let base_url = &forest.base_url;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;

    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": mock::trunc(4),
        "model_id": "mock-chat-v1",
        "tools": [],
        "generate_reasoning": true,
    });

    let lines = post_run_stream(client, &format!("{base_url}/"), &body).await;

    assert_eq!(lines.len(), 13, "exactly 13 lines (U + 4 st + A1-N3 with notices + A4 + final): {lines:?}");
    for i in [0usize, 2, 3, 5, 6, 8, 9, 11] {
        assert_eq!(lines[i]["type"], "message", "line {i} is a relayed message line: {lines:?}");
    }
    for i in [1usize, 4, 7, 10] {
        assert_eq!(lines[i]["type"], "status", "line {i} is a status line: {lines:?}");
        assert_eq!(lines[i]["stage"], "started", "line {i} is the started stage: {lines:?}");
    }
    assert!(lines[12].get("type").is_none(), "line 12 is the final (type-less) line: {lines:?}");

    let final_line = &lines[12];
    let new_messages = final_line["new_messages"].as_array().expect("new_messages is an array: {final_line}");
    assert_eq!(new_messages.len(), 8, "new_messages has 8 nodes (U + 4 A + 3 notices): {final_line}");

    let roles: Vec<&str> = new_messages.iter().map(|m| m["role"].as_str().unwrap_or_default()).collect();
    assert_eq!(
        roles,
        vec!["user", "assistant", "synthetic", "assistant", "synthetic", "assistant", "synthetic", "assistant"],
        "the chain is U, A1, N1, A2, N2, A3, N3, A4: {new_messages:?}"
    );

    let a4 = &new_messages[7];
    assert_eq!(a4["role"], "assistant");
    assert_eq!(
        a4["stop_reason"], "max_tokens",
        "the capped run stops at a truncated A leaf (max_tokens): {final_line}"
    );
    assert_eq!(final_line["assistant_message_id"], a4["id"], "the final leaf is the truncated A4: {final_line}");
    assert_eq!(
        final_line["reply"], "mock truncated turn 3 (partial — the token limit ended it mid-thought)",
        "the reply is the capped truncated turn's partial text: {final_line}"
    );

    for i in [1usize, 3, 5, 7] {
        assert_eq!(new_messages[i]["stop_reason"], "max_tokens", "A node {i} is truncated: {new_messages:?}");
    }
    for i in [2usize, 4, 6] {
        assert!(new_messages[i]["stop_reason"].is_null(), "notice {i} carries NULL stop_reason: {new_messages:?}");
    }

    let tree = Tree::from_api(client, base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("assistant").len(), 4, "four A nodes");
    assert_eq!(tree.ids_by_role("synthetic").len(), 3, "three truncation notices");
    let a_reasons = stop_reasons_by_role(&pool, &conv_id, "assistant").await;
    assert_eq!(a_reasons.len(), 4, "four A stop_reasons");
    assert!(
        a_reasons.iter().all(|r| r.as_deref() == Some("max_tokens")),
        "all four A nodes are truncated (max_tokens): {a_reasons:?}"
    );
}

#[tokio::test]
async fn continue_resumes_capped_truncated_leaf_to_terminal_a() {
    let forest = Forest::fresh().await;
    let client = &forest.client;
    let base_url = &forest.base_url;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;

    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": mock::trunc(4),
        "model_id": "mock-chat-v1",
        "tools": [],
        "generate_reasoning": true,
    });
    let lines = post_run_stream(client, &format!("{base_url}/"), &body).await;
    assert_eq!(lines.len(), 13, "the capped chat run yields 13 lines (9 message/final + 4 status): {lines:?}");
    let tree = Tree::from_api(client, base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("assistant").len(), 4, "four capped A nodes after the chat run");
    assert_eq!(tree.ids_by_role("synthetic").len(), 3, "three notices after the chat run");

    let u_id = tree.sole_id("user");
    let a_head_id = tree.sole_head_id("assistant");
    let run_id = format!("r_{a_head_id}");
    let bvcv = bvcv_map(&u_id);

    let continue_body = serde_json::json!({
        "run_id": run_id,
        "tools": [],
        "generate_reasoning": true,
        "branch_viewed_child_variant": bvcv,
    });
    let resp = post_continue::<serde_json::Value>(
        client,
        &format!("{base_url}/conversations/{conv_id}/continue"),
        &continue_body,
    )
    .await;

    asserts::field(&resp, "/completed", &serde_json::json!(true));
    asserts::field(&resp, "/run_id", &serde_json::json!(run_id));
    asserts::field(&resp, "/conversation_id", &serde_json::json!(conv_id));
    asserts::field(&resp, "/reply", &serde_json::json!("mock truncation completed after 4 truncated turn(s)"));
    asserts::field(&resp, "/final_leaf/role", &serde_json::json!("assistant"));
    asserts::field(&resp, "/final_leaf/stop_reason", &serde_json::json!("end_turn"));

    let new = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new.len(), 2, "new_messages has 2 nodes (N4, A5): {resp}");
    asserts::field(&resp, "/new_messages/0/role", &serde_json::json!("synthetic"));
    assert!(new[0]["stop_reason"].is_null(), "N4 carries NULL stop_reason: {resp}");
    asserts::field(&resp, "/new_messages/1/role", &serde_json::json!("assistant"));
    asserts::field(&resp, "/new_messages/1/stop_reason", &serde_json::json!("end_turn"));
    asserts::field(&resp, "/new_messages/1/id", &resp["final_leaf"]["id"]);

    let tree = Tree::from_api(client, base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("assistant").len(), 5, "five A nodes (capped four + terminal)");
    assert_eq!(tree.ids_by_role("synthetic").len(), 4, "four notices (capped three + N4)");
    let a_reasons = stop_reasons_by_role(&pool, &conv_id, "assistant").await;
    assert_eq!(a_reasons.len(), 5, "five A stop_reasons");
    let end_turns = a_reasons.iter().filter(|r| r.as_deref() == Some("end_turn")).count();
    let max_tokens = a_reasons.iter().filter(|r| r.as_deref() == Some("max_tokens")).count();
    assert_eq!(end_turns, 1, "exactly one terminal A (end_turn): {a_reasons:?}");
    assert_eq!(max_tokens, 4, "the four capped A nodes remain max_tokens: {a_reasons:?}");
}

#[tokio::test]
async fn continue_resumes_capped_length_truncated_leaf_to_terminal_a() {
    let forest = Forest::fresh().await;
    let client = &forest.client;
    let base_url = &forest.base_url;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;

    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": mock::trunc_len(4),
        "model_id": "mock-chat-v1",
        "tools": [],
        "generate_reasoning": true,
    });
    let lines = post_run_stream(client, &format!("{base_url}/"), &body).await;
    assert_eq!(lines.len(), 13, "the capped chat run yields 13 lines (9 message/final + 4 status): {lines:?}");
    let tree = Tree::from_api(client, base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("assistant").len(), 4, "four capped A nodes after the chat run");
    assert_eq!(tree.ids_by_role("synthetic").len(), 3, "three notices after the chat run");

    // The leaf is identified structurally (the childless A), not by created_at,
    // which need not be strictly monotonic.
    let leaf_id: String = sqlx::query_scalar!(
        "SELECT id FROM conversation_messages
         WHERE conversation_id = ? AND role = 'assistant'
           AND id NOT IN (SELECT parent_message_id FROM conversation_messages WHERE conversation_id = ? AND parent_message_id IS NOT NULL)
         LIMIT 1",
        conv_id,
        conv_id
    )
    .fetch_one(&pool)
    .await
    .expect("the conversation has a childless assistant leaf (the capped A)");
    assert_eq!(tree.ids_by_role("assistant").len(), 4, "four capped A nodes");

    let leaf_stop_reason: Option<String> =
        sqlx::query_scalar!("SELECT stop_reason FROM conversation_messages WHERE id = ?", leaf_id)
            .fetch_one(&pool)
            .await
            .expect("the capped leaf row exists");
    assert_eq!(leaf_stop_reason.as_deref(), Some("length"), "the capped leaf is length-truncated");

    let leaf_role: String = sqlx::query_scalar!("SELECT role FROM conversation_messages WHERE id = ?", leaf_id)
        .fetch_one(&pool)
        .await
        .expect("the capped leaf row exists");
    assert_eq!(leaf_role, "assistant", "the truncated leaf is an A");

    let child_count: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE parent_message_id = ?", leaf_id)
            .fetch_one(&pool)
            .await
            .expect("count the leaf's children");
    assert_eq!(child_count, 0, "the capped leaf is childless (a leaf, resumable)");

    let u_id = tree.sole_id("user");
    let a_head_id = tree.sole_head_id("assistant");
    let run_id = format!("r_{a_head_id}");
    let bvcv = bvcv_map(&u_id);

    let continue_body = serde_json::json!({
        "run_id": run_id,
        "tools": [],
        "generate_reasoning": true,
        "branch_viewed_child_variant": bvcv,
    });
    let resp = post_continue::<serde_json::Value>(
        client,
        &format!("{base_url}/conversations/{conv_id}/continue"),
        &continue_body,
    )
    .await;

    asserts::field(&resp, "/completed", &serde_json::json!(true));
    asserts::field(&resp, "/run_id", &serde_json::json!(run_id));
    asserts::field(&resp, "/conversation_id", &serde_json::json!(conv_id));
    asserts::field(&resp, "/reply", &serde_json::json!("mock truncation completed after 4 truncated turn(s)"));
    asserts::field(&resp, "/final_leaf/role", &serde_json::json!("assistant"));
    asserts::field(&resp, "/final_leaf/stop_reason", &serde_json::json!("end_turn"));

    let new = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new.len(), 2, "new_messages has 2 nodes (N4, A5): {resp}");
    asserts::field(&resp, "/new_messages/0/role", &serde_json::json!("synthetic"));
    assert!(new[0]["stop_reason"].is_null(), "N4 carries NULL stop_reason: {resp}");
    asserts::field(&resp, "/new_messages/1/role", &serde_json::json!("assistant"));
    asserts::field(&resp, "/new_messages/1/stop_reason", &serde_json::json!("end_turn"));
    asserts::field(&resp, "/new_messages/1/id", &resp["final_leaf"]["id"]);

    let tree = Tree::from_api(client, base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("assistant").len(), 5, "five A nodes (capped four + terminal)");
    assert_eq!(tree.ids_by_role("synthetic").len(), 4, "four notices (capped three + N4)");
    let a_reasons = stop_reasons_by_role(&pool, &conv_id, "assistant").await;
    assert_eq!(a_reasons.len(), 5, "five A stop_reasons");
    let end_turns = a_reasons.iter().filter(|r| r.as_deref() == Some("end_turn")).count();
    let length = a_reasons.iter().filter(|r| r.as_deref() == Some("length")).count();
    assert_eq!(end_turns, 1, "exactly one terminal A (end_turn): {a_reasons:?}");
    assert_eq!(length, 4, "the four capped A nodes remain length: {a_reasons:?}");
}

#[tokio::test]
async fn clean_run_stop_reason_invariants() {
    let forest = Forest::fresh().await;
    let client = &forest.client;
    let base_url = &forest.base_url;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;

    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": mock::native_tool(None),
        "model_id": "mock-chat-v1",
        "tools": ["query_sql"],
        "generate_reasoning": true,
    });

    let lines = post_run_stream(client, &format!("{base_url}/"), &body).await;

    assert_eq!(lines.len(), 7, "exactly 7 lines (U, st, C, R, st, A + final): {lines:?}");
    for i in [0usize, 2, 3, 5] {
        assert_eq!(lines[i]["type"], "message", "line {i} is a relayed message line: {lines:?}");
    }
    for i in [1usize, 4] {
        assert_eq!(lines[i]["type"], "status", "line {i} is a status line: {lines:?}");
        assert_eq!(lines[i]["stage"], "started", "line {i} is the started stage: {lines:?}");
    }
    assert!(lines[6].get("type").is_none(), "line 6 is the final (type-less) line: {lines:?}");

    let final_line = &lines[6];
    let new_messages = final_line["new_messages"].as_array().expect("new_messages is an array: {final_line}");
    assert_eq!(new_messages.len(), 4, "new_messages has 4 nodes (U, C, R, A): {final_line}");
    assert_eq!(new_messages[0]["role"], "user", "new_messages[0] is U: {final_line}");
    assert_eq!(new_messages[1]["role"], "tool_use", "new_messages[1] is C: {final_line}");
    assert_eq!(new_messages[2]["role"], "tool_result", "new_messages[2] is R: {final_line}");
    assert_eq!(new_messages[3]["role"], "assistant", "new_messages[3] is A: {final_line}");

    assert_eq!(new_messages[3]["stop_reason"], "end_turn", "the terminal A carries end_turn: {final_line}");
    for (i, node) in new_messages.iter().enumerate().take(3) {
        assert!(node["stop_reason"].is_null(), "node {i} ({}) carries NULL stop_reason: {final_line}", node["role"]);
    }

    for (i, &line_i) in [0usize, 2, 3, 5].iter().enumerate() {
        assert_eq!(
            lines[line_i]["message"], new_messages[i],
            "relay line {line_i} is byte-equivalent to new_messages[{i}]"
        );
    }

    let a_reasons = stop_reasons_by_role(&pool, &conv_id, "assistant").await;
    assert_eq!(a_reasons.len(), 1, "one terminal A");
    assert_eq!(a_reasons[0].as_deref(), Some("end_turn"), "the terminal A is end_turn");
}
