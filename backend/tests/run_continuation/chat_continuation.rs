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
//!
//! Tree DSL (plan 0136 I1 B1): the pause-aware root chat (a root user carrying
//! `[MOCK_CONTINUATION]` + `root_tools(["ask_calibration"])`) pauses the
//! conversation-creating run at the resumable C-leaf (labeled
//! `$root_assistant` — the run head), which `continue_with` resumes with the
//! answer. The pause-state wire facts (the relayed `new_messages` are EXACTLY
//! [U, C] — no echo R, no terminal A — and the final line's `reply` is null)
//! are asserted on the recorded `root_chat` response (wire = DB at the pause);
//! the C row's persisted facts (its blocks and `run_id`) are read from the DB
//! post-grow.

use sqlx::sqlite::SqlitePool;

use crate::testkit::mock;
use crate::testkit::{
    asserts, delete_row, get_db_pool, list_library, matching_rows, ContinueAnswer, Forest, ForestGrow, TreeSpec,
};

// ── Local helpers ────────────────────────────────────────────────────────

/// The content blocks of a node (regrouped from `content_blocks`): a JSON
/// array of block objects, e.g. `{"type": "tool_use", "id": …, "name": …}` —
/// the wire form the legacy `content` column carried.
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

/// The `[MOCK_CONTINUATION]` seam's depth-1 pause question. The mock question
/// text is seam-local, and this test's answer (`42c`) is distinct from the
/// other recording tests' answers, so the (question, answer) row lookup stays
/// unambiguous across concurrent tests against the shared global library.
const CONT_QUESTION_1_1: &str = "mock continuation question (pause 1/1 of the run)";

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
    let forest = Forest::fresh().await;
    let pool = get_db_pool().await;

    // A NORMAL (non-aborted) chat whose first round is a continuation pause:
    // `ask_calibration` is in the offered set, so the mock emits its
    // continuation tool_use (`mock_tu_1`) on the first round and the
    // conversation-creating run PAUSES at the resumable C-leaf (labeled
    // `$root_assistant` — the run head, `run_id = r_{C_id}`). `continue_with`
    // resumes the SAME run with the answer → terminal A.
    let spec = TreeSpec::new("chat_cont")
        .root_user(mock::continuation(None))
        .root_tools(["ask_calibration"])
        .root_assy("ignored — the mock decides the reply")
        .continue_with(
            "$root_assistant",
            ContinueAnswer { tool_use_id: "mock_tu_1".to_string(), content: "42c".to_string() },
            vec!["ask_calibration".to_string()],
        );
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    let conv_id = tree.conversation_id.clone();
    let u_id = tree.sole_id("user");
    let head_id = tree.sole_head_id("tool_use");
    let run_id = format!("r_{head_id}");

    // The root chat (the PAUSE): the run terminated (a final type-less line is
    // present — grow would have panicked otherwise) but at a PAUSE, not a
    // completion. The relayed `new_messages` are EXACTLY [U, C] — no R (the bug
    // signature: the pre-fix run relayed an R carrying the echo), no terminal A;
    // the final line's assistant node is the C-leaf, and its reply is null (a
    // pause, not a completion). Wire = DB at the pause, so these are the
    // pause-state facts (no R, no A, C childless).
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

    // DB: the C-leaf is the run head and it is a RESUMABLE continuation pause:
    // role tool_use, carrying the ask_calibration tool_use (`mock_tu_1`) and the
    // run's `run_id` (`'r_' || its own id). (The pause's childlessness and the
    // ABSENCE of R / A are the wire facts above — the continue has since
    // appended R + A as the C's children, so they are asserted on the recorded
    // root_chat response, where wire = DB.)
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

    // The continue (the RESUME): the SAME run advanced to a terminal A — the
    // run_id is unchanged (the same run advanced, D5), and new_messages is
    // [R (the answer), A (the terminal)].
    let resp = forest.op_response("continue_0").expect("the continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(true));
    asserts::field(resp, "/run_id", &serde_json::json!(run_id));
    asserts::field(resp, "/conversation_id", &serde_json::json!(conv_id));

    // Record-on-answer: the answered `ask_calibration` pause recorded a
    // calibration_questions row (the library stores the answer verbatim) and
    // stamped the R content with the question_id — so the reply (which echoes
    // the last tool result content verbatim, wire = DB) carries the stamp.
    let list = list_library(&forest.client, &forest.base_url).await;
    let rows = matching_rows(&list, CONT_QUESTION_1_1, "42c");
    assert_eq!(rows.len(), 1, "exactly one library row for (question, answer): {rows:?}");
    let row_id = rows[0]["id"].as_str().expect("the library row carries an id").to_string();
    asserts::field(
        resp,
        "/reply",
        &serde_json::json!(format!("mock continuation completed: 42c\n(question_id: {row_id})")),
    );
    asserts::field(resp, "/final_leaf/role", &serde_json::json!("assistant"));
    let new_messages = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new_messages.len(), 2, "new_messages has 2 nodes (R, A): {resp}");
    asserts::field(resp, "/new_messages/0/role", &serde_json::json!("tool_result"));
    asserts::field(resp, "/new_messages/1/role", &serde_json::json!("assistant"));

    // The persisted chain matches: U, C (head), R (the answer), A (terminal).
    assert_eq!(tree.ids_by_role("user").len(), 1, "U persisted");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "C (head) persisted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 1, "R (the answer) persisted");
    assert_eq!(tree.ids_by_role("assistant").len(), 1, "A (terminal) persisted");

    // Cleanup: delete the test's own calibration_questions row (the library is
    // global and the tests run concurrently). The conversation and its messages
    // are cleaned up by the forest (Mode A registers the row before the root
    // chat POST).
    delete_row(&forest.client, &forest.base_url, &row_id).await;
}
