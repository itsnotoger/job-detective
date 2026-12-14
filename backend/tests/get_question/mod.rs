use reqwest::{Client, StatusCode};
use serde_json::json;
use sqlx::sqlite::SqlitePool;

use crate::testkit::mock;
use crate::testkit::{
    asserts, check_backend, delete_row, get_backend_url, get_db_pool, patch_json_status, post_run_stream,
    record_answer, seed_conversation, BranchCtx, Tree,
};

const MOCK_QUESTION_1_OF_2: &str = "mock calibration question (pause 1/2 of the run)";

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

async fn row_by_id(pool: &SqlitePool, row_id: &str) -> (String, String) {
    let question: String = sqlx::query_scalar!("SELECT question FROM calibration_questions WHERE id = ?", row_id)
        .fetch_one(pool)
        .await
        .expect("the recorded row exists");
    let answer: String = sqlx::query_scalar!("SELECT answer FROM calibration_questions WHERE id = ?", row_id)
        .fetch_one(pool)
        .await
        .expect("the recorded row exists");
    (question, answer)
}

async fn run_get_question(
    client: &Client,
    base_url: &str,
    pool: &SqlitePool,
    q_id: &str,
) -> (serde_json::Value, String, crate::testkit::ConvGuard) {
    let (conv_id, guard) = seed_conversation(pool, "get_question").await;
    let body = json!({
        "conversation_id": conv_id,
        "message": mock::get_question(q_id),
        "model_id": "mock-chat-v1",
        "tools": ["get_question"],
        "generate_reasoning": true,
    });
    let lines = post_run_stream(client, &format!("{base_url}/"), &body).await;
    let final_line = lines
        .iter()
        .find(|l| l.get("type").is_none())
        .unwrap_or_else(|| panic!("the run terminated (a final line is present): {lines:?}"));
    let reply = final_line["reply"]
        .as_str()
        .unwrap_or_else(|| panic!("the lookup run completes with a reply: {final_line}"))
        .to_string();
    let tree = Tree::from_api(client, base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    let r_id = tree.sole_id("tool_result");
    let r_blocks = get_node_blocks(pool, &r_id).await;
    (r_blocks, reply, guard)
}

#[tokio::test]
async fn stamped_r_choice_answer() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    const ANSWER: &str = "Choice A";

    let (row_id, r_content, _conv_id, _guard) = record_answer(&client, &base_url, &pool, ANSWER).await;

    assert_eq!(
        r_content,
        format!("{ANSWER}\n(question_id: {row_id})"),
        "the R tool_result is the verbatim answer + the exact D4 stamp line"
    );

    let (question, answer) = row_by_id(&pool, &row_id).await;
    assert_eq!(question, MOCK_QUESTION_1_OF_2, "the recorded question is the mock's first depth-2 question");
    assert_eq!(answer, ANSWER, "the answer column stays VERBATIM (no stamp in the library)");

    delete_row(&client, &base_url, &row_id).await;
}

#[tokio::test]
async fn stamped_r_free_form_answer() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    const ANSWER: &str = "I would prefer a role with more ownership of the product direction.";

    let (row_id, r_content, _conv_id, _guard) = record_answer(&client, &base_url, &pool, ANSWER).await;

    assert_eq!(
        r_content,
        format!("{ANSWER}\n(question_id: {row_id})"),
        "the R tool_result is the verbatim free-form answer + the exact D4 stamp line"
    );

    let (question, answer) = row_by_id(&pool, &row_id).await;
    assert_eq!(question, MOCK_QUESTION_1_OF_2, "the recorded question is the mock's first depth-2 question");
    assert_eq!(answer, ANSWER, "the answer column stays VERBATIM (no stamp in the library)");

    delete_row(&client, &base_url, &row_id).await;
}

#[tokio::test]
async fn stamped_r_skipped_answer() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    const SKIP: &str = "[skipped]";

    let (row_id, r_content, _conv_id, _guard) = record_answer(&client, &base_url, &pool, SKIP).await;

    assert_eq!(
        r_content,
        format!("{SKIP}\n(question_id: {row_id})"),
        "the skip's R tool_result is the verbatim skip signal + the exact D4 stamp line"
    );

    let (question, answer) = row_by_id(&pool, &row_id).await;
    assert_eq!(question, MOCK_QUESTION_1_OF_2, "the recorded question is the mock's first depth-2 question");
    assert_eq!(answer, SKIP, "the skip signal is stored VERBATIM (no stamp in the library)");

    delete_row(&client, &base_url, &row_id).await;
}

#[tokio::test]
async fn get_question_returns_the_answer_and_metadata() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    const ANSWER: &str = "lookup-recorder-answer-1";

    let (row_id, _r_content, _conv_id, _guard_rec) = record_answer(&client, &base_url, &pool, ANSWER).await;

    let (r_blocks, reply, _guard_lookup) = run_get_question(&client, &base_url, &pool, &row_id).await;
    let r_blocks = r_blocks.as_array().expect("the R content is a block array: {r_blocks}");
    assert_eq!(r_blocks.len(), 1, "the R carries exactly one tool_result: {r_blocks:?}");
    assert_eq!(r_blocks[0]["is_error"], json!(false), "the lookup succeeds: {r_blocks:?}");

    let row_json = r_blocks[0]["content"]
        .as_str()
        .unwrap_or_else(|| panic!("the tool_result content is a string: {r_blocks:?}"))
        .to_string();
    let row: serde_json::Value = serde_json::from_str(&row_json)
        .unwrap_or_else(|e| panic!("the tool_result is a JSON row object: {e} — {row_json}"));
    assert_eq!(row["id"], json!(row_id), "the row's id is the stamped id: {row}");
    assert!(
        row.get("question").is_none(),
        "the question key is absent (plan 0118 Inc 2 — the model has it from query_questions): {row}"
    );
    assert_eq!(row["answer"], json!(ANSWER), "the row's answer is the original verbatim answer: {row}");
    assert!(!row["created_at"].as_str().unwrap_or_default().is_empty(), "created_at is a non-empty string: {row}");
    assert_eq!(
        row["background_included"],
        json!(false),
        "a freshly recorded row is not derived (the suite is single-threaded — no derive between record and lookup): {row}"
    );
    assert_eq!(
        row["created_by"],
        json!("mock-chat-v1"),
        "the provenance is the recording run's model id (stamped server-side by the record-on-answer): {row}"
    );
    assert_eq!(
        reply,
        format!("mock get_question completed: {row_json}"),
        "the terminal A echoes the row JSON verbatim: {reply}"
    );

    delete_row(&client, &base_url, &row_id).await;
}

#[tokio::test]
async fn get_question_returns_latest_state_after_edit() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    const INITIAL: &str = "latest-state-initial";
    const EDITED: &str = "latest-state-edited";

    let (row_id, _r_content, _conv_id, _guard_rec) = record_answer(&client, &base_url, &pool, INITIAL).await;

    let (status, _) =
        patch_json_status(&client, &format!("{base_url}/calibration/questions/{row_id}"), &json!({ "answer": EDITED }))
            .await;
    asserts::status(status, StatusCode::OK);

    let (r_blocks, _reply, _guard_lookup) = run_get_question(&client, &base_url, &pool, &row_id).await;
    let r_blocks = r_blocks.as_array().expect("the R content is a block array: {r_blocks}");
    let row_json = r_blocks[0]["content"]
        .as_str()
        .unwrap_or_else(|| panic!("the tool_result content is a string: {r_blocks:?}"))
        .to_string();
    let row: serde_json::Value = serde_json::from_str(&row_json)
        .unwrap_or_else(|e| panic!("the tool_result is a JSON row object: {e} — {row_json}"));
    assert_eq!(row["id"], json!(row_id), "the row's id is unchanged: {row}");
    assert_eq!(row["answer"], json!(EDITED), "the getter returns the LATEST state (the edited answer): {row}");

    delete_row(&client, &base_url, &row_id).await;
}

#[tokio::test]
async fn get_question_unknown_id_surfaces_error() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    const UNKNOWN: &str = "00000000-0000-0000-0000-000000000000";

    let (r_blocks, reply, _guard) = run_get_question(&client, &base_url, &pool, UNKNOWN).await;
    let r_blocks = r_blocks.as_array().expect("the R content is a block array: {r_blocks}");
    assert_eq!(r_blocks.len(), 1, "the R carries exactly one tool_result: {r_blocks:?}");
    assert_eq!(r_blocks[0]["is_error"], json!(true), "the unknown id is a FAILED tool_result: {r_blocks:?}");
    let content =
        r_blocks[0]["content"].as_str().unwrap_or_else(|| panic!("the tool_result content is a string: {r_blocks:?}"));
    assert!(
        content.contains(&format!("no calibration question with id {UNKNOWN}")),
        "the error names the missing id: {content}"
    );
    assert!(
        reply.contains(&format!("no calibration question with id {UNKNOWN}")),
        "the error is surfaced to the model (no fallback): {reply}"
    );
}
