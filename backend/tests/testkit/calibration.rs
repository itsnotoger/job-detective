//! Calibration-flow helper surface. `bvcv_map` / `get_node_blocks` are deliberate
//! file-local copies (semantic home: `testkit/tree_state.rs`, consolidation
//! deferred; the other test modules keep their own copies).

use super::mock;
use super::{
    asserts, delete_json_status, get_parsed, post_continue, post_json_status, post_run_stream, seed_conversation,
    BranchCtx, ConvGuard, Tree,
};
use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use sqlx::sqlite::SqlitePool;

pub async fn record_question(client: &Client, base_url: &str, question: &str, answer: &str) -> String {
    let (status, rec) = post_parsed(
        client,
        &format!("{base_url}/calibration/questions"),
        &json!({ "question": question, "answer": answer, "created_by": "test" }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    rec["id"].as_str().expect("the record response carries an id string").to_string()
}

pub async fn record_question_as(
    client: &Client,
    base_url: &str,
    question: &str,
    answer: &str,
    created_by: &str,
) -> String {
    let (status, rec) = post_parsed(
        client,
        &format!("{base_url}/calibration/questions"),
        &json!({ "question": question, "answer": answer, "created_by": created_by }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    rec["id"].as_str().expect("the record response carries an id string").to_string()
}

pub async fn list_questions(client: &Client, base_url: &str) -> Vec<Value> {
    let (status, list) = get_parsed(client, &format!("{base_url}/calibration/questions")).await;
    asserts::status(status, StatusCode::OK);
    list.as_array().expect("the list is an array").clone()
}

pub fn find_row<'a>(list: &'a [Value], id: &str) -> Option<&'a Value> {
    list.iter().find(|q| q["id"] == json!(id))
}

pub fn render(list: &[Value]) -> String {
    serde_json::to_string(list).unwrap_or_else(|_| "<unserializable>".to_string())
}

pub fn row_flag(list: &[Value], id: &str) -> bool {
    find_row(list, id)
        .expect("the recorded row is present in the global list")
        .get("background_included")
        .and_then(|v| v.as_bool())
        .expect("the row carries a boolean background_included")
}

pub async fn list_library(client: &Client, base_url: &str) -> serde_json::Value {
    let (status, value) = get_parsed(client, &format!("{base_url}/calibration/questions")).await;
    asserts::status(status, StatusCode::OK);
    value
}

pub fn matching_rows(list: &serde_json::Value, question: &str, answer: &str) -> Vec<serde_json::Value> {
    list.as_array()
        .expect("the library list is an array")
        .iter()
        .filter(|row| row["question"] == question && row["answer"] == answer)
        .cloned()
        .collect()
}

pub fn extract_stamped_id(content: &str) -> Option<String> {
    let needle = "(question_id: ";
    let start = content.rfind(needle)? + needle.len();
    let end = content[start..].find(')')? + start;
    Some(content[start..end].to_string())
}

pub async fn record_answer(
    client: &Client,
    base_url: &str,
    pool: &SqlitePool,
    answer: &str,
) -> (String, String, String, crate::testkit::ConvGuard) {
    let (conv_id, guard) = seed_conversation(pool, "get_question").await;
    let body = json!({
        "conversation_id": conv_id,
        "message": mock::ask_calibration(Some(2)),
        "model_id": "mock-chat-v1",
        "tools": ["ask_calibration"],
        "generate_reasoning": true,
    });
    let lines = post_run_stream(client, &format!("{base_url}/"), &body).await;
    let final_line = lines
        .iter()
        .find(|l| l.get("type").is_none())
        .unwrap_or_else(|| panic!("the run terminated (a final line is present): {lines:?}"));
    assert!(final_line["reply"].is_null(), "the depth-2 run pauses at the first C: {final_line}");

    let tree = Tree::from_api(client, base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    let u_id = tree.sole_id("user");
    let head_id = tree.sole_head_id("tool_use");
    let continue_body = json!({
        "run_id": format!("r_{head_id}"),
        "tools": ["ask_calibration"],
        "answers": [{ "tool_use_id": "mock_tu_1", "content": answer }],
        "branch_viewed_child_variant": bvcv_map(&u_id),
        "generate_reasoning": true,
    });
    let resp = post_continue::<serde_json::Value>(
        client,
        &format!("{base_url}/conversations/{conv_id}/continue"),
        &continue_body,
    )
    .await;
    assert!(resp["reply"].is_null(), "depth 2: the first answer pauses again at the second C: {resp}");

    let tree = Tree::from_api(client, base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    let r_id = tree.sole_id("tool_result");
    let r_blocks = get_node_blocks(pool, &r_id).await;
    let r_blocks = r_blocks.as_array().expect("the R content is a block array: {r_blocks}");
    assert_eq!(r_blocks.len(), 1, "the R carries exactly one tool_result: {r_blocks:?}");
    assert_eq!(r_blocks[0]["type"], "tool_result", "the R block is a tool_result: {r_blocks:?}");
    assert_eq!(r_blocks[0]["tool_use_id"], "mock_tu_1", "the R answers mock_tu_1: {r_blocks:?}");
    let r_content =
        r_blocks[0]["content"].as_str().expect("the tool_result content is a string: {r_blocks:?}").to_string();
    let row_id = extract_stamped_id(&r_content).unwrap_or_else(|| {
        panic!("the recorded answer's R tool_result carries NO stamp line (the D4 stamp is absent — pre-change baseline): R content = {r_content:?}")
    });
    (row_id, r_content, conv_id, guard)
}

pub async fn run_query_questions(
    client: &Client,
    base_url: &str,
    pool: &SqlitePool,
    marker: &str,
) -> (String, ConvGuard, String, String) {
    let (conv_id, guard) = seed_conversation(pool, "query_questions").await;
    let body = json!({
        "conversation_id": conv_id,
        "message": marker,
        "model_id": "mock-chat-v1",
        "tools": ["query_questions"],
        "generate_reasoning": true,
    });
    let lines = post_run_stream(client, &format!("{base_url}/"), &body).await;
    let final_line = lines
        .iter()
        .find(|l| l.get("type").is_none())
        .unwrap_or_else(|| panic!("the run terminated (a final line is present): {lines:?}"));
    let reply = final_line["reply"]
        .as_str()
        .unwrap_or_else(|| panic!("the search run completes with a reply: {final_line}"))
        .to_string();
    let tree = Tree::from_api(client, base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    let r_id = tree.sole_id("tool_result");
    let r_blocks = get_node_blocks(pool, &r_id).await;
    let r_blocks = r_blocks.as_array().expect("the R content is a block array: {r_blocks}");
    assert_eq!(r_blocks.len(), 1, "the R carries exactly one tool_result: {r_blocks:?}");
    assert_eq!(r_blocks[0]["is_error"], json!(false), "the tool call succeeds: {r_blocks:?}");
    let result_json = r_blocks[0]["content"]
        .as_str()
        .unwrap_or_else(|| panic!("the tool_result content is a string: {r_blocks:?}"))
        .to_string();
    (conv_id, guard, result_json, reply)
}

pub async fn cleanup_library(client: &Client, base_url: &str, answer_1: &str, answer_2: &str) {
    let list = list_library(client, base_url).await;
    for (question, answer) in [(STALE_Q_1_2, answer_1), (STALE_Q_2_2, answer_2)] {
        let rows = matching_rows(&list, question, answer);
        assert_eq!(rows.len(), 1, "exactly one library row for ({question}, {answer}): {rows:?}");
        let row_id = rows[0]["id"].as_str().expect("the library row carries an id").to_string();
        delete_row(client, base_url, &row_id).await;
    }
}

pub async fn delete_row(client: &Client, base_url: &str, row_id: &str) {
    let (status, _) =
        delete_json_status(client, &format!("{base_url}/calibration/questions/{row_id}"), &serde_json::json!({})).await;
    asserts::status(status, StatusCode::OK);
}

/// Question text emitted by the `[MOCK_STALE]` mock handler (src/llm/mock.rs);
/// `cleanup_library` matches that flow's rows by exact (question, answer) equality.
const STALE_Q_1_2: &str = "mock stale continuation question (pause 1/2)";
const STALE_Q_2_2: &str = "mock stale continuation question (pause 2/2)";

async fn post_parsed(client: &Client, url: &str, body: &Value) -> (StatusCode, Value) {
    let (status, text) = post_json_status(client, url, body).await;
    let value: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("response body is valid JSON: {text}"));
    (status, value)
}

fn bvcv_map(u_id: &str) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    m.insert(u_id.to_string(), serde_json::json!(1));
    serde_json::Value::Object(m)
}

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
