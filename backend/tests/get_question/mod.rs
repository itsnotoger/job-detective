//! Plan 0109 inc 3 — the scoped `get_question` getter (D3) and the
//! question-ID stamp into the recorded answer's tool_result (D4), driven
//! end-to-end through the PUBLIC API (the mock seams `[MOCK_ASK_CALIBRATION: 2]`
//! and `[MOCK_GET_QUESTION: <uuid>]` make the mock emit the PRODUCTION tools —
//! test-only markers, no DSL hack: every run is driven by the same chat /
//! continue endpoints a frontend user would call).
//!
//! Pins:
//! - **D4 stamping**: a recorded `ask_calibration` answer's persisted R
//!   tool_result content ends with the exact stamp line
//!   `(question_id: <row id>)` on a NEW LINE after the verbatim answer — for
//!   EVERY recorded answer (choice, free-form, the `[skipped]` signal); the
//!   stamped id IS the recorded row's id; the `calibration_questions.answer`
//!   column stays VERBATIM (the stamp never enters the library — invariants
//!   (a) and (b): wire = DB, library = verbatim);
//! - **D3 lookup**: the model calls `get_question` with the stamped id (a
//!   FRESH conversation — the lookup is a legitimate standalone flow) and
//!   receives the full row as JSON `{id, question, answer, created_at}`;
//! - **latest state**: after `PATCH /calibration/questions/{id}` edits the
//!   answer, the same call returns the EDITED answer (the getter is the
//!   latest-state surface, D3);
//! - **unknown id**: a clear 404-shaped error surfaced to the model as a
//!   failed tool_result (`is_error: true`) with no fallback and no text-match
//!   fallback;
//! - **no orphan data**: every test deletes its library row(s) (public
//!   DELETE) and conversation(s) before finishing.
//!
//! Concurrency hygiene: the library is GLOBAL (plan 0048 D1) and the suite
//! runs in parallel against one DB. The stamp tests use the depth-2 mock
//! question (`MOCK_QUESTION_1_OF_2`), which no other module ever produces —
//! so locating a row by its stamped id (read from the test's OWN R node) is
//! unambiguous, and no other test's (question, answer) locator can match a
//! row this module records. Each test cleans up after itself.

use reqwest::Client;
use serde_json::json;
use sqlx::sqlite::SqlitePool;

use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_db_pool, patch_json_status, post_continue, post_run_stream,
};

/// The mock's deterministic question for a depth-2 `[MOCK_ASK_CALIBRATION: 2]`
/// run's FIRST pause (only ever produced by this module's runs — distinct from
/// the depth-1 `MOCK_QUESTION` used by `run_continuation::ask_calibration`, so
/// the two modules never share a (question, answer) pair).
const MOCK_QUESTION_1_OF_2: &str = "mock calibration question (pause 1/2 of the run)";

// ── Local helpers ────────────────────────────────────────────────────────

/// Pre-create a conversation (Mode A) with a fresh UUID and the mock chat
/// model, returning its id. (Replicated from `run_continuation` — private to
/// that module.)
async fn pre_create_conversation(pool: &SqlitePool) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        r#"INSERT INTO conversations (id, title, model_id) VALUES (?, ?, 'mock-chat-v1')"#,
        &id,
        "get_question"
    )
    .execute(pool)
    .await
    .expect("pre-create the conversation");
    id
}

/// Delete the conversation, its messages, and any application it is linked to
/// (via the `conversation_applications` m2m). Robust to a partial run: it
/// deletes whatever exists, leaving no orphans. (Replicated from
/// `run_continuation` — private to that module.)
async fn cleanup_conversation_and_apps(pool: &SqlitePool, conv_id: &str) {
    let app_ids: Vec<String> =
        sqlx::query_scalar!("SELECT application_id FROM conversation_applications WHERE conversation_id = ?", conv_id)
            .fetch_all(pool)
            .await
            .expect("query the conversation's linked applications");
    for app_id in &app_ids {
        sqlx::query!("DELETE FROM applications WHERE id = ?", app_id)
            .execute(pool)
            .await
            .expect("cleanup: delete the linked application");
    }
    sqlx::query!("DELETE FROM conversation_messages WHERE conversation_id = ?", conv_id)
        .execute(pool)
        .await
        .expect("cleanup: delete the conversation's messages");
    sqlx::query!("DELETE FROM conversations WHERE id = ?", conv_id)
        .execute(pool)
        .await
        .expect("cleanup: delete the conversation");
}

/// The dense bvcv map for a single-run chain whose head hangs off the (sole) U
/// at variant 1: `{ U_id: 1 }`. (Replicated from `run_continuation::ask_calibration`
/// — that helper is private to its module.)
fn bvcv_map(u_id: &str) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    m.insert(u_id.to_string(), json!(1));
    serde_json::Value::Object(m)
}

/// The (sole) U node id of a single-turn conversation.
async fn get_u_id(pool: &SqlitePool, conv_id: &str) -> String {
    sqlx::query_scalar!("SELECT id FROM conversation_messages WHERE conversation_id = ? AND role = 'user'", conv_id)
        .fetch_one(pool)
        .await
        .expect("the conversation's single U node exists")
}

/// The run's head id at the FIRST pause: the `tool_use` node at variant 1.
/// (The depth-2 flow's second pause adds another variant-1 tool_use node, so
/// this is only valid BEFORE the first continue.)
async fn get_head_id(pool: &SqlitePool, conv_id: &str) -> String {
    sqlx::query_scalar!(
        "SELECT id FROM conversation_messages WHERE conversation_id = ? AND role = 'tool_use' AND variant = 1",
        conv_id
    )
    .fetch_one(pool)
    .await
    .expect("the run's head (the tool_use variant-1 node) exists")
}

/// The (single) `tool_result` node id of a conversation.
async fn get_r_id(pool: &SqlitePool, conv_id: &str) -> String {
    sqlx::query_scalar!(
        "SELECT id FROM conversation_messages WHERE conversation_id = ? AND role = 'tool_result'",
        conv_id
    )
    .fetch_one(pool)
    .await
    .expect("the conversation's single R node exists")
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

/// Delete one library row via the public DELETE endpoint.
async fn delete_row(client: &Client, base_url: &str, row_id: &str) {
    let (status, text) =
        delete_json_status(client, &format!("{base_url}/calibration/questions/{row_id}"), &json!({})).await;
    assert_eq!(status.as_u16(), 200, "the library row is deleted: {status}, {text}");
}

/// The recorded row's (question, answer), fetched by id (unambiguous — the id
/// is unique per row; no (question, answer) matching needed).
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

/// The question id from a stamped tool_result content (the D4 stamp line:
/// `<content>\n(question_id: <id>)`). `None` when the stamp is absent —
/// exactly the pre-D4 baseline this module's tests must first FAIL on.
fn extract_stamped_id(content: &str) -> Option<String> {
    let needle = "(question_id: ";
    let start = content.rfind(needle)? + needle.len();
    let end = content[start..].find(')')? + start;
    Some(content[start..end].to_string())
}

/// Record `answer` for a fresh depth-2 `[MOCK_ASK_CALIBRATION: 2]` run via the
/// public chat + continue endpoints and return `(conv_id, row_id, r_content)`:
/// the conversation id, the recorded row's id (extracted from the stamp line
/// on the persisted R), and the R's tool_result content.
async fn record_answer(client: &Client, base_url: &str, pool: &SqlitePool, answer: &str) -> (String, String, String) {
    let conv_id = pre_create_conversation(pool).await;
    let body = json!({
        "conversation_id": conv_id,
        "message": "[MOCK_ASK_CALIBRATION: 2]",
        "model_id": "mock-chat-v1",
        "tools": ["ask_calibration"],
    });
    let lines = post_run_stream(client, &format!("{base_url}/"), &body).await;
    let final_line = lines
        .iter()
        .find(|l| l.get("type").is_none())
        .unwrap_or_else(|| panic!("the run terminated (a final line is present): {lines:?}"));
    assert!(final_line["reply"].is_null(), "the depth-2 run pauses at the first C: {final_line}");

    let u_id = get_u_id(pool, &conv_id).await;
    let head_id = get_head_id(pool, &conv_id).await;
    let continue_body = json!({
        "run_id": format!("r_{head_id}"),
        "tools": ["ask_calibration"],
        "answer": { "tool_use_id": "mock_tu_1", "content": answer },
        "branch_viewed_child_variant": bvcv_map(&u_id),
    });
    let resp = post_continue::<serde_json::Value>(
        client,
        &format!("{base_url}/conversations/{conv_id}/continue"),
        &continue_body,
    )
    .await;
    // The first answer records the row AND pauses again at the second C
    // (question 2/2) — the run does not complete yet.
    assert!(resp["reply"].is_null(), "depth 2: the first answer pauses again at the second C: {resp}");

    let r_id = get_r_id(pool, &conv_id).await;
    let r_blocks = get_node_blocks(pool, &r_id).await;
    let r_blocks = r_blocks.as_array().expect("the R content is a block array: {r_blocks}");
    assert_eq!(r_blocks.len(), 1, "the R carries exactly one tool_result: {r_blocks:?}");
    assert_eq!(r_blocks[0]["type"], "tool_result", "the R block is a tool_result: {r_blocks:?}");
    assert_eq!(r_blocks[0]["tool_use_id"], "mock_tu_1", "the R answers mock_tu_1: {r_blocks:?}");
    let r_content =
        r_blocks[0]["content"].as_str().expect("the tool_result content is a string: {r_blocks:?}").to_string();
    let row_id = extract_stamped_id(&r_content)
        .unwrap_or_else(|| panic!("the recorded answer's R tool_result carries NO stamp line (the D4 stamp is absent — pre-change baseline): R content = {r_content:?}"));
    (conv_id, row_id, r_content)
}

/// Drive a FRESH conversation with `[MOCK_GET_QUESTION: <q_id>]` (tools:
/// `get_question`) to its terminal A and return `(conv_id, r_blocks, reply)` —
/// the lookup conversation, its R node's blocks, and the terminal reply (which
/// echoes the tool result verbatim: the row JSON on success, the raw error
/// text on the unknown-id failure — the 0069 Err transport).
async fn run_get_question(
    client: &Client,
    base_url: &str,
    pool: &SqlitePool,
    q_id: &str,
) -> (String, serde_json::Value, String) {
    let conv_id = pre_create_conversation(pool).await;
    let body = json!({
        "conversation_id": conv_id,
        "message": format!("[MOCK_GET_QUESTION:{q_id}]"),
        "model_id": "mock-chat-v1",
        "tools": ["get_question"],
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
    let r_id = get_r_id(pool, &conv_id).await;
    let r_blocks = get_node_blocks(pool, &r_id).await;
    (conv_id, r_blocks, reply)
}

// ── 1-3. D4 stamping: choice / free-form / [skipped] ─────────────────────

/// 1. A recorded CHOICE answer's persisted R tool_result content is EXACTLY
///    the answer plus the stamp line on a new line —
///    `Choice A\n(question_id: <row id>)` — and the stamped id IS the
///    recorded row's id. The library's `answer` column stays VERBATIM (the
///    choice label, no stamp): invariant (a) — the stamp never enters the
///    library.
#[tokio::test]
async fn stamped_r_choice_answer() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    const ANSWER: &str = "Choice A";

    let (conv_id, row_id, r_content) = record_answer(&client, &base_url, &pool, ANSWER).await;

    assert_eq!(
        r_content,
        format!("{ANSWER}\n(question_id: {row_id})"),
        "the R tool_result is the verbatim answer + the exact D4 stamp line"
    );

    let (question, answer) = row_by_id(&pool, &row_id).await;
    assert_eq!(question, MOCK_QUESTION_1_OF_2, "the recorded question is the mock's first depth-2 question");
    assert_eq!(answer, ANSWER, "the answer column stays VERBATIM (no stamp in the library)");

    delete_row(&client, &base_url, &row_id).await;
    cleanup_conversation_and_apps(&pool, &conv_id).await;
}

/// 2. A recorded FREE-FORM answer is stamped the same way (the stamp applies
///    to EVERY recorded answer, D4) — the R content is the free-form text plus
///    the stamp line, and the library row stays verbatim.
#[tokio::test]
async fn stamped_r_free_form_answer() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    const ANSWER: &str = "I would prefer a role with more ownership of the product direction.";

    let (conv_id, row_id, r_content) = record_answer(&client, &base_url, &pool, ANSWER).await;

    assert_eq!(
        r_content,
        format!("{ANSWER}\n(question_id: {row_id})"),
        "the R tool_result is the verbatim free-form answer + the exact D4 stamp line"
    );

    let (question, answer) = row_by_id(&pool, &row_id).await;
    assert_eq!(question, MOCK_QUESTION_1_OF_2, "the recorded question is the mock's first depth-2 question");
    assert_eq!(answer, ANSWER, "the answer column stays VERBATIM (no stamp in the library)");

    delete_row(&client, &base_url, &row_id).await;
    cleanup_conversation_and_apps(&pool, &conv_id).await;
}

/// 3. The SKIP signal `[skipped]` is stamped like any other recorded answer
///    (D4: the stamp is present for EVERY recorded answer, INCLUDING the skip)
///    — the row stores the skip signal verbatim, and the R carries the stamp.
#[tokio::test]
async fn stamped_r_skipped_answer() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    const SKIP: &str = "[skipped]";

    let (conv_id, row_id, r_content) = record_answer(&client, &base_url, &pool, SKIP).await;

    assert_eq!(
        r_content,
        format!("{SKIP}\n(question_id: {row_id})"),
        "the skip's R tool_result is the verbatim skip signal + the exact D4 stamp line"
    );

    let (question, answer) = row_by_id(&pool, &row_id).await;
    assert_eq!(question, MOCK_QUESTION_1_OF_2, "the recorded question is the mock's first depth-2 question");
    assert_eq!(answer, SKIP, "the skip signal is stored VERBATIM (no stamp in the library)");

    delete_row(&client, &base_url, &row_id).await;
    cleanup_conversation_and_apps(&pool, &conv_id).await;
}

// ── 4-6. D3 get_question: full row / latest state / unknown id ───────────

/// 4. The model calls `get_question` with the stamped id (a FRESH
///    conversation — the lookup is a standalone flow over the GLOBAL library)
///    and receives the FULL row as JSON `{id, question, answer, created_at}`:
///    the id matches, the question is the recorded question, the answer is the
///    ORIGINAL verbatim answer, `created_at` a non-empty string. The tool
///    succeeds (`is_error: false`) and the terminal A echoes the row.
#[tokio::test]
async fn get_question_returns_full_row() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    const ANSWER: &str = "lookup-recorder-answer-1";

    let (conv_rec, row_id, _r_content) = record_answer(&client, &base_url, &pool, ANSWER).await;

    let (conv_lookup, r_blocks, reply) = run_get_question(&client, &base_url, &pool, &row_id).await;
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
    assert_eq!(row["question"], json!(MOCK_QUESTION_1_OF_2), "the row's question is the recorded question: {row}");
    assert_eq!(row["answer"], json!(ANSWER), "the row's answer is the original verbatim answer: {row}");
    assert!(!row["created_at"].as_str().unwrap_or_default().is_empty(), "created_at is a non-empty string: {row}");
    assert_eq!(
        reply,
        format!("mock get_question completed: {row_json}"),
        "the terminal A echoes the row JSON verbatim: {reply}"
    );

    delete_row(&client, &base_url, &row_id).await;
    cleanup_conversation_and_apps(&pool, &conv_rec).await;
    cleanup_conversation_and_apps(&pool, &conv_lookup).await;
}

/// 5. Latest state (D3): after `PATCH /calibration/questions/{id}` edits the
///    answer, the SAME `get_question` call returns the EDITED answer — the
///    getter is the latest-state surface, not a snapshot of the recorded
///    moment.
#[tokio::test]
async fn get_question_returns_latest_state_after_edit() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    const INITIAL: &str = "latest-state-initial";
    const EDITED: &str = "latest-state-edited";

    let (conv_rec, row_id, _r_content) = record_answer(&client, &base_url, &pool, INITIAL).await;

    let (status, text) =
        patch_json_status(&client, &format!("{base_url}/calibration/questions/{row_id}"), &json!({ "answer": EDITED }))
            .await;
    assert_eq!(status.as_u16(), 200, "the answer edit lands: {status}, {text}");

    let (conv_lookup, r_blocks, _reply) = run_get_question(&client, &base_url, &pool, &row_id).await;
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
    cleanup_conversation_and_apps(&pool, &conv_rec).await;
    cleanup_conversation_and_apps(&pool, &conv_lookup).await;
}

/// 6. Unknown id: a `get_question` call with an id no row has returns a clear
///    404-shaped error surfaced to the model as a FAILED tool_result
///    (`is_error: true`, the content names the id) — no fallback, no
///    text-match fallback. The terminal A echoes the error text (the 0069 Err
///    transport), so the model sees exactly what failed.
#[tokio::test]
async fn get_question_unknown_id_surfaces_error() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    const UNKNOWN: &str = "00000000-0000-0000-0000-000000000000";

    let (conv_id, r_blocks, reply) = run_get_question(&client, &base_url, &pool, UNKNOWN).await;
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

    // No row was created by the failed lookup — only the conversation is
    // cleaned up.
    cleanup_conversation_and_apps(&pool, &conv_id).await;
}
