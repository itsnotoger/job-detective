use reqwest::StatusCode;

use crate::testkit::mock;
use crate::testkit::{
    asserts, delete_row, get_db_pool, list_library, matching_rows, seed_childless_u, seed_content_blocks,
    seed_conversation, ContinueAnswer, DeleteMode, Forest, ForestGrow, TreeSpec, MOCK_CONTINUATION_CONTENT,
};

const CONT_Q_1_1: &str = "mock continuation question (pause 1/1 of the run)";
const CONT_Q_1_2: &str = "mock continuation question (pause 1/2 of the run)";
const CONT_Q_2_2: &str = "mock continuation question (pause 2/2 of the run)";
const MIXED_Q: &str = "mock mixed-turn continuation question";

#[tokio::test]
async fn continue_resume_completes_at_continuation_point() {
    let forest = Forest::fresh().await;

    let spec = TreeSpec::new("resume_complete")
        .root_user(mock::continuation(None))
        .root_tools(["ask_calibration"])
        .root_assy("ignored — the mock decides the reply")
        .continue_with(
            "$root_assistant",
            ContinueAnswer { tool_use_id: "mock_tu_1".to_string(), content: "42".to_string() },
            vec!["ask_calibration".to_string()],
        );
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    let conv_id = tree.conversation_id.clone();
    let head_id = tree.sole_head_id("tool_use");
    let run_id = format!("r_{head_id}");

    let resp = forest.op_response("continue_0").expect("the continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(true));
    asserts::field(resp, "/run_id", &serde_json::json!(run_id));
    asserts::field(resp, "/conversation_id", &serde_json::json!(conv_id));
    let list = list_library(&forest.client, &forest.base_url).await;
    let rows = matching_rows(&list, CONT_Q_1_1, "42");
    assert_eq!(rows.len(), 1, "exactly one library row for (question, answer): {rows:?}");
    let row_id = rows[0]["id"].as_str().expect("the library row carries an id").to_string();
    asserts::field(
        resp,
        "/reply",
        &serde_json::json!(format!("mock continuation completed: 42\n(question_id: {row_id})")),
    );
    asserts::field(resp, "/final_leaf/role", &serde_json::json!("assistant"));

    let new_messages = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new_messages.len(), 2, "new_messages has 2 nodes (R, A): {resp}");
    asserts::field(resp, "/new_messages/0/role", &serde_json::json!("tool_result"));
    asserts::field(resp, "/new_messages/1/role", &serde_json::json!("assistant"));

    assert_eq!(tree.ids_by_role("user").len(), 1, "U persisted");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "C (head) persisted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 1, "R (the answer) persisted");
    assert_eq!(tree.ids_by_role("assistant").len(), 1, "A (terminal) persisted");

    delete_row(&forest.client, &forest.base_url, &row_id).await;
}

#[tokio::test]
async fn continue_chains_continuation_points() {
    let forest = Forest::fresh().await;

    let spec = TreeSpec::new("chain_cont")
        .root_user(mock::continuation(Some(2)))
        .root_tools(["ask_calibration"])
        .root_assy("ignored — the mock decides the reply")
        .continue_with(
            "$root_assistant",
            ContinueAnswer { tool_use_id: "mock_tu_1".to_string(), content: "first".to_string() },
            vec!["ask_calibration".to_string()],
        )
        .continue_with(
            "$root_assistant",
            ContinueAnswer { tool_use_id: "mock_tu_2".to_string(), content: "second".to_string() },
            vec!["ask_calibration".to_string()],
        );
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    let head_id = tree.sole_head_id("tool_use");
    let run_id = format!("r_{head_id}");

    let resp1 = forest.op_response("continue_0").expect("continue #1 op response is recorded");
    asserts::field(resp1, "/completed", &serde_json::json!(false));
    asserts::field(resp1, "/run_id", &serde_json::json!(run_id));
    assert!(resp1["reply"].is_null(), "no reply at a pause (reply is absent): {resp1}");
    asserts::field(resp1, "/final_leaf/role", &serde_json::json!("tool_use"));
    let new1 = resp1["new_messages"].as_array().expect("new_messages is an array: {resp1}");
    assert_eq!(new1.len(), 2, "continue #1 new_messages has 2 nodes (R, C): {resp1}");
    asserts::field(resp1, "/new_messages/0/role", &serde_json::json!("tool_result"));
    asserts::field(resp1, "/new_messages/1/role", &serde_json::json!("tool_use"));

    let resp2 = forest.op_response("continue_1").expect("continue #2 op response is recorded");
    asserts::field(resp2, "/completed", &serde_json::json!(true));
    asserts::field(resp2, "/run_id", &serde_json::json!(run_id));
    let list = list_library(&forest.client, &forest.base_url).await;
    let rows = matching_rows(&list, CONT_Q_2_2, "second");
    assert_eq!(rows.len(), 1, "exactly one library row for (question, answer): {rows:?}");
    let row_id = rows[0]["id"].as_str().expect("the library row carries an id").to_string();
    asserts::field(
        resp2,
        "/reply",
        &serde_json::json!(format!("mock continuation completed: second\n(question_id: {row_id})")),
    );
    asserts::field(resp2, "/final_leaf/role", &serde_json::json!("assistant"));
    let new2 = resp2["new_messages"].as_array().expect("new_messages is an array: {resp2}");
    assert_eq!(new2.len(), 2, "continue #2 new_messages has 2 nodes (R, A): {resp2}");
    asserts::field(resp2, "/new_messages/0/role", &serde_json::json!("tool_result"));
    asserts::field(resp2, "/new_messages/1/role", &serde_json::json!("assistant"));

    assert_eq!(tree.ids_by_role("user").len(), 1, "U persisted");
    assert_eq!(tree.ids_by_role("tool_use").len(), 2, "C1 and C2 persisted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 2, "R1 and R2 persisted");
    assert_eq!(tree.ids_by_role("assistant").len(), 1, "A persisted");

    for (question, answer) in [(CONT_Q_1_2, "first"), (CONT_Q_2_2, "second")] {
        let rows = matching_rows(&list, question, answer);
        assert_eq!(rows.len(), 1, "exactly one library row for ({question}, {answer}): {rows:?}");
        let row_id = rows[0]["id"].as_str().expect("the library row carries an id").to_string();
        delete_row(&forest.client, &forest.base_url, &row_id).await;
    }
}

#[tokio::test]
async fn continue_rejects_completed_run_naming_terminal_leaf() {
    let forest = Forest::fresh().await;

    let spec = TreeSpec::new("reject_completed")
        .root_user(mock::native_tool(None))
        .root_tools(["query_sql"])
        .root_assy("ignored — the mock decides the reply")
        .expect_continue_rejected(
            "$root_tool_use_1",
            None,
            vec!["query_sql".to_string()],
            StatusCode::BAD_REQUEST,
            "the run already completed at its terminal A node",
        );
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    let a_id = tree.sole_id("assistant");
    let resp = forest.op_response("continue_0").expect("the rejection op response is recorded");
    assert!(
        resp["error"]
            .as_str()
            .unwrap_or_default()
            .contains(&format!("the run already completed at its terminal A node {a_id}")),
        "the rejection names the terminal A leaf: {resp}"
    );
}

/// The cross-conv run_id check fires before leaf derivation, and this response must be captured before the next grow clears the op responses.
#[tokio::test]
async fn continue_rejection_set() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;

    let forest = forest
        .grow(
            TreeSpec::new("conv_a")
                .root_user(mock::continuation(None))
                .root_tools(["ask_calibration"])
                .root_assy("ignored — the mock decides the reply"),
        )
        .await;
    let conv_a_id = forest.name_to_id.get("conv_a").cloned().expect("conv_a is grown");
    let head_a = forest.trees.get(&conv_a_id).expect("conv_a's tree is grown").sole_head_id("tool_use");

    let (conv_b_id, _guard_b) = seed_conversation(&pool, "run_continuation").await;
    seed_childless_u(
        &pool,
        &conv_b_id,
        r#"[{"type":"text","text":"pre-stream rejection — the content is behavior-irrelevant"}]"#,
    )
    .await;
    let forest = forest
        .grow(TreeSpec::new("conv_b").pre_seeded_conv(&conv_b_id).expect_continue_rejected(
            format!("r_{head_a}"),
            None,
            vec!["query_sql".to_string()],
            StatusCode::NOT_FOUND,
            "is in conversation",
        ))
        .await;
    let d3_body = forest.op_response("continue_0").expect("the cross-conv rejection is recorded").clone();
    assert!(
        d3_body["error"].as_str().unwrap_or_default().contains(&format!(
            "run {head_a} (run_id r_{head_a}) is in conversation {conv_a_id}, not conversation {conv_b_id}"
        )),
        "names the head and both conversations: {d3_body}"
    );

    let (conv_d1, _guard_d1) = seed_conversation(&pool, "run_continuation").await;
    seed_childless_u(
        &pool,
        &conv_d1,
        r#"[{"type":"text","text":"pre-stream rejection — the content is behavior-irrelevant"}]"#,
    )
    .await;
    let forest = forest
        .grow(TreeSpec::new("d1").pre_seeded_conv(&conv_d1).expect_continue_rejected(
            "bad_id",
            None,
            vec!["query_sql".to_string()],
            StatusCode::BAD_REQUEST,
            "run_id must start with 'r_' (got bad_id)",
        ))
        .await;

    let (conv_d2, _guard_d2) = seed_conversation(&pool, "run_continuation").await;
    seed_childless_u(
        &pool,
        &conv_d2,
        r#"[{"type":"text","text":"pre-stream rejection — the content is behavior-irrelevant"}]"#,
    )
    .await;
    let forest = forest
        .grow(
            TreeSpec::new("d2")
                .pre_seeded_conv(&conv_d2)
                .expect_continue_rejected(
                    "r_00000000-0000-0000-0000-000000000000",
                    None,
                    vec!["query_sql".to_string()],
                    StatusCode::NOT_FOUND,
                    "run head not found for run_id r_00000000-0000-0000-0000-000000000000 (head id 00000000-0000-0000-0000-000000000000)",
                ),
        )
        .await;

    let forest = forest
        .grow(
            TreeSpec::new("d5d6")
                .root_user(mock::continuation(None))
                .root_tools(["ask_calibration"])
                .root_assy("ignored — the mock decides the reply")
                .expect_continue_rejected(
                    "$root_assistant",
                    None,
                    vec!["ask_calibration".to_string()],
                    StatusCode::BAD_REQUEST,
                    "the leaf is a continuation pause awaiting answers (the pending continuation tool_use id(s): mock_tu_1)",
                )
                .expect_continue_rejected_answered(
                    "$root_assistant",
                    None,
                    vec!["ask_calibration".to_string()],
                    vec![ContinueAnswer { tool_use_id: "wrong_id".to_string(), content: "x".to_string() }],
                    StatusCode::BAD_REQUEST,
                    "answers[0].tool_use_id wrong_id does not match a pending continuation tool_use (pending: mock_tu_1)",
                ),
        )
        .await;

    let _ = forest;
}

#[tokio::test]
async fn continue_crash_resume_from_c_tools_executes_pending() {
    let forest = Forest::fresh().await;

    let spec = TreeSpec::new("crash_c")
        .root_user(mock::native_tool(None))
        .root_tools(["query_sql"])
        .root_assy("poc final: []")
        .delete("$root_assistant", DeleteMode::Message)
        .delete("$root_tool_result_1", DeleteMode::Message)
        .continue_bare("$root_tool_use_1", vec!["query_sql".to_string()]);
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    let head_id = tree.sole_head_id("tool_use");
    let run_id = format!("r_{head_id}");

    let resp = forest.op_response("continue_0").expect("the continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(true));
    asserts::field(resp, "/run_id", &serde_json::json!(run_id));
    asserts::field(resp, "/reply", &serde_json::json!("poc final: []"));
    asserts::field(resp, "/final_leaf/role", &serde_json::json!("assistant"));
    let new = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new.len(), 2, "new_messages has 2 nodes (R, A): {resp}");
    asserts::field(resp, "/new_messages/0/role", &serde_json::json!("tool_result"));
    asserts::field(resp, "/new_messages/1/role", &serde_json::json!("assistant"));

    assert_eq!(tree.ids_by_role("tool_result").len(), 1, "R persisted");
    assert_eq!(tree.ids_by_role("assistant").len(), 1, "A persisted");
}

#[tokio::test]
async fn continue_crash_resume_from_r_next_round() {
    let forest = Forest::fresh().await;

    let spec = TreeSpec::new("crash_r")
        .root_user(mock::native_tool(None))
        .root_tools(["query_sql"])
        .root_assy("poc final: []")
        .delete("$root_assistant", DeleteMode::Message)
        .continue_bare("$root_tool_use_1", vec!["query_sql".to_string()]);
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    let head_id = tree.sole_head_id("tool_use");
    let run_id = format!("r_{head_id}");

    let resp = forest.op_response("continue_0").expect("the continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(true));
    asserts::field(resp, "/run_id", &serde_json::json!(run_id));
    asserts::field(resp, "/reply", &serde_json::json!("poc final: []"));
    asserts::field(resp, "/final_leaf/role", &serde_json::json!("assistant"));
    let new = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new.len(), 1, "new_messages has 1 node (the next round's A): {resp}");
    asserts::field(resp, "/new_messages/0/role", &serde_json::json!("assistant"));

    assert_eq!(tree.ids_by_role("assistant").len(), 1, "A persisted");
}

#[tokio::test]
async fn continue_off_childless_u_starts_run() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;

    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;
    seed_childless_u(&pool, &conv_id, MOCK_CONTINUATION_CONTENT).await;

    let forest = forest
        .grow(TreeSpec::new("off_u").pre_seeded_conv(&conv_id).continue_off_head(vec!["ask_calibration".to_string()]))
        .await;

    let tree = forest.first_tree();
    let head_id = tree.sole_head_id("tool_use");
    let run_id = format!("r_{head_id}");

    let resp = forest.op_response("continue_0").expect("the form-B continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(false));
    asserts::field(resp, "/conversation_id", &serde_json::json!(conv_id));
    assert!(resp["reply"].is_null(), "no reply at a pause: {resp}");
    asserts::field(resp, "/final_leaf/role", &serde_json::json!("tool_use"));
    asserts::field(resp, "/run_id", &serde_json::json!(run_id));
    asserts::field(resp, "/final_leaf/id", &serde_json::json!(head_id));
    let new = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new.len(), 1, "new_messages has 1 node (the head C): {resp}");
    asserts::field(resp, "/new_messages/0/role", &serde_json::json!("tool_use"));

    assert_eq!(tree.ids_by_role("user").len(), 1, "U persisted");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "C (head) persisted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 0, "no R yet");
    assert_eq!(tree.ids_by_role("assistant").len(), 0, "no A yet");
}

#[tokio::test]
async fn continue_mixed_turn_executes_then_pauses_then_completes() {
    let forest = Forest::fresh().await;

    let spec = TreeSpec::new("mixed")
        .root_user(mock::mixed())
        .root_tools(["ask_calibration", "query_sql"])
        .root_assy("ignored — the mock decides the reply")
        .delete("$root_assistant", DeleteMode::Message)
        .expect_continue_rejected_answered(
            "$root_tool_use_1",
            None,
            vec!["ask_calibration".to_string(), "query_sql".to_string()],
            vec![ContinueAnswer { tool_use_id: "mock_tu_1".to_string(), content: "42".to_string() }],
            StatusCode::BAD_REQUEST,
            "no answers are expected",
        )
        .continue_bare("$root_tool_use_1", vec!["ask_calibration".to_string(), "query_sql".to_string()])
        .continue_with(
            "$root_tool_use_1",
            ContinueAnswer { tool_use_id: "mock_tu_1".to_string(), content: "42".to_string() },
            vec!["ask_calibration".to_string(), "query_sql".to_string()],
        );
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    let head_id = tree.sole_head_id("tool_use");
    let run_id = format!("r_{head_id}");

    let c_blocks = tree.tool_use_blocks("$root_tool_use_1");
    assert_eq!(c_blocks.len(), 2, "the C carries exactly two tool_uses: {c_blocks:?}");
    assert_eq!(
        c_blocks[0],
        ("mock_tu_1".to_string(), "ask_calibration".to_string()),
        "the first tool_use is the continuation: {c_blocks:?}"
    );
    assert_eq!(
        c_blocks[1],
        ("mock_tu_2".to_string(), "query_sql".to_string()),
        "the second tool_use is the non-continuation: {c_blocks:?}"
    );

    let resp_b = forest.op_response("continue_0").expect("the rejected-answer op response is recorded");
    assert!(
        resp_b["error"]
            .as_str()
            .unwrap_or_default()
            .contains(
                "answers were provided, but the leaf is a C node with non-continuation tool_use(s) still pending (they will be executed, not answered) — no answers are expected",
            ),
        "names the mixed leaf state exactly: {resp_b}"
    );

    let resp = forest.op_response("continue_1").expect("the no-answer continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(false));
    asserts::field(resp, "/run_id", &serde_json::json!(run_id));
    assert!(resp["reply"].is_null(), "no reply at a pause: {resp}");
    asserts::field(resp, "/final_leaf/role", &serde_json::json!("tool_result"));

    let new = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new.len(), 1, "new_messages has 1 node (the R): {resp}");
    asserts::field(resp, "/new_messages/0/role", &serde_json::json!("tool_result"));
    asserts::field(resp, "/new_messages/0/id", &resp["final_leaf"]["id"]);
    let r_content = new[0]["content"].as_array().expect("the R content is a block array: {resp}");
    assert_eq!(r_content.len(), 1, "the R carries exactly one tool_result (the query_sql's): {resp}");
    asserts::field(resp, "/new_messages/0/content/0/type", &serde_json::json!("tool_result"));
    asserts::field(resp, "/new_messages/0/content/0/tool_use_id", &serde_json::json!("mock_tu_2"));
    asserts::field(resp, "/new_messages/0/content/0/content", &serde_json::json!("[]"));
    asserts::field(resp, "/new_messages/0/content/0/is_error", &serde_json::json!(false));

    let resp2 = forest.op_response("continue_2").expect("the answer continue op response is recorded");
    asserts::field(resp2, "/completed", &serde_json::json!(true));
    asserts::field(resp2, "/run_id", &serde_json::json!(run_id));
    asserts::field(resp2, "/reply", &serde_json::json!("mock mixed turn completed"));
    asserts::field(resp2, "/final_leaf/role", &serde_json::json!("assistant"));

    let new2 = resp2["new_messages"].as_array().expect("new_messages is an array: {resp2}");
    assert_eq!(new2.len(), 2, "new_messages has 2 nodes (the updated R, A): {resp2}");
    asserts::field(resp2, "/new_messages/0/role", &serde_json::json!("tool_result"));
    asserts::field(resp2, "/new_messages/0/id", &new[0]["id"]);
    // Merge order follows the C's tool_use order (merge_r_blocks, backend/src/handlers/tool_loop/persist.rs).
    let r2 = new2[0]["content"].as_array().expect("the R content is a block array: {resp2}");
    assert_eq!(r2.len(), 2, "the R carries both tool_results: {resp2}");
    asserts::field(resp2, "/new_messages/0/content/0/type", &serde_json::json!("tool_result"));
    asserts::field(resp2, "/new_messages/0/content/0/tool_use_id", &serde_json::json!("mock_tu_1"));
    let list = list_library(&forest.client, &forest.base_url).await;
    let rows = matching_rows(&list, MIXED_Q, "42");
    assert_eq!(rows.len(), 1, "exactly one library row for (question, answer): {rows:?}");
    let row_id = rows[0]["id"].as_str().expect("the library row carries an id").to_string();
    asserts::field(
        resp2,
        "/new_messages/0/content/0/content",
        &serde_json::json!(format!("42\n(question_id: {row_id})")),
    );
    asserts::field(resp2, "/new_messages/0/content/1/tool_use_id", &serde_json::json!("mock_tu_2"));
    asserts::field(resp2, "/new_messages/0/content/1/content", &serde_json::json!("[]"));
    asserts::field(resp2, "/new_messages/1/role", &serde_json::json!("assistant"));

    assert_eq!(tree.ids_by_role("user").len(), 1, "U persisted");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "C (head) persisted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 1, "R persisted (updated in place)");
    assert_eq!(tree.ids_by_role("assistant").len(), 1, "A (terminal) persisted");

    delete_row(&forest.client, &forest.base_url, &row_id).await;
}

/// Pre-seed registers $root_user/$root_notice and syncs the tracked bvcv from the adopt GET; $continue_0_0 is the first new node of the first continue op of the grow.
#[tokio::test]
async fn continue_off_user_run_notice_starts_run() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;

    // bvcv column: non-U rows store 0 (variant zeroing, data/migrations/0016).
    let u_id = seed_childless_u(&pool, &conv_id, MOCK_CONTINUATION_CONTENT).await;
    let n_id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason) VALUES (?, ?, 'synthetic', ?, 1, NULL, 0, NULL)",
        &n_id,
        &conv_id,
        &u_id
    )
    .execute(&pool)
    .await
    .expect("insert the chat-flow notice N under U");
    seed_content_blocks(
        &pool,
        &n_id,
        r#"[{"type":"text","text":"[System notice] the referenced application was updated"}]"#,
    )
    .await;

    // Form-B resumes from the viewed-path tail: the U, or the N (synthetic notice) that is the U's viewed-variant child (form_b, backend/src/handlers/continuation.rs).
    let forest = forest
        .grow(
            TreeSpec::new("off_un")
                .pre_seeded_conv(&conv_id)
                .continue_off_head(vec!["ask_calibration".to_string()])
                .continue_with(
                    "$continue_0_0",
                    ContinueAnswer { tool_use_id: "mock_tu_1".to_string(), content: "42i".to_string() },
                    vec!["ask_calibration".to_string()],
                ),
        )
        .await;

    let tree = forest.first_tree();

    // The head id comes from the PAUSE response's final_leaf (the C this op minted), not the post-grow tree (sole_head_id would be wrong).
    let resp = forest.op_response("continue_0").expect("the form-B continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(false));
    assert!(resp["reply"].is_null(), "no reply at a pause: {resp}");
    asserts::field(resp, "/final_leaf/role", &serde_json::json!("tool_use"));
    let head_id =
        resp["final_leaf"]["id"].as_str().expect("the form-B continue's final_leaf is the head C: {resp}").to_string();
    let run_id = format!("r_{head_id}");
    asserts::field(resp, "/run_id", &serde_json::json!(run_id));
    asserts::field(resp, "/final_leaf/id", &serde_json::json!(head_id));
    let new = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new.len(), 1, "new_messages has 1 node (the head C): {resp}");
    asserts::field(resp, "/new_messages/0/role", &serde_json::json!("tool_use"));
    asserts::field(resp, "/new_messages/0/id", &serde_json::json!(head_id));

    let head_parent: Option<String> =
        sqlx::query_scalar!("SELECT parent_message_id FROM conversation_messages WHERE id = ?", &head_id)
            .fetch_one(&pool)
            .await
            .expect("the head row exists");
    assert_eq!(
        head_parent,
        Some(n_id.clone()),
        "the head hangs off the notice N (the chat-flow shape): {head_parent:?}"
    );
    let n_role: String = sqlx::query_scalar!("SELECT role FROM conversation_messages WHERE id = ?", &n_id)
        .fetch_one(&pool)
        .await
        .expect("the N row exists");
    let n_run_id: Option<String> = sqlx::query_scalar!("SELECT run_id FROM conversation_messages WHERE id = ?", &n_id)
        .fetch_one(&pool)
        .await
        .expect("the N row exists");
    let n_parent: Option<String> =
        sqlx::query_scalar!("SELECT parent_message_id FROM conversation_messages WHERE id = ?", &n_id)
            .fetch_one(&pool)
            .await
            .expect("the N row exists");
    let n_variant: i64 = sqlx::query_scalar!("SELECT variant FROM conversation_messages WHERE id = ?", &n_id)
        .fetch_one(&pool)
        .await
        .expect("the N row exists");
    let n_bvcv: i64 =
        sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?", &n_id)
            .fetch_one(&pool)
            .await
            .expect("the N row exists");
    assert_eq!(n_role, "synthetic", "N is still a synthetic notice: {n_role}");
    assert_eq!(n_run_id, None, "N's run_id is still NULL (the notice belongs to no run): {n_run_id:?}");
    assert_eq!(n_parent, Some(u_id.clone()), "N's parent is still U: {n_parent:?}");
    assert_eq!(n_variant, 1, "N is still variant 1 under U: {n_variant}");
    assert_eq!(n_bvcv, 0, "N's stored bvcv is still 0 (non-U rows store 0): {n_bvcv}");
    let u_run_id: Option<String> = sqlx::query_scalar!("SELECT run_id FROM conversation_messages WHERE id = ?", &u_id)
        .fetch_one(&pool)
        .await
        .expect("the U row exists");
    let u_bvcv: i64 =
        sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?", &u_id)
            .fetch_one(&pool)
            .await
            .expect("the U row exists");
    assert_eq!(u_run_id, None, "U's run_id is still NULL: {u_run_id:?}");
    assert_eq!(u_bvcv, 1, "U still views N at variant 1: {u_bvcv}");

    let resp2 = forest.op_response("continue_1").expect("the form-A re-continue op response is recorded");
    asserts::field(resp2, "/completed", &serde_json::json!(true));
    asserts::field(resp2, "/run_id", &serde_json::json!(run_id));
    let list = list_library(&forest.client, &forest.base_url).await;
    let rows = matching_rows(&list, CONT_Q_1_1, "42i");
    assert_eq!(rows.len(), 1, "exactly one library row for (question, answer): {rows:?}");
    let row_id = rows[0]["id"].as_str().expect("the library row carries an id").to_string();
    asserts::field(
        resp2,
        "/reply",
        &serde_json::json!(format!("mock continuation completed: 42i\n(question_id: {row_id})")),
    );
    asserts::field(resp2, "/final_leaf/role", &serde_json::json!("assistant"));
    let new2 = resp2["new_messages"].as_array().expect("new_messages is an array: {resp2}");
    assert_eq!(new2.len(), 2, "new_messages has 2 nodes (R, A): {resp2}");
    asserts::field(resp2, "/new_messages/0/role", &serde_json::json!("tool_result"));
    asserts::field(resp2, "/new_messages/1/role", &serde_json::json!("assistant"));

    assert_eq!(tree.ids_by_role("user").len(), 1, "U persisted");
    assert_eq!(tree.ids_by_role("synthetic").len(), 1, "N preserved (still run_id NULL)");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "C (head) persisted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 1, "R persisted");
    assert_eq!(tree.ids_by_role("assistant").len(), 1, "A (terminal) persisted");
    let n_run_id2: Option<String> = sqlx::query_scalar!("SELECT run_id FROM conversation_messages WHERE id = ?", &n_id)
        .fetch_one(&pool)
        .await
        .expect("the N row exists");
    assert_eq!(n_run_id2, None, "N's run_id is still NULL after the resume: {n_run_id2:?}");

    delete_row(&forest.client, &forest.base_url, &row_id).await;
}
