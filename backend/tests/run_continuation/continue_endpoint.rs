//! Plan 0099 inc 2 — the `continue` endpoint (O6 / D4 / D5 / D6).
//!
//! `POST /conversations/:id/continue` advances an EXISTING run at its leaf
//! (the run's phase IS its leaf, D4): it does the leaf's next step — persist a
//! continuation answer, or execute the pending non-continuation tools (D8 unit
//! 2) — then advances (LLM rounds) until the run reaches a terminal A or pauses
//! at a new continuation point (a chained pause). It creates no new run and no
//! new composer message (D5: the same turn, the same `run_id`).
//!
//! Two targeting forms (exactly one valid):
//! - `run_id = Some("r_<head id>")` (form A): advance an existing run; the leaf
//!   is derived by walking DOWN the run chain from the head.
//! - `run_id = None` (form B): the run's leaf resolves to a U with no run-head
//!   children — a childless U (the run's first resumable row), or a chat-flow
//!   notice (run_id NULL) under such a U (the `[U, N]` user-run unit — the head
//!   hangs off the notice, preserving it); the run's head is minted from the
//!   first round produced.
//!
//! PRE-STREAM rejections (a malformed or missing or cross-conversation `run_id`,
//! a terminal-A leaf, a continuation-pause answer-validation failure) keep their
//! HTTP status codes and plain-JSON bodies — handled by `post_json_status`.
//! Mid-advance progress and the completion are relayed as NDJSON — handled by
//! `post_continue` (which reads the final type-less line, the full
//! `ContinueResponse`).
//!
//! These tests pin the contract through the PUBLIC API (HTTP + the DB), using
//! the pre-existing mock seams only (`[MOCK_CONTINUATION[: <depth>]]` for
//! continuation pauses, `[MOCK_NATIVE_TOOL]` for a non-continuation tool,
//! `[MOCK_MIXED]` for a mixed turn (a C carrying both a continuation AND a
//! non-continuation tool_use), and `[MOCK_HANG]` to make a mid-run drop
//! deterministic at the C-leaf):
//!
//! - `continue_resume_completes_at_continuation_point`: a run paused at a
//!   continuation point resumes on the answer and completes (terminal A).
//! - `continue_chains_continuation_points`: a depth-2 run pauses, resumes to a
//!   SECOND pause, then resumes to a terminal A.
//! - `continue_rejects_completed_run_naming_terminal_leaf`: continuing a run
//!   already at its terminal A is rejected (400) naming the leaf.
//! - `continue_rejection_set`: the pre-stream rejection set (malformed run_id,
//!   missing head, cross-conversation, a continuation pause without an answer,
//!   and a continuation pause with the wrong tool_use_id).
//! - `continue_crash_resume_from_c_tools_executes_pending`: a run interrupted at
//!   a C with pending NON-continuation tools resumes by executing them.
//! - `continue_crash_resume_from_r_next_round`: a run interrupted at an R (between
//!   rounds) resumes by doing the next LLM round.
//! - `continue_off_childless_u_starts_run`: a run_id-less continue off a childless
//!   U starts the run (form B), minting the run_id.
//! - `continue_mixed_turn_executes_then_pauses_then_completes`: a mixed turn
//!   (a C carrying BOTH a continuation AND a non-continuation tool_use). An
//!   `answer` on the mixed leaf is rejected (the pending set is not pure); a
//!   continue WITHOUT an answer executes the non-continuation tool and pauses
//!   on the still-pending continuation; a continue WITH the answer completes
//!   the run at a terminal A.
//! - `continue_off_user_run_notice_starts_run`: a run_id-less continue (form B)
//!   off a `[U, N]` user-run leaf (the viewed leaf is a chat-flow notice under
//!   a U with no run-head children) starts the run, PRESERVING the notice —
//!   the head hangs off the notice at variant 1 (the chat-flow shape `U -> N
//!   -> head`), minting the run_id; the notice keeps its run_id NULL. The
//!   minted run is contract-valid: a form-A continue with the answer resumes
//!   it to a terminal A.

use reqwest::{Client, StatusCode};
use sqlx::sqlite::SqlitePool;

use crate::testkit::{
    asserts, check_backend, delete_json_status, get_backend_url, get_db_pool, get_parsed, post_continue,
    post_json_status, post_run_abort_on_line, post_run_stream, BranchCtx, Tree,
};

use super::{count_nodes, pre_create_conversation};

// ── Local helpers ────────────────────────────────────────────────────────

/// The dense bvcv map for a single-run chain whose head hangs off the (sole) U
/// at variant 1: `{ U_id: 1 }`. Every test conversation is a single turn with a
/// single head, so the U's only child is its head at variant 1.
fn bvcv_map(u_id: &str) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    m.insert(u_id.to_string(), serde_json::json!(1));
    serde_json::Value::Object(m)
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

/// The mock continuation seams' deterministic questions: `[MOCK_CONTINUATION]`
/// pause questions at depth 1 and 2, and `[MOCK_MIXED]`'s question. The mock
/// question text is seam-local, and each recording test uses a DISTINCT
/// answer, so the (question, answer) row lookup stays unambiguous across
/// concurrent tests against the shared global library.
const CONT_Q_1_1: &str = "mock continuation question (pause 1/1 of the run)";
const CONT_Q_1_2: &str = "mock continuation question (pause 1/2 of the run)";
const CONT_Q_2_2: &str = "mock continuation question (pause 2/2 of the run)";
const MIXED_Q: &str = "mock mixed-turn continuation question";

/// `GET /calibration/questions` — the full global list (may carry pre-existing
/// rows; callers locate their own rows by (question, answer)).
async fn list_library(client: &Client, base_url: &str) -> serde_json::Value {
    let (status, value) = get_parsed(client, &format!("{base_url}/calibration/questions")).await;
    asserts::status(status, StatusCode::OK);
    value
}

/// All library rows whose question AND answer match exactly (concurrency-safe:
/// the mock question text is seam-local, and the per-test answers
/// disambiguate the tests from each other).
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
    let (status, _) =
        delete_json_status(client, &format!("{base_url}/calibration/questions/{row_id}"), &serde_json::json!({})).await;
    asserts::status(status, StatusCode::OK);
}

/// Drop a chat run right after the U node and wait for the C node (unit 1) to
/// commit. The `[MOCK_HANG]` 3s window makes the drop point deterministic: the
/// run halts at the post-C disconnect boundary, leaving U + C committed (the
/// C-leaf — the largest committed leaf reachable by a mid-run drop). Returns
/// the U and head (C) ids.
async fn abort_after_u(
    client: &Client,
    base_url: &str,
    pool: &SqlitePool,
    conv_id: &str,
    message: &str,
    tools: &[&str],
) -> (String, String) {
    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": message,
        "model_id": "mock-chat-v1",
        "tools": tools,
    });
    let lines = post_run_abort_on_line(client, &format!("{base_url}/"), &body, |line| {
        line["type"] == "message" && line["message"]["role"] == "user"
    })
    .await;
    assert_eq!(lines.len(), 1, "the client read exactly the U line before dropping: {lines:?}");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if count_nodes(pool, conv_id, "tool_use", "tool_use").await == 1 {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "the C node was never committed after the drop");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let tree = Tree::from_api(client, base_url, conv_id, BranchCtx::new(conv_id.to_string())).await;
    let u_ids = tree.ids_by_role("user");
    let [u_id] = u_ids.as_slice() else { panic!("expected exactly one user node, got {u_ids:?}") };
    let head_ids = tree.head_ids("tool_use");
    let [head_id] = head_ids.as_slice() else { panic!("expected exactly one run head, got {head_ids:?}") };
    (u_id.clone(), head_id.clone())
}

/// Leave a C-leaf with a pending NON-continuation tool (query_sql): complete a
/// `[MOCK_NATIVE_TOOL]` run (U→C→R→A) then delete its A and R nodes (public
/// DELETE). 0111 D6: a generation outlives its client connection, so a mid-run
/// drop no longer leaves a C-leaf (the run would execute the tool and commit R,
/// then A); a `stop` cannot either (the unit-2 tx that commits R is atomic — no
/// yield between the post-C check and the R commit). Complete-then-delete is the
/// faithful public-API simulation of a run interrupted between unit 1 (C) and
/// unit 2 (R). Returns `(u_id, head_id)` (head_id is the C).
async fn make_c_leaf(client: &Client, base_url: &str, conv_id: &str) -> (String, String) {
    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "[MOCK_NATIVE_TOOL]",
        "model_id": "mock-chat-v1",
        "tools": ["query_sql"],
    });
    post_run_stream(client, &format!("{base_url}/"), &body).await;
    let tree = Tree::from_api(client, base_url, conv_id, BranchCtx::new(conv_id.to_string())).await;
    let u_ids = tree.ids_by_role("user");
    let [u_id] = u_ids.as_slice() else { panic!("expected exactly one user node, got {u_ids:?}") };
    let head_ids = tree.head_ids("tool_use"); // the C (head)
    let [head_id] = head_ids.as_slice() else { panic!("expected exactly one run head, got {head_ids:?}") };
    let a_ids = tree.ids_by_role("assistant");
    let [a_id] = a_ids.as_slice() else { panic!("expected exactly one assistant node, got {a_ids:?}") };
    let r_ids = tree.ids_by_role("tool_result");
    let [r_id] = r_ids.as_slice() else { panic!("expected exactly one tool_result node, got {r_ids:?}") };
    let delete_body = serde_json::json!({ "branch_viewed_child_variant": bvcv_map(u_id), "delete_sibling_set": false });
    let (status, _) =
        delete_json_status(client, &format!("{base_url}/conversations/{conv_id}/messages/{a_id}"), &delete_body).await;
    asserts::status(status, StatusCode::OK);
    let (status, _) =
        delete_json_status(client, &format!("{base_url}/conversations/{conv_id}/messages/{r_id}"), &delete_body).await;
    asserts::status(status, StatusCode::OK);
    let tree = Tree::from_api(client, base_url, conv_id, BranchCtx::new(conv_id.to_string())).await;
    assert_eq!(tree.ids_by_role("assistant").len(), 0, "A is gone");
    assert_eq!(tree.ids_by_role("tool_result").len(), 0, "R is gone");
    (u_id.clone(), head_id.clone())
}

/// Leave a C-leaf carrying BOTH mixed tool_uses (the continuation `ask_calibration`
/// first, the non-continuation `query_sql` second), with NO R: complete a
/// `[MOCK_MIXED]` chat (which PAUSES at its R — the non-continuation tool
/// executed, the continuation pending) then delete that R (public DELETE).
/// Returns `(u_id, head_id)` (head_id is the C).
async fn make_c_leaf_mixed(client: &Client, base_url: &str, conv_id: &str) -> (String, String) {
    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "[MOCK_MIXED]",
        "model_id": "mock-chat-v1",
        "tools": ["ask_calibration", "query_sql"],
    });
    post_run_stream(client, &format!("{base_url}/"), &body).await;
    let tree = Tree::from_api(client, base_url, conv_id, BranchCtx::new(conv_id.to_string())).await;
    let u_ids = tree.ids_by_role("user");
    let [u_id] = u_ids.as_slice() else { panic!("expected exactly one user node, got {u_ids:?}") };
    let head_ids = tree.head_ids("tool_use"); // the C (head)
    let [head_id] = head_ids.as_slice() else { panic!("expected exactly one run head, got {head_ids:?}") };
    let r_ids = tree.ids_by_role("tool_result");
    let [r_id] = r_ids.as_slice() else { panic!("expected exactly one tool_result node, got {r_ids:?}") };
    let delete_body = serde_json::json!({ "branch_viewed_child_variant": bvcv_map(u_id), "delete_sibling_set": false });
    let (status, _) =
        delete_json_status(client, &format!("{base_url}/conversations/{conv_id}/messages/{r_id}"), &delete_body).await;
    asserts::status(status, StatusCode::OK);
    let tree = Tree::from_api(client, base_url, conv_id, BranchCtx::new(conv_id.to_string())).await;
    assert_eq!(tree.ids_by_role("tool_result").len(), 0, "R is gone");
    assert_eq!(tree.ids_by_role("assistant").len(), 0, "no A (the chat paused at R)");
    (u_id.clone(), head_id.clone())
}

// ── Tests ────────────────────────────────────────────────────────────────

/// (a) A run paused at a continuation point resumes on the answer and completes
/// at a terminal A. The continue supplies the continuation `tool_result` (the
/// answer) as the leaf's next step; the advance then does the next LLM round
/// (the mock sees the answer and emits a terminal Text), producing the terminal
/// A. new_messages is [R (the answer), A].
#[tokio::test]
async fn continue_resume_completes_at_continuation_point() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // Start a depth-1 continuation run and drop after the U node → U + C (the C's
    // tool_use is ask_calibration / mock_tu_1 — a pure continuation pause).
    let (u_id, head_id) =
        abort_after_u(&client, &base_url, &pool, &conv_id, "[MOCK_HANG] [MOCK_CONTINUATION]", &["ask_calibration"])
            .await;
    let run_id = format!("r_{head_id}");
    let bvcv = bvcv_map(&u_id);

    // Form A: advance the run at its C leaf, supplying the continuation answer.
    let continue_body = serde_json::json!({
        "run_id": run_id,
        "tools": ["ask_calibration"],
        "answers": [{ "tool_use_id": "mock_tu_1", "content": "42" }],
        "branch_viewed_child_variant": bvcv,
    });
    let resp = post_continue::<serde_json::Value>(
        &client,
        &format!("{base_url}/conversations/{conv_id}/continue"),
        &continue_body,
    )
    .await;

    asserts::field(&resp, "/completed", &serde_json::json!(true));
    asserts::field(&resp, "/run_id", &serde_json::json!(run_id));
    asserts::field(&resp, "/conversation_id", &serde_json::json!(conv_id));
    // Record-on-answer: the answered `ask_calibration` pause recorded a
    // calibration_questions row (the library stores the answer verbatim) and
    // stamped the R content with the question_id — so the reply (which echoes
    // the last tool result content verbatim, wire = DB) carries the stamp.
    let list = list_library(&client, &base_url).await;
    let rows = matching_rows(&list, CONT_Q_1_1, "42");
    assert_eq!(rows.len(), 1, "exactly one library row for (question, answer): {rows:?}");
    let row_id = rows[0]["id"].as_str().expect("the library row carries an id").to_string();
    asserts::field(
        &resp,
        "/reply",
        &serde_json::json!(format!("mock continuation completed: 42\n(question_id: {row_id})")),
    );
    asserts::field(&resp, "/final_leaf/role", &serde_json::json!("assistant"));

    let new_messages = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new_messages.len(), 2, "new_messages has 2 nodes (R, A): {resp}");
    asserts::field(&resp, "/new_messages/0/role", &serde_json::json!("tool_result"));
    asserts::field(&resp, "/new_messages/1/role", &serde_json::json!("assistant"));

    // The persisted chain matches: U, C (head), R (the answer), A (terminal).
    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("user").len(), 1, "U persisted");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "C (head) persisted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 1, "R (the answer) persisted");
    assert_eq!(tree.ids_by_role("assistant").len(), 1, "A (terminal) persisted");

    // Cleanup: delete the test's own calibration_questions row (the library is
    // global and the tests run concurrently).
    delete_row(&client, &base_url, &row_id).await;
}

/// (b) A depth-2 continuation run pauses, resumes to a SECOND (chained) pause,
/// then resumes to a terminal A. The first continue answers pause 1 and the
/// advance emits pause 2 (completed=false, final leaf a tool_use C); the second
/// continue answers pause 2 and the run completes.
#[tokio::test]
async fn continue_chains_continuation_points() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // Start a depth-2 continuation run and drop after the U node → U + C1
    // (pause 1, mock_tu_1).
    let (u_id, head_id) =
        abort_after_u(&client, &base_url, &pool, &conv_id, "[MOCK_HANG] [MOCK_CONTINUATION: 2]", &["ask_calibration"])
            .await;
    let run_id = format!("r_{head_id}");
    let bvcv = bvcv_map(&u_id);
    let continue_url = format!("{base_url}/conversations/{conv_id}/continue");

    // Continue #1: answer pause 1. The advance emits pause 2 (a chained pause).
    let continue_body_1 = serde_json::json!({
        "run_id": run_id,
        "tools": ["ask_calibration"],
        "answers": [{ "tool_use_id": "mock_tu_1", "content": "first" }],
        "branch_viewed_child_variant": bvcv,
    });
    let resp1 = post_continue::<serde_json::Value>(&client, &continue_url, &continue_body_1).await;
    asserts::field(&resp1, "/completed", &serde_json::json!(false));
    asserts::field(&resp1, "/run_id", &serde_json::json!(run_id));
    assert!(resp1["reply"].is_null(), "no reply at a pause (reply is absent): {resp1}");
    asserts::field(&resp1, "/final_leaf/role", &serde_json::json!("tool_use"));
    let new1 = resp1["new_messages"].as_array().expect("new_messages is an array: {resp1}");
    assert_eq!(new1.len(), 2, "continue #1 new_messages has 2 nodes (R, C): {resp1}");
    asserts::field(&resp1, "/new_messages/0/role", &serde_json::json!("tool_result"));
    asserts::field(&resp1, "/new_messages/1/role", &serde_json::json!("tool_use"));

    // Continue #2: answer pause 2. The run completes at a terminal A.
    let continue_body_2 = serde_json::json!({
        "run_id": run_id,
        "tools": ["ask_calibration"],
        "answers": [{ "tool_use_id": "mock_tu_2", "content": "second" }],
        "branch_viewed_child_variant": bvcv,
    });
    let resp2 = post_continue::<serde_json::Value>(&client, &continue_url, &continue_body_2).await;
    asserts::field(&resp2, "/completed", &serde_json::json!(true));
    asserts::field(&resp2, "/run_id", &serde_json::json!(run_id));
    // Record-on-answer: pause 2's answer recorded a calibration_questions row
    // and stamped the R content — the reply echoes the stamped answer verbatim.
    let list = list_library(&client, &base_url).await;
    let rows = matching_rows(&list, CONT_Q_2_2, "second");
    assert_eq!(rows.len(), 1, "exactly one library row for (question, answer): {rows:?}");
    let row_id = rows[0]["id"].as_str().expect("the library row carries an id").to_string();
    asserts::field(
        &resp2,
        "/reply",
        &serde_json::json!(format!("mock continuation completed: second\n(question_id: {row_id})")),
    );
    asserts::field(&resp2, "/final_leaf/role", &serde_json::json!("assistant"));
    let new2 = resp2["new_messages"].as_array().expect("new_messages is an array: {resp2}");
    assert_eq!(new2.len(), 2, "continue #2 new_messages has 2 nodes (R, A): {resp2}");
    asserts::field(&resp2, "/new_messages/0/role", &serde_json::json!("tool_result"));
    asserts::field(&resp2, "/new_messages/1/role", &serde_json::json!("assistant"));

    // The persisted chain: U, C1, R1, C2, R2, A.
    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("user").len(), 1, "U persisted");
    assert_eq!(tree.ids_by_role("tool_use").len(), 2, "C1 and C2 persisted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 2, "R1 and R2 persisted");
    assert_eq!(tree.ids_by_role("assistant").len(), 1, "A persisted");

    // Cleanup: delete the test's own two calibration_questions rows (one per
    // answered pause; the library is global and the tests run concurrently).
    let list = list_library(&client, &base_url).await;
    for (question, answer) in [(CONT_Q_1_2, "first"), (CONT_Q_2_2, "second")] {
        let rows = matching_rows(&list, question, answer);
        assert_eq!(rows.len(), 1, "exactly one library row for ({question}, {answer}): {rows:?}");
        let row_id = rows[0]["id"].as_str().expect("the library row carries an id").to_string();
        delete_row(&client, &base_url, &row_id).await;
    }
}

/// (c) Continuing a run already at its terminal A is rejected (400), naming the
/// terminal leaf — a completed run has nothing to advance.
#[tokio::test]
async fn continue_rejects_completed_run_naming_terminal_leaf() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // A completing (non-continuation) run → U, C, R, A (a terminal A leaf).
    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "[MOCK_NATIVE_TOOL]",
        "model_id": "mock-chat-v1",
        "tools": ["query_sql"],
    });
    post_run_stream(&client, &format!("{base_url}/"), &body).await;

    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    let u_ids = tree.ids_by_role("user");
    let [u_id] = u_ids.as_slice() else { panic!("expected exactly one user node, got {u_ids:?}") };
    let head_ids = tree.head_ids("tool_use");
    let [head_id] = head_ids.as_slice() else { panic!("expected exactly one run head, got {head_ids:?}") };
    let a_ids = tree.ids_by_role("assistant");
    let [a_id] = a_ids.as_slice() else { panic!("expected exactly one assistant node, got {a_ids:?}") };
    let run_id = format!("r_{head_id}");
    let bvcv = bvcv_map(u_id);

    // Form A on a terminal-A leaf is a pre-stream 400 naming the leaf.
    let continue_body = serde_json::json!({
        "run_id": run_id,
        "tools": ["query_sql"],
        "branch_viewed_child_variant": bvcv,
    });
    let (status, text) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/continue"), &continue_body).await;
    let resp: serde_json::Value = serde_json::from_str(&text).expect("the error body is valid JSON: {text}");
    asserts::status(status, StatusCode::BAD_REQUEST);
    assert!(
        resp["error"]
            .as_str()
            .unwrap_or_default()
            .contains(&format!("the run already completed at its terminal A node {a_id}")),
        "the rejection names the terminal A leaf: body={text}"
    );
}

/// (d) The pre-stream rejection set — each sub-case in its own conversation(s):
/// - d1: a `run_id` that does not start with `'r_'` → 400 naming the value.
/// - d2: a well-formed `run_id` whose head does not exist → 404 naming it.
/// - d3: a cross-conversation `run_id` → 404 naming the head and both
///   conversations.
/// - d5: a pure continuation pause with NO answer → 400 naming the pending
///   continuation tool_use id.
/// - d6: a pure continuation pause with the WRONG tool_use_id → 400 naming both.
#[tokio::test]
async fn continue_rejection_set() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;

    // d1: a malformed run_id (no 'r_' prefix) → 400 naming the value.
    {
        let conv_id = pre_create_conversation(&pool).await;
        let mut guard = crate::testkit::ConvGuard::new();
        guard.track(&conv_id);
        let continue_body = serde_json::json!({
            "run_id": "bad_id",
            "tools": ["query_sql"],
            "branch_viewed_child_variant": {},
        });
        let (status, text) =
            post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/continue"), &continue_body).await;
        let resp: serde_json::Value = serde_json::from_str(&text).expect("the error body is valid JSON: {text}");
        asserts::status(status, StatusCode::BAD_REQUEST);
        assert!(
            resp["error"].as_str().unwrap_or_default().contains("run_id must start with 'r_' (got bad_id)"),
            "names the offending run_id: {text}"
        );
    }

    // d2: a well-formed run_id whose head does not exist → 404 naming it.
    {
        let conv_id = pre_create_conversation(&pool).await;
        let mut guard = crate::testkit::ConvGuard::new();
        guard.track(&conv_id);
        let continue_body = serde_json::json!({
            "run_id": "r_00000000-0000-0000-0000-000000000000",
            "tools": ["query_sql"],
            "branch_viewed_child_variant": {},
        });
        let (status, text) =
            post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/continue"), &continue_body).await;
        let resp: serde_json::Value = serde_json::from_str(&text).expect("the error body is valid JSON: {text}");
        asserts::status(status, StatusCode::NOT_FOUND);
        assert!(
            resp["error"]
                .as_str()
                .unwrap_or_default()
                .contains("run head not found for run_id r_00000000-0000-0000-0000-000000000000 (head id 00000000-0000-0000-0000-000000000000)"),
            "names the run_id and head id: {text}"
        );
    }

    // d3: a cross-conversation run_id → 404 naming the head and both
    // conversations. conv_a has a run (head); the continue targets conv_b.
    {
        let conv_a = pre_create_conversation(&pool).await;
        let conv_b = pre_create_conversation(&pool).await;
        let mut guard = crate::testkit::ConvGuard::new();
        guard.track(&conv_a);
        guard.track(&conv_b);
        abort_after_u(&client, &base_url, &pool, &conv_a, "[MOCK_HANG] [MOCK_NATIVE_TOOL]", &["query_sql"]).await;
        let tree = Tree::from_api(&client, &base_url, &conv_a, BranchCtx::new(conv_a.clone())).await;
        let head_ids = tree.head_ids("tool_use");
        let [head_a] = head_ids.as_slice() else { panic!("expected exactly one run head, got {head_ids:?}") };

        let continue_body = serde_json::json!({
            "run_id": format!("r_{head_a}"),
            "tools": ["query_sql"],
            "branch_viewed_child_variant": {},
        });
        let (status, text) =
            post_json_status(&client, &format!("{base_url}/conversations/{conv_b}/continue"), &continue_body).await;
        let resp: serde_json::Value = serde_json::from_str(&text).expect("the error body is valid JSON: {text}");
        asserts::status(status, StatusCode::NOT_FOUND);
        assert!(
            resp["error"].as_str().unwrap_or_default().contains(&format!(
                "run {head_a} (run_id r_{head_a}) is in conversation {conv_a}, not conversation {conv_b}"
            )),
            "names the head and both conversations: {text}"
        );
    }

    // d5/d6 share a pure continuation pause (U + C with ask_calibration /
    // mock_tu_1). Both are pre-stream rejections, so the state is unchanged
    // between them.
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);
    abort_after_u(&client, &base_url, &pool, &conv_id, "[MOCK_HANG] [MOCK_CONTINUATION]", &["ask_calibration"]).await;
    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    let u_ids = tree.ids_by_role("user");
    let [u_id] = u_ids.as_slice() else { panic!("expected exactly one user node, got {u_ids:?}") };
    let head_ids = tree.head_ids("tool_use");
    let [head_id] = head_ids.as_slice() else { panic!("expected exactly one run head, got {head_ids:?}") };
    let run_id = format!("r_{head_id}");
    let bvcv = bvcv_map(u_id);
    let continue_url = format!("{base_url}/conversations/{conv_id}/continue");

    // d5: a pure continuation pause with NO answer → 400 naming the pending id.
    {
        let continue_body = serde_json::json!({
            "run_id": run_id,
            "tools": ["ask_calibration"],
            "branch_viewed_child_variant": bvcv,
        });
        let (status, text) = post_json_status(&client, &continue_url, &continue_body).await;
        let resp: serde_json::Value = serde_json::from_str(&text).expect("the error body is valid JSON: {text}");
        asserts::status(status, StatusCode::BAD_REQUEST);
        assert!(
            resp["error"]
                .as_str()
                .unwrap_or_default()
                .contains("the leaf is a continuation pause awaiting answers (the pending continuation tool_use id(s): mock_tu_1)"),
            "names the pending continuation tool_use: {text}"
        );
    }

    // d6: a pure continuation pause with a WRONG tool_use_id → 400 naming both.
    {
        let continue_body = serde_json::json!({
            "run_id": run_id,
            "tools": ["ask_calibration"],
            "answers": [{ "tool_use_id": "wrong_id", "content": "x" }],
            "branch_viewed_child_variant": bvcv,
        });
        let (status, text) = post_json_status(&client, &continue_url, &continue_body).await;
        let resp: serde_json::Value = serde_json::from_str(&text).expect("the error body is valid JSON: {text}");
        asserts::status(status, StatusCode::BAD_REQUEST);
        assert!(
            resp["error"].as_str().unwrap_or_default().contains(
                "answers[0].tool_use_id wrong_id does not match a pending continuation tool_use (pending: mock_tu_1)"
            ),
            "names the wrong and the pending id: {text}"
        );
    }
}

/// (e) A run interrupted at a C with pending NON-continuation tools (a crash
/// between unit 1 and unit 2) resumes by EXECUTING those tools (no answer): the
/// continue persists the R and advances to the terminal A. new_messages is
/// [R (the executed tool result), A].
#[tokio::test]
async fn continue_crash_resume_from_c_tools_executes_pending() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // Leave a C-leaf with a pending non-continuation tool (query_sql / mock_tu_1):
    // complete a native-tool run then delete its A and R nodes (0111 D6 — a
    // drop no longer halts the run, and a `stop` cannot reach between the C
    // commit and the R commit).
    let (u_id, head_id) = make_c_leaf(&client, &base_url, &conv_id).await;
    let run_id = format!("r_{head_id}");
    let bvcv = bvcv_map(&u_id);

    // Form A: the leaf is a C with a pending non-continuation tool. Continue
    // executes the tool (no answer), persists the R, and advances to the A.
    let continue_body = serde_json::json!({
        "run_id": run_id,
        "tools": ["query_sql"],
        "branch_viewed_child_variant": bvcv,
    });
    let resp = post_continue::<serde_json::Value>(
        &client,
        &format!("{base_url}/conversations/{conv_id}/continue"),
        &continue_body,
    )
    .await;
    asserts::field(&resp, "/completed", &serde_json::json!(true));
    asserts::field(&resp, "/run_id", &serde_json::json!(run_id));
    asserts::field(&resp, "/reply", &serde_json::json!("poc final: []"));
    asserts::field(&resp, "/final_leaf/role", &serde_json::json!("assistant"));
    let new = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new.len(), 2, "new_messages has 2 nodes (R, A): {resp}");
    asserts::field(&resp, "/new_messages/0/role", &serde_json::json!("tool_result"));
    asserts::field(&resp, "/new_messages/1/role", &serde_json::json!("assistant"));

    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("tool_result").len(), 1, "R persisted");
    assert_eq!(tree.ids_by_role("assistant").len(), 1, "A persisted");
}

/// (f) A run interrupted at an R (between rounds — a crash after unit 2 but
/// before the next LLM round) resumes by doing the next LLM round. The leaf is
/// an R whose results are complete (no pending); the continue produces the
/// terminal A. new_messages is [A] only (the R already existed).
#[tokio::test]
async fn continue_crash_resume_from_r_next_round() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // A completing run → U, C, R, A.
    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "[MOCK_NATIVE_TOOL]",
        "model_id": "mock-chat-v1",
        "tools": ["query_sql"],
    });
    post_run_stream(&client, &format!("{base_url}/"), &body).await;

    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    let u_ids = tree.ids_by_role("user");
    let [u_id] = u_ids.as_slice() else { panic!("expected exactly one user node, got {u_ids:?}") };
    let head_ids = tree.head_ids("tool_use");
    let [head_id] = head_ids.as_slice() else { panic!("expected exactly one run head, got {head_ids:?}") };
    let a_ids = tree.ids_by_role("assistant");
    let [a_id] = a_ids.as_slice() else { panic!("expected exactly one assistant node, got {a_ids:?}") };
    let run_id = format!("r_{head_id}");
    let bvcv = bvcv_map(u_id);

    // Delete the terminal A leaf → the run's leaf is now R (interrupted between
    // rounds). Deleting a terminal-A leaf is allowed (200).
    let delete_body = serde_json::json!({
        "branch_viewed_child_variant": bvcv,
        "delete_sibling_set": false,
    });
    let (status, _) =
        delete_json_status(&client, &format!("{base_url}/conversations/{conv_id}/messages/{a_id}"), &delete_body).await;
    asserts::status(status, StatusCode::OK);
    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("assistant").len(), 0, "A is gone");

    // Form A: the leaf is an R whose results are complete (no pending). Continue
    // does the next LLM round → the terminal A. new_messages = [A] only.
    let continue_body = serde_json::json!({
        "run_id": run_id,
        "tools": ["query_sql"],
        "branch_viewed_child_variant": bvcv,
    });
    let resp = post_continue::<serde_json::Value>(
        &client,
        &format!("{base_url}/conversations/{conv_id}/continue"),
        &continue_body,
    )
    .await;
    asserts::field(&resp, "/completed", &serde_json::json!(true));
    asserts::field(&resp, "/run_id", &serde_json::json!(run_id));
    asserts::field(&resp, "/reply", &serde_json::json!("poc final: []"));
    asserts::field(&resp, "/final_leaf/role", &serde_json::json!("assistant"));
    let new = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new.len(), 1, "new_messages has 1 node (the next round's A): {resp}");
    asserts::field(&resp, "/new_messages/0/role", &serde_json::json!("assistant"));

    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("assistant").len(), 1, "A persisted");
}

/// (g) A run_id-less continue (form B) off a childless U starts the run: the
/// viewed leaf is the childless U (the run's first resumable row), and the first
/// round produces the head, minting the run_id (`'r_' || head id`). Here the
/// first round is a continuation pause, so the run pauses at a new C.
///
/// The childless U pre-condition is inserted directly (test setup): a childless
/// U is not reachable via a mid-run drop (whose earliest committed leaf is a C),
/// so it is seeded as the pre-existing state the continue advances from — the
/// same as `pre_create_conversation` seeding the conversation itself.
#[tokio::test]
async fn continue_off_childless_u_starts_run() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // A childless U (the run's first resumable row, D4): the run has not started
    // (no head). Content is the encoded single text block `[MOCK_CONTINUATION]`,
    // so the mock's first round emits a continuation-pause C.
    let u_id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason) VALUES (?, ?, 'user', ?, 'text', NULL, 0, NULL, 1, NULL)",
        &u_id,
        &conv_id,
        "[{\"type\":\"text\",\"text\":\"[MOCK_CONTINUATION]\"}]"
    )
    .execute(&pool)
    .await
    .expect("insert the childless U");

    // Form B (run_id absent): the viewed leaf is the childless U (empty bvcv — a
    // childless U carries no key). The run starts; the first round produces the
    // head (a continuation-pause C), minting the run_id.
    let continue_body = serde_json::json!({
        "tools": ["ask_calibration"],
        "branch_viewed_child_variant": {},
    });
    let resp = post_continue::<serde_json::Value>(
        &client,
        &format!("{base_url}/conversations/{conv_id}/continue"),
        &continue_body,
    )
    .await;
    asserts::field(&resp, "/completed", &serde_json::json!(false));
    asserts::field(&resp, "/conversation_id", &serde_json::json!(conv_id));
    assert!(resp["reply"].is_null(), "no reply at a pause: {resp}");
    asserts::field(&resp, "/final_leaf/role", &serde_json::json!("tool_use"));

    // The run_id is minted from the head the first round produced.
    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    let head_ids = tree.head_ids("tool_use");
    let [head_id] = head_ids.as_slice() else { panic!("expected exactly one run head, got {head_ids:?}") };
    asserts::field(&resp, "/run_id", &serde_json::json!(format!("r_{head_id}")));
    asserts::field(&resp, "/final_leaf/id", &serde_json::json!(head_id));
    let new = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new.len(), 1, "new_messages has 1 node (the head C): {resp}");
    asserts::field(&resp, "/new_messages/0/role", &serde_json::json!("tool_use"));

    // The persisted chain: U (childless, pre-existing) + C (the head).
    assert_eq!(tree.ids_by_role("user").len(), 1, "U persisted");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "C (head) persisted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 0, "no R yet");
    assert_eq!(tree.ids_by_role("assistant").len(), 0, "no A yet");
}

/// (h) The D4 mixed turn: a C carrying BOTH a continuation tool_use
/// (ask_calibration / mock_tu_1) AND a non-continuation tool_use (query_sql /
/// mock_tu_2) in one round, interrupted at the C (a drop between unit 1 and
/// unit 2 — no R yet). The leaf-state machine (the D4 nail-down):
/// - an `answer` on the mixed leaf is REJECTED (400) naming the actual leaf
///   state — the pending tools are not alone, so the non-continuation tool
///   will be executed, not answered;
/// - a continue WITHOUT an answer executes the non-continuation tool exactly
///   once, persists its R, and PAUSES on the still-pending continuation
///   (completed=false, no reply, final leaf the R, new_messages [R]);
/// - a continue WITH the continuation answer completes the run: the same R is
///   updated in place to carry BOTH results (in the C's order), the terminal
///   A lands, the run_id is unchanged (new_messages [R, A]).
#[tokio::test]
async fn continue_mixed_turn_executes_then_pauses_then_completes() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // A mixed run interrupted at its C leaf: the C carries both tool_uses, no R.
    // 0111 D6: complete the mixed chat (it pauses at its R — the non-continuation
    // tool executed) then delete that R (a `stop` cannot reach between the C
    // commit and the R commit).
    let (u_id, head_id) = make_c_leaf_mixed(&client, &base_url, &conv_id).await;
    let run_id = format!("r_{head_id}");
    let bvcv = bvcv_map(&u_id);
    let continue_url = format!("{base_url}/conversations/{conv_id}/continue");

    // The mixed C premise: exactly two tool_uses — the continuation first, then
    // the non-continuation (the [MOCK_MIXED] seam's deterministic shape).
    let c_blocks = get_node_blocks(&pool, &head_id).await;
    let c_blocks = c_blocks.as_array().expect("the C content is a block array: {c_blocks}");
    assert_eq!(c_blocks.len(), 2, "the C carries exactly two tool_uses: {c_blocks:?}");
    assert_eq!(c_blocks[0]["type"], "tool_use");
    assert_eq!(c_blocks[0]["id"], "mock_tu_1", "the first tool_use is the continuation: {c_blocks:?}");
    assert_eq!(c_blocks[0]["name"], "ask_calibration");
    assert_eq!(c_blocks[1]["id"], "mock_tu_2", "the second tool_use is the non-continuation: {c_blocks:?}");
    assert_eq!(c_blocks[1]["name"], "query_sql");

    // (b) An answer on the mixed leaf is REJECTED (a pre-stream 400) naming the
    // actual leaf state: the pending tools are not alone, so the
    // non-continuation tool will be executed, not answered.
    let answer_body = serde_json::json!({
        "run_id": run_id,
        "tools": ["ask_calibration", "query_sql"],
        "answers": [{ "tool_use_id": "mock_tu_1", "content": "42" }],
        "branch_viewed_child_variant": bvcv,
    });
    let (status, text) = post_json_status(&client, &continue_url, &answer_body).await;
    let resp: serde_json::Value = serde_json::from_str(&text).expect("the error body is valid JSON: {text}");
    asserts::status(status, StatusCode::BAD_REQUEST);
    assert!(
        resp["error"]
            .as_str()
            .unwrap_or_default()
            .contains(
                "answers were provided, but the leaf is a C node with non-continuation tool_use(s) still pending (they will be executed, not answered) — no answers are expected",
            ),
        "names the mixed leaf state exactly: {text}"
    );

    // (c) A continue WITHOUT an answer executes the non-continuation tool
    // (query_sql) exactly once, persists its R, and PAUSES on the still-pending
    // continuation tool_use (the D4 nail-down): completed=false, no reply, the
    // final leaf is the R, new_messages is [R] only.
    let continue_body = serde_json::json!({
        "run_id": run_id,
        "tools": ["ask_calibration", "query_sql"],
        "branch_viewed_child_variant": bvcv,
    });
    let resp = post_continue::<serde_json::Value>(&client, &continue_url, &continue_body).await;
    asserts::field(&resp, "/completed", &serde_json::json!(false));
    asserts::field(&resp, "/run_id", &serde_json::json!(run_id));
    assert!(resp["reply"].is_null(), "no reply at a pause: {resp}");
    asserts::field(&resp, "/final_leaf/role", &serde_json::json!("tool_result"));

    let new = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new.len(), 1, "new_messages has 1 node (the R): {resp}");
    asserts::field(&resp, "/new_messages/0/role", &serde_json::json!("tool_result"));
    asserts::field(&resp, "/new_messages/0/id", &resp["final_leaf"]["id"]);
    // The R carries ONLY the executed query_sql result — the continuation is
    // still pending, so its tool_use has no result yet. The query_sql side
    // effect is this one successful execution (the default query's empty
    // applications result `[]`, not a failure) — the query is read-only, so the
    // persisted result IS the side-effect evidence.
    let r_content = new[0]["content"].as_array().expect("the R content is a block array: {resp}");
    assert_eq!(r_content.len(), 1, "the R carries exactly one tool_result (the query_sql's): {resp}");
    asserts::field(&resp, "/new_messages/0/content/0/type", &serde_json::json!("tool_result"));
    asserts::field(&resp, "/new_messages/0/content/0/tool_use_id", &serde_json::json!("mock_tu_2"));
    asserts::field(&resp, "/new_messages/0/content/0/content", &serde_json::json!("[]"));
    asserts::field(&resp, "/new_messages/0/content/0/is_error", &serde_json::json!(false));

    // Persisted: U, C (head), R — no A yet.
    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("user").len(), 1, "U persisted");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "C (head) persisted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 1, "R persisted");
    assert_eq!(tree.ids_by_role("assistant").len(), 0, "no A yet");

    // (d) A continue WITH the continuation answer completes the run: the same R
    // is updated in place to carry BOTH results (in the C's order), the
    // terminal A lands, the run_id is unchanged. new_messages is [R, A].
    let answer_body_2 = serde_json::json!({
        "run_id": run_id,
        "tools": ["ask_calibration", "query_sql"],
        "answers": [{ "tool_use_id": "mock_tu_1", "content": "42" }],
        "branch_viewed_child_variant": bvcv,
    });
    let resp2 = post_continue::<serde_json::Value>(&client, &continue_url, &answer_body_2).await;
    asserts::field(&resp2, "/completed", &serde_json::json!(true));
    asserts::field(&resp2, "/run_id", &serde_json::json!(run_id));
    asserts::field(&resp2, "/reply", &serde_json::json!("mock mixed turn completed"));
    asserts::field(&resp2, "/final_leaf/role", &serde_json::json!("assistant"));

    let new2 = resp2["new_messages"].as_array().expect("new_messages is an array: {resp2}");
    assert_eq!(new2.len(), 2, "new_messages has 2 nodes (the updated R, A): {resp2}");
    asserts::field(&resp2, "/new_messages/0/role", &serde_json::json!("tool_result"));
    asserts::field(&resp2, "/new_messages/0/id", &new[0]["id"]);
    // The R now carries BOTH results, in the C's order (ask_calibration first,
    // query_sql second — merge_r_blocks iterates the C's tool_uses in order).
    let r2 = new2[0]["content"].as_array().expect("the R content is a block array: {resp2}");
    assert_eq!(r2.len(), 2, "the R carries both tool_results: {resp2}");
    asserts::field(&resp2, "/new_messages/0/content/0/type", &serde_json::json!("tool_result"));
    asserts::field(&resp2, "/new_messages/0/content/0/tool_use_id", &serde_json::json!("mock_tu_1"));
    // Record-on-answer: the answered `ask_calibration` pause recorded a
    // calibration_questions row (the library stores the answer verbatim) and
    // stamped the R content — the merged R block carries the stamp.
    let list = list_library(&client, &base_url).await;
    let rows = matching_rows(&list, MIXED_Q, "42");
    assert_eq!(rows.len(), 1, "exactly one library row for (question, answer): {rows:?}");
    let row_id = rows[0]["id"].as_str().expect("the library row carries an id").to_string();
    asserts::field(
        &resp2,
        "/new_messages/0/content/0/content",
        &serde_json::json!(format!("42\n(question_id: {row_id})")),
    );
    asserts::field(&resp2, "/new_messages/0/content/1/tool_use_id", &serde_json::json!("mock_tu_2"));
    asserts::field(&resp2, "/new_messages/0/content/1/content", &serde_json::json!("[]"));
    asserts::field(&resp2, "/new_messages/1/role", &serde_json::json!("assistant"));

    // Persisted: U, C (head), R (updated in place — still one), A (terminal).
    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("user").len(), 1, "U persisted");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "C (head) persisted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 1, "R persisted (updated in place)");
    assert_eq!(tree.ids_by_role("assistant").len(), 1, "A (terminal) persisted");

    // Cleanup: delete the test's own calibration_questions row (the library is
    // global and the tests run concurrently).
    delete_row(&client, &base_url, &row_id).await;
}

/// (i) A run_id-less continue (form B) off a `[U, N]` user-run leaf starts the
/// run: the viewed leaf is a chat-flow synthetic notice (run_id NULL) whose
/// parent is a U with no run-head children — the `[U, N]` "user run" unit
/// (plan 0099 review pass 2). The run starts from the U, PRESERVING the notice:
/// the head hangs off the notice at variant 1 (exactly the chat-flow shape
/// `U -> N -> head`), minting the run_id (`'r_' || head id`), and the notice
/// keeps its run_id NULL. The minted run is contract-valid: a form-A continue
/// with the continuation answer resumes it to a terminal A.
///
/// Like (g), the `[U, N]` pre-state is seeded directly (test setup): a U with
/// a chat-flow notice is not reachable via a mid-run drop (whose earliest
/// committed leaf is a C), so it is the pre-existing state the continue
/// advances from.
#[tokio::test]
async fn continue_off_user_run_notice_starts_run() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // Seed the `[U, N]` user run: U (run_id NULL, bvcv col 1 — it has a child)
    // and N (the chat-flow synthetic notice: role 'synthetic', content_type
    // 'text', run_id NULL, parent U, variant 1, bvcv col 0 — non-U rows store
    // 0). U's content is the encoded single text block `[MOCK_CONTINUATION]`,
    // so the mock's first round emits a continuation-pause C.
    let u_id = uuid::Uuid::new_v4().to_string();
    let n_id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason) VALUES (?, ?, 'user', ?, 'text', NULL, 0, NULL, 1, NULL)",
        &u_id,
        &conv_id,
        "[{\"type\":\"text\",\"text\":\"[MOCK_CONTINUATION]\"}]"
    )
    .execute(&pool)
    .await
    .expect("insert the user run's U");
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason) VALUES (?, ?, 'synthetic', ?, 'text', ?, 1, NULL, 0, NULL)",
        &n_id,
        &conv_id,
        "[{\"type\":\"text\",\"text\":\"[System notice] the referenced application was updated\"}]",
        &u_id
    )
    .execute(&pool)
    .await
    .expect("insert the chat-flow notice N under U");

    // Form B (run_id absent): bvcv `{U: 1}` views N (the walk: U follows
    // variant 1 to N; N is a leaf). The run starts from the user-run unit,
    // preserving N: the first round's head hangs off N at variant 1, minting
    // the run_id.
    let continue_body = serde_json::json!({
        "tools": ["ask_calibration"],
        "branch_viewed_child_variant": bvcv_map(&u_id),
    });
    let resp = post_continue::<serde_json::Value>(
        &client,
        &format!("{base_url}/conversations/{conv_id}/continue"),
        &continue_body,
    )
    .await;
    asserts::field(&resp, "/completed", &serde_json::json!(false));
    assert!(resp["reply"].is_null(), "no reply at a pause: {resp}");
    asserts::field(&resp, "/final_leaf/role", &serde_json::json!("tool_use"));

    // The run_id is minted from the head the first round produced.
    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    let head_ids = tree.head_ids("tool_use");
    let [head_id] = head_ids.as_slice() else { panic!("expected exactly one run head, got {head_ids:?}") };
    asserts::field(&resp, "/run_id", &serde_json::json!(format!("r_{head_id}")));
    asserts::field(&resp, "/final_leaf/id", &serde_json::json!(head_id));
    let new = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new.len(), 1, "new_messages has 1 node (the head C): {resp}");
    asserts::field(&resp, "/new_messages/0/role", &serde_json::json!("tool_use"));
    asserts::field(&resp, "/new_messages/0/id", &serde_json::json!(head_id));

    // The head hangs off the NOTICE (not the U) — exactly the chat-flow shape
    // (U -> N -> head). The notice is preserved: role synthetic, run_id NULL,
    // parent U, variant 1, bvcv col 0 (non-U rows store 0).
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
    // U is unchanged: run_id NULL, still viewing N (variant 1 — N remains its
    // only child, since the head hangs off N).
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

    // The persisted chain: U, N (preserved) + C (the head).
    assert_eq!(tree.ids_by_role("user").len(), 1, "U persisted");
    assert_eq!(tree.ids_by_role("synthetic").len(), 1, "N persisted (preserved)");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "C (head) persisted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 0, "no R yet");
    assert_eq!(tree.ids_by_role("assistant").len(), 0, "no A yet");

    // The minted run is contract-valid: a form-A continue (run_id set) with
    // the continuation answer resumes the SAME run to a terminal A — proving
    // the head under the notice is a valid resume point (form A's head-lookup
    // plus the TargetViewed walk of the U -> N -> C path).
    let run_id = format!("r_{head_id}");
    let answer_body = serde_json::json!({
        "run_id": run_id,
        "tools": ["ask_calibration"],
        "answers": [{ "tool_use_id": "mock_tu_1", "content": "42i" }],
        "branch_viewed_child_variant": bvcv_map(&u_id),
    });
    let resp2 = post_continue::<serde_json::Value>(
        &client,
        &format!("{base_url}/conversations/{conv_id}/continue"),
        &answer_body,
    )
    .await;
    asserts::field(&resp2, "/completed", &serde_json::json!(true));
    asserts::field(&resp2, "/run_id", &serde_json::json!(run_id));
    // Record-on-answer: the answered `ask_calibration` pause recorded a
    // calibration_questions row (the library stores the answer verbatim) and
    // stamped the R content — the reply echoes the stamped answer verbatim.
    let list = list_library(&client, &base_url).await;
    let rows = matching_rows(&list, CONT_Q_1_1, "42i");
    assert_eq!(rows.len(), 1, "exactly one library row for (question, answer): {rows:?}");
    let row_id = rows[0]["id"].as_str().expect("the library row carries an id").to_string();
    asserts::field(
        &resp2,
        "/reply",
        &serde_json::json!(format!("mock continuation completed: 42i\n(question_id: {row_id})")),
    );
    asserts::field(&resp2, "/final_leaf/role", &serde_json::json!("assistant"));
    let new2 = resp2["new_messages"].as_array().expect("new_messages is an array: {resp2}");
    assert_eq!(new2.len(), 2, "new_messages has 2 nodes (R, A): {resp2}");
    asserts::field(&resp2, "/new_messages/0/role", &serde_json::json!("tool_result"));
    asserts::field(&resp2, "/new_messages/1/role", &serde_json::json!("assistant"));

    // The final persisted chain: U -> N (run_id NULL, preserved) -> C (head)
    // -> R -> A.
    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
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

    // Cleanup: delete the test's own calibration_questions row (the library is
    // global and the tests run concurrently).
    delete_row(&client, &base_url, &row_id).await;
}
