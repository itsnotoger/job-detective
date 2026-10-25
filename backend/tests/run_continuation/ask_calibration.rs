//! Plan 0048 inc 3a — the `ask_calibration` embedded continuation tool,
//! driven end-to-end through the PUBLIC API (the mock seam
//! `[MOCK_ASK_CALIBRATION]` makes the mock emit the PRODUCTION tool — a
//! test-only marker, no DSL hack: every run is driven by the same
//! chat / continue / branch / fork / delete endpoints a frontend user
//! would call).
//!
//! Pins:
//! - the chat flow PAUSES at a resumable C-leaf (a legal paused state — the
//!   run ends there, `reply` null, the C childless with the run's run_id);
//! - `continue` with the answer resumes the SAME run to a terminal A and
//!   records the Q&A in the durable calibration library (D3) — the question
//!   from the tool_use, the answer VERBATIM (D10); one answered tool_use
//!   yields EXACTLY one row (a re-`continue` 400s and records nothing);
//! - the skip signal (`[skipped]`, D2) completes the run and records a row
//!   for the skip (the same value is stored, D10);
//! - the generalized validation still rejects a TRUNCATED (non-continuation
//!   pending) run given an answer — `ask_calibration` did not weaken it;
//! - edit ops (branch / fork / delete_run) under the paused run behave per
//!   0099 D6; chat under the paused run is rejected by the generation gate;
//! - deleting the run that produced an answer keeps the durable library row
//!   (D4: the library is not GC'd with conversation content — there is no
//!   conversation-delete endpoint; the run subtree is the deepest
//!   conversation-content delete the public API offers, and the row has no
//!   `conversation_id` column and no FK cascade to the conversation);
//! - record-on-answer is keyed on the tool's `records_calibration` flag
//!   (true only for `ask_calibration`), NOT the tool name — non-continuation
//!   (executed) tools record NOTHING.
//!
//! Concurrency hygiene: the library is GLOBAL (plan 0048 D1) and the test
//! suite runs in parallel against one DB. The mock-generated question text
//! (`MOCK_QUESTION`) is only ever produced by THIS module's runs, and each
//! recording test uses a DISTINCT answer — so locating a row by
//! (question, answer) is unambiguous across concurrent tests. Each test
//! deletes its own row (public DELETE) and conversation before finishing.

use reqwest::Client;
use sqlx::sqlite::SqlitePool;

use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_db_pool, get_parsed, post_continue, post_json_status,
    post_run_stream,
};

use super::{count_nodes, pre_create_conversation};

/// The mock's deterministic question for a depth-1 `[MOCK_ASK_CALIBRATION]`
/// run (only ever produced by this module's runs).
const MOCK_QUESTION: &str = "mock calibration question (pause 1/1 of the run)";

// ── Local helpers ────────────────────────────────────────────────────────

/// The dense bvcv map for a single-run chain whose head hangs off the (sole) U
/// at variant 1: `{ U_id: 1 }`.
fn bvcv_map(u_id: &str) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    m.insert(u_id.to_string(), serde_json::json!(1));
    serde_json::Value::Object(m)
}

/// The (sole) U node id of a single-turn conversation.
async fn get_u_id(pool: &SqlitePool, conv_id: &str) -> String {
    sqlx::query_scalar!("SELECT id FROM conversation_messages WHERE conversation_id = ? AND role = 'user'", conv_id)
        .fetch_one(pool)
        .await
        .expect("the conversation's single U node exists")
}

/// The run's head id: the `tool_use` node at variant 1 with the highest id
/// (a head keeps variant 1 under its U; run-internal members are variant 0).
/// `MAX(id)` is safe for uuid text ids only as a "some head" selector when
/// exactly one head exists — the single-head tests use this; the
/// multi-head test (branch) counts instead.
async fn get_head_id(pool: &SqlitePool, conv_id: &str) -> String {
    sqlx::query_scalar!(
        "SELECT id FROM conversation_messages WHERE conversation_id = ? AND role = 'tool_use' AND variant = 1",
        conv_id
    )
    .fetch_one(pool)
    .await
    .expect("the run's head (the tool_use variant-1 node) exists")
}

/// The (sole) R node id of a single-answer conversation.
async fn get_r_id(pool: &SqlitePool, conv_id: &str) -> String {
    sqlx::query_scalar!(
        "SELECT id FROM conversation_messages WHERE conversation_id = ? AND role = 'tool_result'",
        conv_id
    )
    .fetch_one(pool)
    .await
    .expect("the conversation's single R node exists")
}

/// The (sole) terminal A node id of a single-turn conversation (a completing run).
async fn get_a_id(pool: &SqlitePool, conv_id: &str) -> String {
    sqlx::query_scalar!(
        "SELECT id FROM conversation_messages WHERE conversation_id = ? AND role = 'assistant'",
        conv_id
    )
    .fetch_one(pool)
    .await
    .expect("the conversation's terminal A node exists")
}

/// The content blocks of a node (decoded from the `content` column): a JSON
/// array of block objects.
async fn get_node_blocks(pool: &SqlitePool, node_id: &str) -> serde_json::Value {
    let content: String = sqlx::query_scalar!("SELECT content FROM conversation_messages WHERE id = ?", node_id)
        .fetch_one(pool)
        .await
        .expect("the node exists");
    serde_json::from_str(&content).expect("the node's content column is a JSON block array")
}

/// Count the direct children of a node (nodes whose parent_message_id = id).
async fn count_children(pool: &SqlitePool, parent_id: &str) -> i64 {
    sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE parent_message_id = ?", parent_id)
        .fetch_one(pool)
        .await
        .expect("count the node's children")
}

/// `GET /calibration/questions` — the full global list (may carry pre-existing
/// rows; callers locate their own rows by (question, answer)).
async fn list_library(client: &Client, base_url: &str) -> serde_json::Value {
    let (status, value) = get_parsed(client, &format!("{base_url}/calibration/questions")).await;
    assert_eq!(status.as_u16(), 200, "GET /calibration/questions: {status}");
    value
}

/// All library rows whose question AND answer match exactly (concurrency-safe:
/// the mock question text is module-local, and the per-test answer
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

/// Drive a `[MOCK_ASK_CALIBRATION]` chat to its continuation pause (a
/// childless C-leaf — a legal paused state) and return `(u_id, head_id)`.
async fn pause_ask_calibration(client: &Client, base_url: &str, pool: &SqlitePool, conv_id: &str) -> (String, String) {
    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "[MOCK_ASK_CALIBRATION]",
        "model_id": "mock-chat-v1",
        "tools": ["ask_calibration"],
    });
    let lines = post_run_stream(client, &format!("{base_url}/"), &body).await;
    let final_line = lines
        .iter()
        .find(|l| l.get("type").is_none())
        .unwrap_or_else(|| panic!("the run terminated (a final line is present): {lines:?}"));
    assert!(final_line["reply"].is_null(), "the pause carries no reply (a legal paused state): {final_line}");
    let u_id = get_u_id(pool, conv_id).await;
    let head_id = get_head_id(pool, conv_id).await;
    (u_id, head_id)
}

/// Answer a paused `ask_calibration` run (form A) with `answer` and return the
/// final (type-less) continue line.
async fn continue_with_answer(
    client: &Client,
    base_url: &str,
    conv_id: &str,
    run_id: &str,
    u_id: &str,
    answer: &str,
) -> serde_json::Value {
    let continue_body = serde_json::json!({
        "run_id": run_id,
        "tools": ["ask_calibration"],
        "answers": [{ "tool_use_id": "mock_tu_1", "content": answer }],
        "branch_viewed_child_variant": bvcv_map(u_id),
    });
    post_continue::<serde_json::Value>(client, &format!("{base_url}/conversations/{conv_id}/continue"), &continue_body)
        .await
}

/// Leave a C-leaf with a pending NON-continuation tool (query_sql): complete a
/// `[MOCK_NATIVE_TOOL]` run (U→C→R→A) then delete its A and R nodes (public
/// DELETE). 0111 D6: a generation outlives its client connection, so a mid-run
/// drop no longer leaves a C-leaf (the run would execute the tool and commit R,
/// then A). A `stop` also cannot reach a C-leaf (the unit-2 tx that commits R
/// is atomic — no yield between the post-C check and the R commit); it is
/// reached by complete-then-delete, the faithful public-API simulation of a run
/// interrupted between unit 1 (C) and unit 2 (R). Returns `(u_id, head_id)`
/// (head_id is the C).
async fn make_c_leaf(client: &Client, base_url: &str, pool: &SqlitePool, conv_id: &str) -> (String, String) {
    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "[MOCK_NATIVE_TOOL]",
        "model_id": "mock-chat-v1",
        "tools": ["query_sql"],
    });
    post_run_stream(client, &format!("{base_url}/"), &body).await;
    let u_id = get_u_id(pool, conv_id).await;
    let head_id = get_head_id(pool, conv_id).await; // the C (head)
    let a_id = get_a_id(pool, conv_id).await;
    let r_id = get_r_id(pool, conv_id).await;
    let delete_body =
        serde_json::json!({ "branch_viewed_child_variant": bvcv_map(&u_id), "delete_sibling_set": false });
    let (status, text) =
        delete_json_status(client, &format!("{base_url}/conversations/{conv_id}/messages/{a_id}"), &delete_body).await;
    assert!(status.is_success(), "deleting the terminal A leaf is allowed: {status}, {text}");
    let (status, text) =
        delete_json_status(client, &format!("{base_url}/conversations/{conv_id}/messages/{r_id}"), &delete_body).await;
    assert!(status.is_success(), "deleting the R leaf is allowed: {status}, {text}");
    assert_eq!(count_nodes(pool, conv_id, "assistant", "text").await, 0, "A is gone");
    assert_eq!(count_nodes(pool, conv_id, "tool_result", "tool_result").await, 0, "R is gone");
    (u_id, head_id)
}

// ── 1. the chat flow pauses at a resumable C-leaf ─────────────────────────

/// A `[MOCK_ASK_CALIBRATION]` chat ends at a RESUMABLE C-leaf (role `tool_use`,
/// the `ask_calibration` tool_use, childless, carrying the run's `run_id`) —
/// a legal paused state, NOT by executing the tool (no echo R, no terminal
/// A). The C carries the question + choices that the user will answer via
/// `continue`.
#[tokio::test]
async fn ask_calibration_chat_pauses_at_c_leaf() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "[MOCK_ASK_CALIBRATION]",
        "model_id": "mock-chat-v1",
        "tools": ["ask_calibration"],
    });
    let lines = post_run_stream(&client, &format!("{base_url}/"), &body).await;

    // The run terminated (a final type-less line is present) — at a PAUSE,
    // not a completion.
    let final_line =
        lines.iter().find(|l| l.get("type").is_none()).expect("the final (type-less) line is present: {lines:?}");
    assert_eq!(final_line["conversation_id"], conv_id, "the final line's conversation_id matches: {final_line}");
    assert!(final_line["reply"].is_null(), "the pause carries no reply (reply is null): {final_line}");

    // The relayed message lines are EXACTLY [U, C] — no R (the tool was NOT
    // executed), no terminal A.
    let relayed: Vec<&serde_json::Value> = lines.iter().filter(|l| l["type"] == "message").collect();
    assert_eq!(relayed.len(), 2, "exactly 2 relayed nodes (U, C) — no echo R, no terminal A: {lines:?}");
    assert_eq!(relayed[0]["message"]["role"], "user", "line 0 is U: {lines:?}");
    assert_eq!(relayed[1]["message"]["role"], "tool_use", "line 1 is the continuation-pause C: {lines:?}");

    // DB: U + C persisted; NO R; NO terminal A.
    assert_eq!(count_nodes(&pool, &conv_id, "user", "text").await, 1, "U persisted");
    assert_eq!(count_nodes(&pool, &conv_id, "tool_use", "tool_use").await, 1, "C (head) persisted");
    assert_eq!(
        count_nodes(&pool, &conv_id, "tool_result", "tool_result").await,
        0,
        "NO R — the continuation tool was NOT executed (no echo)"
    );
    assert_eq!(count_nodes(&pool, &conv_id, "assistant", "text").await, 0, "NO terminal A — the run paused at the C");

    // The C-leaf: role tool_use, childless, carrying the ask_calibration
    // tool_use (`mock_tu_1`) with its question + choices, and the run's
    // `run_id` (`'r_' || its own id).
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
    assert_eq!(c_blocks[0]["name"], "ask_calibration", "the pending tool_use is ask_calibration: {c_blocks:?}");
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
}

// ── 2. continue records the Q&A (D3 / D10), exactly once ──────────────────

/// `continue` with the answer resumes the SAME run to a terminal A (the reply
/// echoes the STAMPED tool_result — wire = DB, D4) AND records the Q&A in the
/// durable calibration library (D3): the question from the tool_use, the
/// answer VERBATIM (D10) — the stamp line never enters the library. A
/// re-`continue` of the completed run 400s and records NOTHING — one answered
/// tool_use yields exactly one row.
#[tokio::test]
async fn ask_calibration_continue_records_qa_verbatim_once() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    let (u_id, head_id) = pause_ask_calibration(&client, &base_url, &pool, &conv_id).await;
    let run_id = format!("r_{head_id}");

    const ANSWER: &str = "Choice A";
    let resp = continue_with_answer(&client, &base_url, &conv_id, &run_id, &u_id, ANSWER).await;

    assert_eq!(resp["completed"], true, "the run completed (terminal A): {resp}");
    assert_eq!(resp["run_id"], run_id, "the run_id is unchanged (the same run advanced, D5): {resp}");
    assert_eq!(resp["conversation_id"], conv_id, "the conversation_id matches: {resp}");
    assert_eq!(resp["final_leaf"]["role"], "assistant", "the final leaf is a terminal A: {resp}");
    let new_messages = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new_messages.len(), 2, "new_messages has 2 nodes (R, A): {resp}");
    assert_eq!(new_messages[0]["role"], "tool_result", "new_messages[0] is the R (the answer): {resp}");
    assert_eq!(new_messages[1]["role"], "assistant", "new_messages[1] is the terminal A: {resp}");

    // The persisted chain: U, C (head), R (the answer), A (terminal).
    assert_eq!(count_nodes(&pool, &conv_id, "user", "text").await, 1, "U persisted");
    assert_eq!(count_nodes(&pool, &conv_id, "tool_use", "tool_use").await, 1, "C (head) persisted");
    assert_eq!(count_nodes(&pool, &conv_id, "tool_result", "tool_result").await, 1, "R (the answer) persisted");
    assert_eq!(count_nodes(&pool, &conv_id, "assistant", "text").await, 1, "A (terminal) persisted");

    // RECORD-ON-ANSWER (D3): exactly one durable row — the question from the
    // tool_use, the answer VERBATIM (D10).
    let list = list_library(&client, &base_url).await;
    let rows = matching_rows(&list, MOCK_QUESTION, ANSWER);
    assert_eq!(rows.len(), 1, "exactly one library row for the answered question: {list}");
    let row_id = rows[0]["id"].as_str().expect("the row has an id: {list}").to_string();

    // D4 stamping: the persisted R is the verbatim answer PLUS the stamp line
    // on a new line, and the stamped id IS the row's id. Wire = DB: the mock
    // echoes exactly what it received, so the reply carries the stamp too —
    // while the library's `answer` column stays verbatim (invariant (a)).
    let r_id = get_r_id(&pool, &conv_id).await;
    let r_blocks = get_node_blocks(&pool, &r_id).await;
    let r_blocks = r_blocks.as_array().expect("the R content is a block array: {r_blocks}");
    assert_eq!(r_blocks.len(), 1, "the R carries exactly one tool_result: {r_blocks:?}");
    assert_eq!(r_blocks[0]["type"], "tool_result", "the R block is a tool_result: {r_blocks:?}");
    let r_content = r_blocks[0]["content"].as_str().expect("the tool_result content is a string: {r_blocks:?}");
    assert_eq!(
        r_content,
        format!("{ANSWER}\n(question_id: {row_id})"),
        "the persisted R is the verbatim answer + the stamp line (D4), the stamp id being the row id: {r_content:?}"
    );
    assert_eq!(
        resp["reply"],
        format!("mock ask_calibration completed: {r_content}"),
        "the reply echoes the STAMPED tool_result verbatim (wire = DB): {resp}"
    );

    // Idempotency: re-continuing the completed run is a 400 (the leaf is the
    // terminal A) and records NOTHING.
    let continue_body = serde_json::json!({
        "run_id": run_id,
        "tools": ["ask_calibration"],
        "answers": [{ "tool_use_id": "mock_tu_1", "content": ANSWER }],
        "branch_viewed_child_variant": bvcv_map(&u_id),
    });
    let (status, text) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/continue"), &continue_body).await;
    assert_eq!(status.as_u16(), 400, "re-continuing a completed run is a 400: {status}, {text}");
    let err: serde_json::Value = serde_json::from_str(&text).expect("the error body is valid JSON: {text}");
    assert!(
        err["error"].as_str().unwrap_or_default().contains("already completed"),
        "names the terminal A (nothing to advance): {text}"
    );

    let list2 = list_library(&client, &base_url).await;
    assert_eq!(
        matching_rows(&list2, MOCK_QUESTION, ANSWER).len(),
        1,
        "still exactly one row (no duplicate on re-processing): {list2}"
    );

    // Explicit cleanup: the library is global — delete the row (the
    // conversation delete does not cascade to it).
    delete_row(&client, &base_url, &row_id).await;
}

// ── 3. the skip signal records a row (D2 / D10) ───────────────────────────

/// A skip is the user's cancel choice: `continue` with the concise skip signal
/// `[skipped]` completes the run (the model receives it as the tool_result)
/// and records a row for the skip — the SAME value stored verbatim as the
/// row's answer (D10). The skip is stamped like any answer (D4): the persisted
/// R (and thus the reply) carries the row's id, while the library stays
/// verbatim.
#[tokio::test]
async fn ask_calibration_skip_records_row() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    let (u_id, head_id) = pause_ask_calibration(&client, &base_url, &pool, &conv_id).await;
    let run_id = format!("r_{head_id}");

    const SKIP: &str = "[skipped]";
    let resp = continue_with_answer(&client, &base_url, &conv_id, &run_id, &u_id, SKIP).await;

    assert_eq!(resp["completed"], true, "the skip completes the run (terminal A): {resp}");

    // The skip is recorded like any answer — a row for EVERY question,
    // including skips (D3/D10).
    let list = list_library(&client, &base_url).await;
    let rows = matching_rows(&list, MOCK_QUESTION, SKIP);
    assert_eq!(rows.len(), 1, "the skip records a row (the answer is the skip signal, verbatim): {list}");
    let row_id = rows[0]["id"].as_str().expect("the row has an id: {list}").to_string();

    // D4 stamping applies to the skip too: the persisted R is the verbatim
    // signal PLUS the stamp line (the stamp id IS the row's id), and wire = DB
    // — the reply carries the stamp. The library stays verbatim.
    let r_id = get_r_id(&pool, &conv_id).await;
    let r_blocks = get_node_blocks(&pool, &r_id).await;
    let r_blocks = r_blocks.as_array().expect("the R content is a block array: {r_blocks}");
    assert_eq!(r_blocks.len(), 1, "the R carries exactly one tool_result: {r_blocks:?}");
    assert_eq!(r_blocks[0]["type"], "tool_result", "the R block is a tool_result: {r_blocks:?}");
    let r_content = r_blocks[0]["content"].as_str().expect("the tool_result content is a string: {r_blocks:?}");
    assert_eq!(
        r_content,
        format!("{SKIP}\n(question_id: {row_id})"),
        "the skip's persisted R is the verbatim signal + the stamp line (D4), the stamp id being the row id: {r_content:?}"
    );
    assert_eq!(
        resp["reply"],
        format!("mock ask_calibration completed: {r_content}"),
        "the reply echoes the STAMPED skip signal verbatim (wire = DB): {resp}"
    );

    delete_row(&client, &base_url, &row_id).await;
}

// ── 4. a truncated (non-continuation pending) run is still illegal ────────

/// The generalized validation did not weaken: a TRUNCATED run (a C-leaf with a
/// pending NON-continuation tool_use) given an answer is still rejected — the
/// tools are executed via `continue`, not answered.
#[tokio::test]
async fn truncated_run_rejects_answer() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // A C-leaf with a pending non-continuation tool (query_sql — the run was
    // interrupted mid-round, before the tool executed). 0111 D6: a drop no
    // longer leaves this state (the run would execute the tool and commit R);
    // `make_c_leaf` reaches it by complete-then-delete.
    let (u_id, head_id) = make_c_leaf(&client, &base_url, &pool, &conv_id).await;

    // The pending tool_use id (the answer would have to name it).
    let c_blocks = get_node_blocks(&pool, &head_id).await;
    let c_blocks = c_blocks.as_array().expect("the C content is a block array: {c_blocks}");
    let pending_id = c_blocks.iter().find(|b| b["type"] == "tool_use").expect("the C carries a tool_use: {c_blocks:?}")
        ["id"]
        .as_str()
        .expect("the tool_use has an id: {c_blocks:?}")
        .to_string();

    let continue_body = serde_json::json!({
        "run_id": format!("r_{head_id}"),
        "tools": ["query_sql"],
        "answers": [{ "tool_use_id": pending_id, "content": "x" }],
        "branch_viewed_child_variant": bvcv_map(&u_id),
    });
    let (status, text) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/continue"), &continue_body).await;
    assert_eq!(status.as_u16(), 400, "a truncated run given an answer is a 400: {status}, {text}");
    let err: serde_json::Value = serde_json::from_str(&text).expect("the error body is valid JSON: {text}");
    let err = err["error"].as_str().unwrap_or_default();
    assert!(
        err.contains("non-continuation tool_use(s) still pending"),
        "names the state (pending non-continuation tool_use — they will be executed, not answered): {text}"
    );
    assert!(err.contains("no answers are expected"), "rejects the answer: {text}");
}

// ── 5. edit ops under the paused run behave per 0099 D6 ───────────────────

/// branch under a paused `ask_calibration` run re-runs the run and pauses
/// again at a FRESH sibling C (variant 2) — the branch is legal and the new
/// head is a fresh continuation pause.
#[tokio::test]
async fn ask_calibration_branch_under_pause() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    let (u_id, head_id) = pause_ask_calibration(&client, &base_url, &pool, &conv_id).await;
    let run_id = format!("r_{head_id}");
    assert_eq!(count_children(&pool, &u_id).await, 1, "pre-branch: the U has one child (the head C)");

    let body = serde_json::json!({
        "run_id": run_id,
        "tools": ["ask_calibration"],
        "branch_viewed_child_variant": bvcv_map(&u_id),
    });
    let lines = post_run_stream(&client, &format!("{base_url}/conversations/{conv_id}/branch"), &body).await;
    assert!(
        !lines.iter().any(|l| l.get("type").and_then(|t| t.as_str()) == Some("error")),
        "the branch did not error: {lines:?}"
    );
    let final_line = lines
        .iter()
        .find(|line| line.get("type").is_none())
        .unwrap_or_else(|| panic!("the branch completed (a type-less final line is present): {lines:?}"));
    assert_eq!(final_line["variant"], 2, "the new head is a fresh sibling variant (2) under the U: {final_line}");

    assert_eq!(count_children(&pool, &u_id).await, 2, "the U now has two children (the old + the new head C)");
    assert_eq!(
        count_nodes(&pool, &conv_id, "tool_use", "tool_use").await,
        2,
        "two C heads (the re-run paused again at its own C)"
    );
    assert_eq!(count_nodes(&pool, &conv_id, "assistant", "text").await, 0, "no terminal A (the re-run paused)");
}

/// fork at a paused `ask_calibration` run's head C clones the visible path
/// (U' → C') into a NEW conversation whose C is a fresh continuation pause
/// (childless, carrying the clone's run_id).
#[tokio::test]
async fn ask_calibration_fork_under_pause() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    let (u_id, head_id) = pause_ask_calibration(&client, &base_url, &pool, &conv_id).await;

    let body = serde_json::json!({
        "forking_point_id": head_id,
        "branch_viewed_child_variant": bvcv_map(&u_id),
    });
    let (status, text) = post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/fork"), &body).await;
    assert!(status.is_success(), "fork under a continuation-pause C is legal: {status}, {text}");
    let fork: serde_json::Value = serde_json::from_str(&text).expect("the fork body is valid JSON: {text}");
    let new_conv_id = fork["id"].as_str().expect("the fork response has an id: {text}").to_string();
    guard.track(&new_conv_id);

    // The clone is U' → C' (one user + one tool_use node; no R, no A).
    assert_eq!(count_nodes(&pool, &new_conv_id, "user", "text").await, 1, "the clone has one U node");
    assert_eq!(
        count_nodes(&pool, &new_conv_id, "tool_use", "tool_use").await,
        1,
        "the clone has one C node (the pending head)"
    );
    assert_eq!(count_nodes(&pool, &new_conv_id, "tool_result", "tool_result").await, 0, "the clone has no R");
    assert_eq!(count_nodes(&pool, &new_conv_id, "assistant", "text").await, 0, "the clone has no terminal A");

    // The clone's C is a fresh continuation pause: the ask_calibration
    // tool_use, childless, carrying the clone's run_id.
    let clone_head: String = sqlx::query_scalar!(
        "SELECT id FROM conversation_messages WHERE conversation_id = ? AND role = 'tool_use' AND variant = 1",
        &new_conv_id
    )
    .fetch_one(&pool)
    .await
    .expect("the clone's C head exists");
    let c_blocks = get_node_blocks(&pool, &clone_head).await;
    let c_blocks = c_blocks.as_array().expect("the clone's C content is a block array: {c_blocks}");
    assert_eq!(c_blocks[0]["name"], "ask_calibration", "the clone's pending tool_use is ask_calibration: {c_blocks:?}");
    let c_run_id: Option<String> =
        sqlx::query_scalar!("SELECT run_id FROM conversation_messages WHERE id = ?", &clone_head)
            .fetch_one(&pool)
            .await
            .expect("the clone's C row exists");
    assert_eq!(c_run_id, Some(format!("r_{clone_head}")), "the clone's C carries the clone's run_id: {c_run_id:?}");
    assert_eq!(count_children(&pool, &clone_head).await, 0, "the clone's C is childless (a resumable leaf)");
}

/// delete_run under a paused `ask_calibration` run deletes the run subtree (the
/// head C), leaving the U as a childless leaf.
#[tokio::test]
async fn ask_calibration_delete_run_under_pause() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    let (u_id, head_id) = pause_ask_calibration(&client, &base_url, &pool, &conv_id).await;
    let run_id = format!("r_{head_id}");

    let body = serde_json::json!({
        "branch_viewed_child_variant": bvcv_map(&u_id),
        "delete_sibling_set": false,
    });
    let (status, text) =
        delete_json_status(&client, &format!("{base_url}/conversations/{conv_id}/runs/{run_id}"), &body).await;
    assert!(status.is_success(), "delete_run under a continuation-pause C is legal: {status}, {text}");

    assert_eq!(
        count_nodes(&pool, &conv_id, "tool_use", "tool_use").await,
        0,
        "the run subtree (the head C) is deleted"
    );
    assert_eq!(count_nodes(&pool, &conv_id, "user", "text").await, 1, "the U remains (now a childless leaf)");
}

// ── 6. chat under the paused run is rejected ──────────────────────────────

/// chat under a paused `ask_calibration` run is rejected by the generation
/// gate, naming the state (a C at a continuation pause) and the specific
/// pending continuation tool_use (mock_tu_1) — the answer comes via `continue`.
#[tokio::test]
async fn ask_calibration_chat_rejected_under_pause() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    let (u_id, head_id) = pause_ask_calibration(&client, &base_url, &pool, &conv_id).await;

    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "hi",
        "model_id": "mock-chat-v1",
        "parent_id": head_id,
        "tools": ["ask_calibration"],
        "branch_viewed_child_variant": bvcv_map(&u_id),
    });
    let (status, text) = post_json_status(&client, &format!("{base_url}/"), &body).await;
    let resp: serde_json::Value = serde_json::from_str(&text).expect("the error body is valid JSON: {text}");
    assert_eq!(status.as_u16(), 400, "chat under a continuation-pause C is a 400: {status}, {text}");
    let err = resp["error"].as_str().unwrap_or_default();
    assert!(err.contains("continuation pause"), "names the state (a C at a continuation pause): {text}");
    assert!(err.contains("mock_tu_1"), "names the pending continuation tool_use (mock_tu_1): {text}");
    assert!(err.contains("answer it with `continue`"), "names the op that answers it (`continue`): {text}");

    // Pre-write: no new nodes were created.
    assert_eq!(count_nodes(&pool, &conv_id, "user", "text").await, 1, "no new U was inserted");
    assert_eq!(count_nodes(&pool, &conv_id, "tool_use", "tool_use").await, 1, "no new C was inserted");
}

// ── 7. D4: the durable library row survives the conversation-content delete ─

/// D4: deleting the run that produced an answer keeps the durable library row.
/// There is no public conversation-delete endpoint; the run subtree (C → R →
/// A) is the deepest conversation-content delete the public API offers. The
/// row has no `conversation_id` column and no FK cascade to the conversation,
/// so it survives — calibration is about the user, not the thread.
#[tokio::test]
async fn ask_calibration_library_row_survives_run_delete() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    let (u_id, head_id) = pause_ask_calibration(&client, &base_url, &pool, &conv_id).await;
    let run_id = format!("r_{head_id}");

    const ANSWER: &str = "Choice B";
    let resp = continue_with_answer(&client, &base_url, &conv_id, &run_id, &u_id, ANSWER).await;
    assert_eq!(resp["completed"], true, "the run completed (terminal A): {resp}");

    let list = list_library(&client, &base_url).await;
    let rows = matching_rows(&list, MOCK_QUESTION, ANSWER);
    assert_eq!(rows.len(), 1, "the answered Q&A is recorded: {list}");
    let row_id = rows[0]["id"].as_str().expect("the row has an id: {list}").to_string();

    // Delete the run that produced the answer (the run subtree C → R → A).
    let delete_body = serde_json::json!({
        "branch_viewed_child_variant": bvcv_map(&u_id),
        "delete_sibling_set": false,
    });
    let (status, text) =
        delete_json_status(&client, &format!("{base_url}/conversations/{conv_id}/runs/{run_id}"), &delete_body).await;
    assert!(status.is_success(), "delete_run of the completed run is legal: {status}, {text}");
    assert_eq!(count_nodes(&pool, &conv_id, "tool_use", "tool_use").await, 0, "the run subtree's head C is deleted");
    assert_eq!(count_nodes(&pool, &conv_id, "tool_result", "tool_result").await, 0, "the run subtree's R is deleted");
    assert_eq!(count_nodes(&pool, &conv_id, "assistant", "text").await, 0, "the run subtree's A is deleted");
    assert_eq!(count_nodes(&pool, &conv_id, "user", "text").await, 1, "the U remains");

    // D4: the durable library row SURVIVES the conversation-content delete.
    let list2 = list_library(&client, &base_url).await;
    assert!(
        matching_rows(&list2, MOCK_QUESTION, ANSWER).iter().any(|r| r["id"] == serde_json::json!(row_id)),
        "the durable row survives the run delete (D4 — the library is not GC'd with conversation content): {list2}"
    );

    delete_row(&client, &base_url, &row_id).await;
}

// ── 8. the batched wire (plan 0115 Inc 0): two parallel calibrations, one
//     continue ─────────────────────────────────────────────────────────────
/// The mock's deterministic questions for a `[MOCK_MULTI_CALIBRATION: 2]` run
/// (two PARALLEL `ask_calibration` tool_uses in one round; only ever produced
/// by this module's runs — the per-test answers disambiguate the rows).
const MOCK_MULTI_Q1: &str = "mock multi calibration question 1/2";
const MOCK_MULTI_Q2: &str = "mock multi calibration question 2/2";

/// The batched wire (plan 0115 Inc 0): a round with TWO parallel
/// `ask_calibration` tool_uses pauses with a 2-element pure-continuation
/// pending set; ONE continue carrying BOTH answers (the batched `answers`
/// array) records BOTH calibration rows ALL-OR-NOTHING (a), and RESUMES the
/// same run to a terminal A in ONE stream / ONE generation (b, c) — the two
/// answers merge into ONE R node (both stamped), not two.
#[tokio::test]
async fn continue_batched_multi_calibration_records_both_and_resumes() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // Drive the two-parallel-calibration run to its pause (a childless C-leaf
    // carrying TWO tool_uses → a 2-element pure-continuation pending set).
    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "[MOCK_MULTI_CALIBRATION: 2]",
        "model_id": "mock-chat-v1",
        "tools": ["ask_calibration"],
    });
    let lines = post_run_stream(&client, &format!("{base_url}/"), &body).await;
    let final_line = lines
        .iter()
        .find(|l| l.get("type").is_none())
        .unwrap_or_else(|| panic!("the run terminated (a final line is present): {lines:?}"));
    assert!(final_line["reply"].is_null(), "the pause carries no reply: {final_line}");
    let u_id = get_u_id(&pool, &conv_id).await;
    let head_id = get_head_id(&pool, &conv_id).await;
    let run_id = format!("r_{head_id}");

    // The C-leaf carries exactly the two parallel tool_uses (the pending set).
    let c_blocks = get_node_blocks(&pool, &head_id).await;
    let c_blocks = c_blocks.as_array().expect("the C content is a block array: {c_blocks}");
    let tu_ids: Vec<&str> = c_blocks
        .iter()
        .filter(|b| b["type"] == "tool_use")
        .map(|b| b["id"].as_str().expect("the tool_use has an id: {b:?}"))
        .collect();
    assert_eq!(
        tu_ids,
        vec!["mock_tu_1", "mock_tu_2"],
        "the C carries exactly the two parallel tool_uses (the pending set): {c_blocks:?}"
    );

    // THE BATCHED WIRE: ONE continue carrying BOTH answers (a 2-element
    // `answers` array — the rename `answer` → `answers` is the wire).
    let continue_body = serde_json::json!({
        "run_id": run_id,
        "tools": ["ask_calibration"],
        "answers": [
            { "tool_use_id": "mock_tu_1", "content": "multi answer one" },
            { "tool_use_id": "mock_tu_2", "content": "multi answer two" }
        ],
        "branch_viewed_child_variant": bvcv_map(&u_id),
    });
    let (status, raw) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/continue"), &continue_body).await;
    assert_eq!(status.as_u16(), 200, "the batched continue advances: {status}, {raw}");

    // (c) ONE continue = ONE stream = ONE generation: the stream carries the
    // merged R and the terminal A — EXACTLY one tool_result message (a single
    // merged R node, not two) and one assistant message.
    let stream: Vec<serde_json::Value> = raw
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("each stream line is valid JSON: {l}"))
        .collect();
    let messages: Vec<&serde_json::Value> = stream.iter().filter(|l| l["type"] == "message").collect();
    let r_msgs = messages.iter().filter(|m| m["message"]["role"] == "tool_result").count();
    let a_msgs = messages.iter().filter(|m| m["message"]["role"] == "assistant").count();
    assert_eq!(r_msgs, 1, "the stream carries EXACTLY one (merged) tool_result message: {stream:?}");
    assert_eq!(a_msgs, 1, "the stream carries EXACTLY one assistant message (one generation): {stream:?}");

    let resp = stream
        .iter()
        .find(|l| l.get("type").is_none())
        .unwrap_or_else(|| panic!("the continue terminated (a final line is present): {stream:?}"));
    // (b) the run RESUMES (no re-pause): completed, the same run, terminal A.
    assert_eq!(resp["completed"], true, "the run resumed and completed (no re-pause): {resp}");
    assert_eq!(resp["run_id"], run_id, "the run_id is unchanged (the same run advanced): {resp}");
    assert_eq!(resp["final_leaf"]["role"], "assistant", "the final leaf is a terminal A: {resp}");
    let new_messages = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new_messages.len(), 2, "new_messages has 2 nodes (R, A): {resp}");
    assert_eq!(new_messages[0]["role"], "tool_result", "new_messages[0] is the merged R: {resp}");
    assert_eq!(new_messages[1]["role"], "assistant", "new_messages[1] is the terminal A: {resp}");

    // (b, cont.) the two answers merged into ONE R node (not two).
    assert_eq!(count_nodes(&pool, &conv_id, "tool_result", "tool_result").await, 1, "ONE merged R node persisted");

    // (a) BOTH rows recorded ALL-OR-NOTHING: the R carries both STAMPED
    // tool_results (the stamp id IS the row's id), and the library has exactly
    // one row per (question, answer).
    let r_id = get_r_id(&pool, &conv_id).await;
    let r_blocks = get_node_blocks(&pool, &r_id).await;
    let r_blocks = r_blocks.as_array().expect("the R content is a block array: {r_blocks}");
    assert_eq!(r_blocks.len(), 2, "the merged R carries exactly the two tool_results: {r_blocks:?}");
    let stamped: Vec<String> = r_blocks
        .iter()
        .filter(|b| b["type"] == "tool_result")
        .map(|b| b["content"].as_str().expect("the tool_result content is a string: {b:?}").to_string())
        .collect();
    let stamp_id = |s: &str| s.split("(question_id: ").nth(1).unwrap_or_default().trim_end_matches(')').to_string();
    let q1 = stamp_id(&stamped[0]);
    let q2 = stamp_id(&stamped[1]);
    assert!(!q1.is_empty() && !q2.is_empty(), "both tool_results carry a stamp line with an id: {stamped:?}");
    assert_ne!(q1, q2, "the two rows have distinct ids: {stamped:?}");
    assert_eq!(
        stamped[0],
        format!("multi answer one\n(question_id: {q1})"),
        "R0 is the verbatim answer + its stamp (D10 verbatim, D4 stamp): {stamped:?}"
    );
    assert_eq!(
        stamped[1],
        format!("multi answer two\n(question_id: {q2})"),
        "R1 is the verbatim answer + its stamp (D10 verbatim, D4 stamp): {stamped:?}"
    );

    let list = list_library(&client, &base_url).await;
    let rows1 = matching_rows(&list, MOCK_MULTI_Q1, "multi answer one");
    assert_eq!(rows1.len(), 1, "exactly one library row for question 1: {list}");
    assert_eq!(rows1[0]["id"].as_str(), Some(q1.as_str()), "row 1's id IS stamp 1's id: {list}");
    let rows2 = matching_rows(&list, MOCK_MULTI_Q2, "multi answer two");
    assert_eq!(rows2.len(), 1, "exactly one library row for question 2: {list}");
    assert_eq!(rows2[0]["id"].as_str(), Some(q2.as_str()), "row 2's id IS stamp 2's id: {list}");

    // Wire = DB: the reply echoes the STAMPED tool_results (in the R's block
    // order), joined — both, in ONE terminal A.
    let expected_reply = format!("mock multi ask_calibration completed: {}", stamped.join(" | "));
    assert_eq!(resp["reply"], expected_reply, "the reply echoes the stamped tool_results verbatim: {resp}");

    // Cleanup: the library is GLOBAL — delete both rows (the conversation
    // delete does not cascade to them).
    delete_row(&client, &base_url, &q1).await;
    delete_row(&client, &base_url, &q2).await;
}
