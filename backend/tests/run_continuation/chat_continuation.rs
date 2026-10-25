//! Plan 0099 inc 7 (point 1b) — the chat flow's continuation pause (D4 / D6).
//!
//! A chat run whose first LLM round returns a continuation tool_use
//! (`ask_calibration` — the `[MOCK_CONTINUATION]` seam's production tool,
//! `continues: true`) must STOP at a resumable C-leaf (role `tool_use`,
//! childless, with the run's `run_id`) instead of EXECUTING the continuation
//! tool. Executing it would echo a `tool_result` (the question posed) and run on
//! to a terminal A (`"mock continuation completed: …"`) — the bug this module
//! pins. A subsequent `continue` with the answer resumes the SAME run to a
//! terminal A.
//!
//! This is the chat-flow half of the D6 design: `continue_advance` already
//! pauses at an all-continuation C (inc 2); the CHAT flow (`run_tool_loop`) now
//! mirrors that split (an all-continuation round pauses at the C; a mixed round
//! executes the non-continuation tools, then pauses on the still-pending
//! continuation). The test drives the run through the PUBLIC chat endpoint (a
//! normal, non-aborted run) and asserts the C-leaf terminal, the ABSENCE of the
//! echo R (the bug signature), and that `continue` completes it.

use reqwest::Client;
use sqlx::sqlite::SqlitePool;

use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_db_pool, get_parsed, post_continue, post_run_stream,
};

use super::{count_nodes, pre_create_conversation};

// ── Local helpers ────────────────────────────────────────────────────────

/// The dense bvcv map for a single-run chain whose head hangs off the (sole) U
/// at variant 1: `{ U_id: 1 }`.
fn bvcv_map(u_id: &str) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    m.insert(u_id.to_string(), serde_json::json!(1));
    serde_json::Value::Object(m)
}

/// The run's head id: the (sole) `tool_use` node at variant 1 (a head keeps
/// variant 1 under its U; run-internal members are variant 0).
async fn get_head_id(pool: &SqlitePool, conv_id: &str) -> String {
    sqlx::query_scalar!(
        "SELECT id FROM conversation_messages WHERE conversation_id = ? AND role = 'tool_use' AND variant = 1",
        conv_id
    )
    .fetch_one(pool)
    .await
    .expect("the run's head (the tool_use variant-1 node) exists")
}

/// The (sole) U node id of a single-turn conversation.
async fn get_u_id(pool: &SqlitePool, conv_id: &str) -> String {
    sqlx::query_scalar!("SELECT id FROM conversation_messages WHERE conversation_id = ? AND role = 'user'", conv_id)
        .fetch_one(pool)
        .await
        .expect("the conversation's single U node exists")
}

/// The content blocks of a node (decoded from the `content` column): a JSON
/// array of block objects, e.g. `{"type": "tool_use", "id": …, "name": …}`.
async fn get_node_blocks(pool: &SqlitePool, node_id: &str) -> serde_json::Value {
    let content: String = sqlx::query_scalar!("SELECT content FROM conversation_messages WHERE id = ?", node_id)
        .fetch_one(pool)
        .await
        .expect("the node exists");
    serde_json::from_str(&content).expect("the node's content column is a JSON block array")
}

/// The `[MOCK_CONTINUATION]` seam's depth-1 pause question. The mock question
/// text is seam-local, and this test's answer (`42c`) is distinct from the
/// other recording tests' answers, so the (question, answer) row lookup stays
/// unambiguous across concurrent tests against the shared global library.
const CONT_QUESTION_1_1: &str = "mock continuation question (pause 1/1 of the run)";

/// `GET /calibration/questions` — the full global list (may carry pre-existing
/// rows; callers locate their own rows by (question, answer)).
async fn list_library(client: &Client, base_url: &str) -> serde_json::Value {
    let (status, value) = get_parsed(client, &format!("{base_url}/calibration/questions")).await;
    assert_eq!(status.as_u16(), 200, "GET /calibration/questions: {status}");
    value
}

/// All library rows whose question AND answer match exactly (concurrency-safe:
/// the mock question text is seam-local, and the per-test answer
/// disambiguates the tests from each other).
fn matching_rows(list: &serde_json::Value, question: &str, answer: &str) -> Vec<serde_json::Value> {
    list.as_array()
        .expect("the library list is an array")
        .iter()
        .filter(|row| row["question"] == question && row["answer"] == answer)
        .cloned()
        .collect()
}

/// Delete one library row via the public DELETE endpoint.
async fn delete_row(client: &Client, base_url: &str, row_id: &str) {
    let (status, text) =
        delete_json_status(client, &format!("{base_url}/calibration/questions/{row_id}"), &serde_json::json!({})).await;
    assert_eq!(status.as_u16(), 200, "the library row is deleted: {status}, {text}");
}

// ── Tests ────────────────────────────────────────────────────────────────

/// A `[MOCK_CONTINUATION]` chat ends at a RESUMABLE C-leaf (role `tool_use`, the
/// `ask_calibration` tool_use, childless, carrying the run's `run_id`) — NOT by
/// executing the continuation tool (no echo R, no terminal A). A subsequent
/// `continue` with the answer resumes the SAME run to a terminal A.
///
/// The bug this pins (point 1b): the chat flow (`run_tool_loop`) used to execute
/// EVERY tool in a round unconditionally, so a `[MOCK_CONTINUATION]` chat ran
/// `ask_calibration` (echoing a `tool_result` as an R) and then ran on to a
/// terminal A (`"mock continuation completed: …"`). The fix mirrors
/// `continue_advance`'s D6 split: an all-continuation round pauses at the C.
#[tokio::test]
async fn chat_continuation_pauses_at_c_leaf_and_continue_completes() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // A NORMAL (non-aborted) chat whose first round is a continuation pause.
    // `ask_calibration` is in the offered set, so the mock emits its
    // continuation tool_use (`mock_tu_1`) on the first round.
    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "[MOCK_CONTINUATION]",
        "model_id": "mock-chat-v1",
        "tools": ["ask_calibration"],
    });
    let lines = post_run_stream(&client, &format!("{base_url}/"), &body).await;

    // The run terminated (a final type-less line is present) — but at a PAUSE,
    // not a completion.
    assert!(lines.iter().any(|l| l.get("type").is_none()), "the run terminated (a final line is present): {lines:?}");

    // The relayed message lines are EXACTLY [U, C] — no R (the bug signature:
    // the pre-fix run relayed an R carrying the echo), no terminal A.
    let relayed: Vec<&serde_json::Value> = lines.iter().filter(|l| l["type"] == "message").collect();
    assert_eq!(relayed.len(), 2, "exactly 2 relayed nodes (U, C) — no echo R, no terminal A: {lines:?}");
    assert_eq!(relayed[0]["message"]["role"], "user", "line 0 is U: {lines:?}");
    assert_eq!(relayed[1]["message"]["role"], "tool_use", "line 1 is the continuation-pause C: {lines:?}");

    // The final line is a well-formed chat completion whose assistant node is
    // the C-leaf (not a terminal A), and whose reply is null (a pause, not a
    // completion).
    let final_line =
        lines.iter().find(|l| l.get("type").is_none()).expect("the final (type-less) line is present: {lines:?}");
    assert_eq!(final_line["conversation_id"], conv_id, "the final line's conversation_id matches: {final_line}");
    assert!(final_line["reply"].is_null(), "the pause carries no reply (reply is null): {final_line}");

    // DB: the run halted at the C-leaf. U + C persisted; NO R (the bug
    // signature — the pre-fix run persisted an R carrying the echo);
    // NO terminal A.
    assert_eq!(count_nodes(&pool, &conv_id, "user", "text").await, 1, "U persisted");
    assert_eq!(count_nodes(&pool, &conv_id, "tool_use", "tool_use").await, 1, "C (head) persisted");
    assert_eq!(
        count_nodes(&pool, &conv_id, "tool_result", "tool_result").await,
        0,
        "NO R — the continuation tool was NOT executed (no echo): the bug signature"
    );
    assert_eq!(count_nodes(&pool, &conv_id, "assistant", "text").await, 0, "NO terminal A — the run paused at the C");

    // The C-leaf is the final line's assistant node, and it is a RESUMABLE
    // continuation pause: role tool_use, childless, carrying the ask_calibration
    // tool_use (`mock_tu_1`) and the run's `run_id` (`'r_' || its own id).
    let u_id = get_u_id(&pool, &conv_id).await;
    let head_id = get_head_id(&pool, &conv_id).await;
    assert_eq!(
        final_line["assistant_message_id"], head_id,
        "the final line's assistant node is the continuation-pause C: {final_line}"
    );
    assert_eq!(final_line["user_message_id"], u_id, "the final line's user node is the U: {final_line}");
    let c_blocks = get_node_blocks(&pool, &head_id).await;
    let c_blocks = c_blocks.as_array().expect("the C content is a block array: {c_blocks}");
    assert_eq!(c_blocks.len(), 1, "the C carries exactly one tool_use: {c_blocks:?}");
    assert_eq!(c_blocks[0]["type"], "tool_use");
    assert_eq!(c_blocks[0]["id"], "mock_tu_1", "the pending tool_use is mock_tu_1: {c_blocks:?}");
    assert_eq!(c_blocks[0]["name"], "ask_calibration", "the pending tool_use is the continuation tool: {c_blocks:?}");
    let c_run_id: Option<String> =
        sqlx::query_scalar!("SELECT run_id FROM conversation_messages WHERE id = ?", &head_id)
            .fetch_one(&pool)
            .await
            .expect("the C row exists");
    assert_eq!(c_run_id, Some(format!("r_{head_id}")), "the C's run_id is 'r_' || its own id: {c_run_id:?}");
    // The C is CHILDLESS (a leaf): it has no descendant in the conversation.
    let child_count: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE parent_message_id = ?", &head_id)
            .fetch_one(&pool)
            .await
            .expect("count the C's children");
    assert_eq!(child_count, 0, "the C-leaf is childless (a resumable leaf): {child_count} children");

    // Resume the SAME run with the continuation answer → terminal A. The run_id
    // is unchanged (the same run advanced, D5); new_messages is [R (the answer),
    // A (the terminal)].
    let run_id = format!("r_{head_id}");
    let bvcv = bvcv_map(&u_id);
    let continue_body = serde_json::json!({
        "run_id": run_id,
        "tools": ["ask_calibration"],
        "answers": [{ "tool_use_id": "mock_tu_1", "content": "42c" }],
        "branch_viewed_child_variant": bvcv,
    });
    let resp = post_continue::<serde_json::Value>(
        &client,
        &format!("{base_url}/conversations/{conv_id}/continue"),
        &continue_body,
    )
    .await;

    assert_eq!(resp["completed"], true, "the run completed (terminal A): {resp}");
    assert_eq!(resp["run_id"], run_id, "the run_id is unchanged (the same run advanced, D5): {resp}");
    assert_eq!(resp["conversation_id"], conv_id, "the conversation_id matches: {resp}");

    // Record-on-answer: the answered `ask_calibration` pause recorded a
    // calibration_questions row (the library stores the answer verbatim) and
    // stamped the R content with the question_id — so the reply (which echoes
    // the last tool result content verbatim, wire = DB) carries the stamp.
    let list = list_library(&client, &base_url).await;
    let rows = matching_rows(&list, CONT_QUESTION_1_1, "42c");
    assert_eq!(rows.len(), 1, "exactly one library row for (question, answer): {rows:?}");
    let row_id = rows[0]["id"].as_str().expect("the library row carries an id").to_string();
    assert_eq!(
        resp["reply"],
        format!("mock continuation completed: 42c\n(question_id: {row_id})"),
        "the reply echoes the stamped answer: {resp}"
    );
    assert_eq!(resp["final_leaf"]["role"], "assistant", "the final leaf is a terminal A: {resp}");
    let new_messages = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new_messages.len(), 2, "new_messages has 2 nodes (R, A): {resp}");
    assert_eq!(new_messages[0]["role"], "tool_result", "new_messages[0] is the R (the answer): {resp}");
    assert_eq!(new_messages[1]["role"], "assistant", "new_messages[1] is the terminal A: {resp}");

    // The persisted chain matches: U, C (head), R (the answer), A (terminal).
    assert_eq!(count_nodes(&pool, &conv_id, "user", "text").await, 1, "U persisted");
    assert_eq!(count_nodes(&pool, &conv_id, "tool_use", "tool_use").await, 1, "C (head) persisted");
    assert_eq!(count_nodes(&pool, &conv_id, "tool_result", "tool_result").await, 1, "R (the answer) persisted");
    assert_eq!(count_nodes(&pool, &conv_id, "assistant", "text").await, 1, "A (terminal) persisted");

    // Cleanup: delete the test's own calibration_questions row (the library is
    // global and the tests run concurrently).
    delete_row(&client, &base_url, &row_id).await;
}
