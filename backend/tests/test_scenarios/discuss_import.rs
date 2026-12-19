use sqlx::sqlite::SqlitePool;

use crate::testkit::mock;
use crate::testkit::{asserts, get_db_pool, list_library, ContinueAnswer, Forest, ForestGrow, TreeSpec};

const MOCK_QUESTION: &str = "mock discuss_import question (pause 1/1 of the run)";

async fn get_node_blocks(pool: &SqlitePool, node_id: &str) -> serde_json::Value {
    let rows = sqlx::query!(
        "SELECT content_type, payload, meta, is_error FROM content_blocks WHERE message_id = ? ORDER BY position",
        node_id
    )
    .fetch_all(pool)
    .await
    .expect("the node's block rows are present");
    let blocks: Vec<serde_json::Value> = rows
        .iter()
        .map(|row| {
            let payload: serde_json::Value = serde_json::from_str(&row.payload)
                .unwrap_or_else(|e| panic!("block payload for node {node_id} is valid JSON: {e}"));
            let meta: serde_json::Value = serde_json::from_str(&row.meta)
                .unwrap_or_else(|e| panic!("block meta for node {node_id} is valid JSON: {e}"));
            match row.content_type.as_str() {
                "text" => serde_json::json!({ "type": "text", "text": payload }),
                "reasoning" => serde_json::json!({
                    "type": "reasoning",
                    "text": payload,
                    "signature": meta.get("signature").cloned().unwrap_or(serde_json::Value::Null),
                }),
                "tool_use" => serde_json::json!({
                    "type": "tool_use",
                    "id": meta["id"],
                    "name": meta["name"],
                    "input": payload,
                }),
                "tool_result" => serde_json::json!({
                    "type": "tool_result",
                    "tool_use_id": meta["tool_use_id"],
                    "content": payload,
                    "is_error": row.is_error.unwrap_or(false),
                }),
                other => panic!("unexpected content_type {other:?} for node {node_id}"),
            }
        })
        .collect();
    serde_json::Value::Array(blocks)
}

async fn count_children(pool: &SqlitePool, parent_id: &str) -> i64 {
    sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE parent_message_id = ?", parent_id)
        .fetch_one(pool)
        .await
        .expect("count the node's children")
}

fn rows_with_question(list: &serde_json::Value, question: &str) -> Vec<serde_json::Value> {
    list.as_array()
        .expect("the library list is an array")
        .iter()
        .filter(|row| row["question"] == question)
        .cloned()
        .collect()
}

fn assert_no_library_growth(before: &serde_json::Value, after: &serde_json::Value, label: &str) {
    let before_n = before.as_array().expect("the library list is an array").len();
    let after_n = after.as_array().expect("the library list is an array").len();
    assert_eq!(
        before_n, after_n,
        "calibration_questions must gain NO row across {label}: before={before:?} after={after:?}"
    );
    assert!(
        rows_with_question(after, MOCK_QUESTION).is_empty(),
        "no library row may carry the discuss_import question after {label}: {after:?}"
    );
}

#[tokio::test]
async fn discuss_import_chat_pauses_at_c_leaf() {
    let forest = Forest::fresh().await;
    let pool = get_db_pool().await;
    let library_before = list_library(&forest.client, &forest.base_url).await;

    let spec = TreeSpec::new("discuss_pause")
        .root_user(mock::discuss_import(None))
        .root_tools(["discuss_import"])
        .root_assy("ignored — the mock decides the reply");
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    let conv_id = tree.conversation_id.clone();
    let u_id = tree.sole_id("user");
    let head_id = tree.sole_head_id("tool_use");

    let root_chat = forest.op_response("root_chat").expect("the root chat op response is recorded");
    assert_eq!(root_chat["conversation_id"], conv_id, "the final line's conversation_id matches: {root_chat}");
    assert!(root_chat["reply"].is_null(), "the pause carries no reply (reply is null): {root_chat}");
    let relayed = root_chat["new_messages"].as_array().expect("new_messages is an array: {root_chat}");
    assert_eq!(relayed.len(), 2, "exactly 2 relayed nodes (U, C) — no echo R, no terminal A: {root_chat}");
    assert_eq!(relayed[0]["role"], "user", "line 0 is U: {root_chat}");
    assert_eq!(relayed[1]["role"], "tool_use", "line 1 is the continuation-pause C: {root_chat}");
    assert_eq!(
        root_chat["assistant_message_id"], head_id,
        "the final line's assistant node is the continuation-pause C: {root_chat}"
    );
    assert_eq!(root_chat["user_message_id"], u_id, "the final line's user node is the U: {root_chat}");

    assert_eq!(tree.ids_by_role("user").len(), 1, "U persisted");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "C (head) persisted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 0, "NO R — the continuation tool was NOT executed (no echo)");
    assert_eq!(tree.ids_by_role("assistant").len(), 0, "NO terminal A — the run paused at the C");

    let c_blocks = get_node_blocks(&pool, &head_id).await;
    let c_blocks = c_blocks.as_array().expect("the C content is a block array: {c_blocks}");
    assert_eq!(c_blocks.len(), 1, "the C carries exactly one tool_use: {c_blocks:?}");
    assert_eq!(c_blocks[0]["type"], "tool_use");
    assert_eq!(c_blocks[0]["id"], "mock_tu_1", "the pending tool_use is mock_tu_1: {c_blocks:?}");
    assert_eq!(c_blocks[0]["name"], "discuss_import", "the pending tool_use is discuss_import: {c_blocks:?}");
    assert_eq!(
        c_blocks[0]["input"]["question"], MOCK_QUESTION,
        "the question is visible in the tool_use input: {c_blocks:?}"
    );
    let choices = c_blocks[0]["input"]["choices"].as_array().expect("choices is an array: {c_blocks:?}");
    assert_eq!(choices.len(), 2, "the choices are visible in the tool_use input: {c_blocks:?}");

    let c_run_id: Option<String> =
        sqlx::query_scalar!("SELECT run_id FROM conversation_messages WHERE id = ?", &head_id)
            .fetch_one(&pool)
            .await
            .expect("the C row exists");
    assert_eq!(c_run_id, Some(format!("r_{head_id}")), "the C's run_id is 'r_' || its own id: {c_run_id:?}");
    assert_eq!(count_children(&pool, &head_id).await, 0, "the C-leaf is childless (a resumable leaf)");

    let library_after = list_library(&forest.client, &forest.base_url).await;
    assert_no_library_growth(&library_before, &library_after, "the pause");
}

#[tokio::test]
async fn discuss_import_continue_writes_no_library_row() {
    let forest = Forest::fresh().await;
    let pool = get_db_pool().await;
    let library_before = list_library(&forest.client, &forest.base_url).await;

    const ANSWER: &str = "Choice A";
    let spec = TreeSpec::new("discuss_cont")
        .root_user(mock::discuss_import(None))
        .root_tools(["discuss_import"])
        .root_assy("ignored — the mock decides the reply")
        .continue_with(
            "$root_assistant",
            ContinueAnswer { tool_use_id: "mock_tu_1".to_string(), content: ANSWER.to_string() },
            vec!["discuss_import".to_string()],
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
    asserts::field(resp, "/final_leaf/role", &serde_json::json!("assistant"));
    let new_messages = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new_messages.len(), 2, "new_messages has 2 nodes (R, A): {resp}");
    asserts::field(resp, "/new_messages/0/role", &serde_json::json!("tool_result"));
    asserts::field(resp, "/new_messages/1/role", &serde_json::json!("assistant"));

    assert_eq!(tree.ids_by_role("user").len(), 1, "U persisted");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "C (head) persisted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 1, "R (the answer) persisted");
    assert_eq!(tree.ids_by_role("assistant").len(), 1, "A (terminal) persisted");

    let r_id = tree.sole_id("tool_result");
    let r_blocks = get_node_blocks(&pool, &r_id).await;
    let r_blocks = r_blocks.as_array().expect("the R content is a block array: {r_blocks}");
    assert_eq!(r_blocks.len(), 1, "the R carries exactly one tool_result: {r_blocks:?}");
    assert_eq!(r_blocks[0]["type"], "tool_result", "the R block is a tool_result: {r_blocks:?}");
    let r_content = r_blocks[0]["content"].as_str().expect("the tool_result content is a string: {r_blocks:?}");
    assert_eq!(r_content, ANSWER, "the persisted R is the verbatim answer, with NO stamp line: {r_content:?}");
    assert!(!r_content.contains("(question_id:"), "no calibration stamp may appear in the R: {r_content:?}");
    asserts::field(resp, "/reply", &serde_json::json!(format!("mock discuss_import completed: {ANSWER}")));

    let library_after = list_library(&forest.client, &forest.base_url).await;
    assert_no_library_growth(&library_before, &library_after, "the continue");
}

#[tokio::test]
async fn discuss_import_skip_writes_no_library_row() {
    let forest = Forest::fresh().await;
    let pool = get_db_pool().await;
    let library_before = list_library(&forest.client, &forest.base_url).await;

    const SKIP: &str = "[skipped]";
    let spec = TreeSpec::new("discuss_skip")
        .root_user(mock::discuss_import(None))
        .root_tools(["discuss_import"])
        .root_assy("ignored — the mock decides the reply")
        .continue_with(
            "$root_assistant",
            ContinueAnswer { tool_use_id: "mock_tu_1".to_string(), content: SKIP.to_string() },
            vec!["discuss_import".to_string()],
        );
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    let resp = forest.op_response("continue_0").expect("the continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(true));

    let r_id = tree.sole_id("tool_result");
    let r_blocks = get_node_blocks(&pool, &r_id).await;
    let r_blocks = r_blocks.as_array().expect("the R content is a block array: {r_blocks}");
    assert_eq!(r_blocks.len(), 1, "the R carries exactly one tool_result: {r_blocks:?}");
    let r_content = r_blocks[0]["content"].as_str().expect("the tool_result content is a string: {r_blocks:?}");
    assert_eq!(r_content, SKIP, "the skip's persisted R is the verbatim signal, with NO stamp line: {r_content:?}");
    assert!(!r_content.contains("(question_id:"), "no calibration stamp may appear in the R: {r_content:?}");
    asserts::field(resp, "/reply", &serde_json::json!(format!("mock discuss_import completed: {SKIP}")));

    let library_after = list_library(&forest.client, &forest.base_url).await;
    assert_no_library_growth(&library_before, &library_after, "the skip");
}

#[tokio::test]
async fn discuss_import_chat_rejected_under_pause() {
    let forest = Forest::fresh().await;

    let spec = TreeSpec::new("discuss_chat_rej")
        .root_user(mock::discuss_import(None))
        .root_tools(["discuss_import"])
        .root_assy("ignored — the mock decides the reply")
        .expect_chat_rejected_with_tools(
            "$root_assistant",
            "hi",
            vec!["discuss_import".to_string()],
            "continuation pause",
        );
    let forest = forest.grow(spec).await;

    let resp =
        forest.op_response("$root_assistant_chat_rejected_0").expect("the rejected chat op response is recorded");
    let err = resp["error"].as_str().unwrap_or_default();
    assert!(err.contains("continuation pause"), "names the state (a C at a continuation pause): {resp}");
    assert!(err.contains("mock_tu_1"), "names the pending continuation tool_use (mock_tu_1): {resp}");
    assert!(err.contains("answer it with `continue`"), "names the op that answers it (`continue`): {resp}");

    let tree = forest.first_tree();
    assert_eq!(tree.ids_by_role("user").len(), 1, "no new U was inserted");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "no new C was inserted");
}
