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
//!
//! Tree DSL (plan 0136 I1 B1 + I3): every test grows off a root chat. The
//! `ask_calibration` tests grow off a pause-aware root chat — a root user
//! carrying the bare `[MOCK_ASK_CALIBRATION]` marker (`mock::ask_calibration(None)`)
//! plus `root_tools(["ask_calibration"])`, which pauses the conversation-creating
//! run at the resumable C-leaf (labeled `$root_assistant` — the run head,
//! `run_id = r_{C_id}`). `continue_with` / `continue_multi` resume it with the
//! answer(s); `branch` / `fork` / `delete` / `expect_chat_rejected_with_tools`
//! probe the paused run's edit surface. The pause-state wire facts (the
//! relayed `new_messages` are EXACTLY [U, C] — no echo R, no terminal A — and
//! the final line's `reply` is null) are asserted on the recorded `root_chat`
//! response (wire = DB at the pause); the C row's persisted facts (its blocks
//! and `run_id`) are read from the DB post-grow. `truncated_run_rejects_answer`
//! (plan 0136 I3) builds a NON-continuation C-leaf by complete-then-delete: a
//! `[MOCK_NATIVE_TOOL]` root chat (U→C→R→A) with `root_tools(["query_sql"])`,
//! then `.delete("$root_assistant", Message)` (the A) +
//! `.delete("$root_tool_result_1", Message)` (the R) leave the C
//! (`$root_tool_use_1`, pending query_sql) as a childless leaf; the rejected
//! answer names the mock's deterministic `mock_tu_1` (validated post-grow via
//! `tool_use_id_name`).

use reqwest::StatusCode;
use sqlx::sqlite::SqlitePool;

use crate::testkit::mock;
use crate::testkit::{
    asserts, delete_row, get_db_pool, list_library, matching_rows, BranchOp, ContinueAnswer, DeleteMode, Forest,
    ForestGrow, TreeSpec,
};

/// The mock's deterministic question for a depth-1 `[MOCK_ASK_CALIBRATION]`
/// run (only ever produced by this module's runs).
const MOCK_QUESTION: &str = "mock calibration question (pause 1/1 of the run)";

// ── Local helpers ────────────────────────────────────────────────────────

/// The content blocks of a node (regrouped from `content_blocks`): a JSON
/// array of block objects — the wire form the legacy `content` column carried.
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

/// Count the direct children of a node (nodes whose parent_message_id = id).
async fn count_children(pool: &SqlitePool, parent_id: &str) -> i64 {
    sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE parent_message_id = ?", parent_id)
        .fetch_one(pool)
        .await
        .expect("count the node's children")
}

// ── 1. the chat flow pauses at a resumable C-leaf ─────────────────────────

/// A `[MOCK_ASK_CALIBRATION]` chat ends at a RESUMABLE C-leaf (role `tool_use`,
/// the `ask_calibration` tool_use, childless, carrying the run's `run_id`) —
/// a legal paused state, NOT by executing the tool (no echo R, no terminal
/// A). The C carries the question + choices that the user will answer via
/// `continue`.
#[tokio::test]
async fn ask_calibration_chat_pauses_at_c_leaf() {
    let forest = Forest::fresh().await;
    let pool = get_db_pool().await;

    // A NORMAL (non-aborted) chat whose first round is a continuation pause:
    // `ask_calibration` is in the offered set, so the mock emits its
    // continuation tool_use (`mock_tu_1`) on the first round and the
    // conversation-creating run PAUSES at the resumable C-leaf (labeled
    // `$root_assistant` — the run head, `run_id = r_{C_id}`).
    let spec = TreeSpec::new("ask_cal_pause")
        .root_user(mock::ask_calibration(None))
        .root_tools(["ask_calibration"])
        .root_assy("ignored — the mock decides the reply");
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    let conv_id = tree.conversation_id.clone();
    let u_id = tree.sole_id("user");
    let head_id = tree.sole_head_id("tool_use");

    // The root chat (the PAUSE): the run terminated (a final type-less line is
    // present — grow would have panicked otherwise) but at a PAUSE, not a
    // completion. The relayed `new_messages` are EXACTLY [U, C] — no R (the
    // tool was NOT executed), no terminal A; the final line's assistant node
    // is the C-leaf, and its reply is null (a pause, not a completion).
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

    // DB: U + C persisted; NO R; NO terminal A.
    assert_eq!(tree.ids_by_role("user").len(), 1, "U persisted");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "C (head) persisted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 0, "NO R — the continuation tool was NOT executed (no echo)");
    assert_eq!(tree.ids_by_role("assistant").len(), 0, "NO terminal A — the run paused at the C");

    // The C-leaf: role tool_use, childless, carrying the ask_calibration
    // tool_use (`mock_tu_1`) with its question + choices, and the run's
    // `run_id` (`'r_' || its own id).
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
    let forest = Forest::fresh().await;
    let pool = get_db_pool().await;

    const ANSWER: &str = "Choice A";
    // The pause-aware root chat pauses the run at the C-leaf; `continue_with`
    // resumes the SAME run to a terminal A (record-on-answer). The re-`continue`
    // (the idempotency probe) is a *rejected* attempt carrying the SAME answer —
    // it 400s at the leaf-role check (the run already completed) and records
    // nothing, so `expect_continue_rejected_answered` reproduces the original's
    // re-continue wire (answers included) and asserts the 400 + "already
    // completed" at grow time.
    let spec = TreeSpec::new("ask_cal_cont")
        .root_user(mock::ask_calibration(None))
        .root_tools(["ask_calibration"])
        .root_assy("ignored — the mock decides the reply")
        .continue_with(
            "$root_assistant",
            ContinueAnswer { tool_use_id: "mock_tu_1".to_string(), content: ANSWER.to_string() },
            vec!["ask_calibration".to_string()],
        )
        .expect_continue_rejected_answered(
            "$root_assistant",
            None,
            vec!["ask_calibration".to_string()],
            vec![ContinueAnswer { tool_use_id: "mock_tu_1".to_string(), content: ANSWER.to_string() }],
            StatusCode::BAD_REQUEST,
            "already completed",
        );
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    let conv_id = tree.conversation_id.clone();
    let head_id = tree.sole_head_id("tool_use");
    let run_id = format!("r_{head_id}");

    // The continue (the RESUME): the SAME run advanced to a terminal A — the
    // run_id is unchanged (the same run advanced), and new_messages is
    // [R (the answer), A (the terminal)].
    let resp = forest.op_response("continue_0").expect("the continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(true));
    asserts::field(resp, "/run_id", &serde_json::json!(run_id));
    asserts::field(resp, "/conversation_id", &serde_json::json!(conv_id));
    asserts::field(resp, "/final_leaf/role", &serde_json::json!("assistant"));
    let new_messages = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new_messages.len(), 2, "new_messages has 2 nodes (R, A): {resp}");
    asserts::field(resp, "/new_messages/0/role", &serde_json::json!("tool_result"));
    asserts::field(resp, "/new_messages/1/role", &serde_json::json!("assistant"));

    // The persisted chain: U, C (head), R (the answer), A (terminal).
    assert_eq!(tree.ids_by_role("user").len(), 1, "U persisted");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "C (head) persisted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 1, "R (the answer) persisted");
    assert_eq!(tree.ids_by_role("assistant").len(), 1, "A (terminal) persisted");

    // RECORD-ON-ANSWER (D3): exactly one durable row — the question from the
    // tool_use, the answer VERBATIM (D10).
    let list = list_library(&forest.client, &forest.base_url).await;
    let rows = matching_rows(&list, MOCK_QUESTION, ANSWER);
    assert_eq!(rows.len(), 1, "exactly one library row for the answered question: {list}");
    let row_id = rows[0]["id"].as_str().expect("the row has an id: {list}").to_string();

    // D4 stamping: the persisted R is the verbatim answer PLUS the stamp line
    // on a new line, and the stamped id IS the row's id. Wire = DB: the mock
    // echoes exactly what it received, so the reply carries the stamp too —
    // while the library's `answer` column stays verbatim (invariant (a)).
    let r_id = tree.sole_id("tool_result");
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
    asserts::field(resp, "/reply", &serde_json::json!(format!("mock ask_calibration completed: {r_content}")));

    // Idempotency: the re-continue 400s (asserted at grow via
    // expect_continue_rejected_answered — the leaf is the terminal A) and
    // records NOTHING.
    let list2 = list_library(&forest.client, &forest.base_url).await;
    assert_eq!(
        matching_rows(&list2, MOCK_QUESTION, ANSWER).len(),
        1,
        "still exactly one row (no duplicate on re-processing): {list2}"
    );

    // Explicit cleanup: the library is global — delete the row (the
    // conversation delete does not cascade to it).
    delete_row(&forest.client, &forest.base_url, &row_id).await;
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
    let forest = Forest::fresh().await;
    let pool = get_db_pool().await;

    const SKIP: &str = "[skipped]";
    let spec = TreeSpec::new("ask_cal_skip")
        .root_user(mock::ask_calibration(None))
        .root_tools(["ask_calibration"])
        .root_assy("ignored — the mock decides the reply")
        .continue_with(
            "$root_assistant",
            ContinueAnswer { tool_use_id: "mock_tu_1".to_string(), content: SKIP.to_string() },
            vec!["ask_calibration".to_string()],
        );
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    let resp = forest.op_response("continue_0").expect("the continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(true));

    // The skip is recorded like any answer — a row for EVERY question,
    // including skips (D3/D10).
    let list = list_library(&forest.client, &forest.base_url).await;
    let rows = matching_rows(&list, MOCK_QUESTION, SKIP);
    assert_eq!(rows.len(), 1, "the skip records a row (the answer is the skip signal, verbatim): {list}");
    let row_id = rows[0]["id"].as_str().expect("the row has an id: {list}").to_string();

    // D4 stamping applies to the skip too: the persisted R is the verbatim
    // signal PLUS the stamp line (the stamp id IS the row's id), and wire = DB
    // — the reply carries the stamp. The library stays verbatim.
    let r_id = tree.sole_id("tool_result");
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
    asserts::field(resp, "/reply", &serde_json::json!(format!("mock ask_calibration completed: {r_content}")));

    delete_row(&forest.client, &forest.base_url, &row_id).await;
}

// ── 4. a truncated (non-continuation pending) run is still illegal ────────

/// The generalized validation did not weaken: a TRUNCATED run (a C-leaf with a
/// pending NON-continuation tool_use) given an answer is still rejected — the
/// tools are executed via `continue`, not answered.
#[tokio::test]
async fn truncated_run_rejects_answer() {
    let forest = Forest::fresh().await;

    // A C-leaf with a pending non-continuation tool (query_sql — the run was
    // interrupted mid-round, before the tool executed). 0111 D6: a drop no
    // longer leaves this state (the run would execute the tool and commit R);
    // the pre-condition is reached by complete-then-delete: grow the completing
    // `[MOCK_NATIVE_TOOL]` run (U→C→R→A) with `root_tools(["query_sql"])`, then
    // delete the A (the run's last node) and the R, leaving the C
    // (`$root_tool_use_1`, pending query_sql) as a childless leaf. The pending
    // tool_use id the answer names is the mock's deterministic `mock_tu_1` —
    // validated post-grow via `tool_use_id_name` (the zero-wire replacement for
    // the raw test's `get_node_blocks` read), so the answer carries the REAL
    // pending id, not a dummy.
    let spec = TreeSpec::new("ask_cal_trunc")
        .root_user(mock::native_tool(None))
        .root_tools(["query_sql"])
        .root_assy("poc final: []")
        .delete("$root_assistant", DeleteMode::Message) // the completing run's terminal A
        .delete("$root_tool_result_1", DeleteMode::Message) // the completing run's echo R
        .expect_continue_rejected_answered(
            "$root_tool_use_1",
            None,
            vec!["query_sql".to_string()],
            vec![ContinueAnswer { tool_use_id: "mock_tu_1".to_string(), content: "x".to_string() }],
            StatusCode::BAD_REQUEST,
            "no answers are expected",
        );
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();

    // The pre-condition holds: the completing run's A and R are deleted, and
    // the C-leaf (the pending query_sql) is the sole remaining non-U node.
    assert_eq!(tree.ids_by_role("assistant").len(), 0, "A is gone (the completing run's terminal A was deleted)");
    assert_eq!(tree.ids_by_role("tool_result").len(), 0, "R is gone (the completing run's echo R was deleted)");
    assert_eq!(tree.ids_by_role("user").len(), 1, "the U remains");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "the C-leaf (the pending query_sql) remains");

    // The pending tool_use id the answer names — the mock's deterministic
    // `mock_tu_1` (name `query_sql`), confirming the answer carries the REAL
    // pending id (not a dummy) and that it is a non-continuation tool.
    let (pending_id, pending_name) = tree.tool_use_id_name("$root_tool_use_1");
    assert_eq!(pending_id, "mock_tu_1", "the C's pending tool_use is the real mock_tu_1 (the id the answer names)");
    assert_eq!(pending_name, "query_sql", "the C's pending tool_use is query_sql (non-continuation)");

    // The rejection (400 + "no answers are expected") is asserted at grow via
    // expect_continue_rejected_answered. The raw test asserted the FULL dynamic
    // error message (two substrings); the builder pins only the short substring
    // + 400, so re-assert the full message on the recorded `continue_0` response
    // (the pattern other migrated rejection tests use).
    let resp = forest.op_response("continue_0").expect("the rejected continue op response is recorded");
    let err = resp["error"].as_str().unwrap_or_default();
    assert!(
        err.contains("non-continuation tool_use(s) still pending"),
        "names the state (pending non-continuation tool_use — they will be executed, not answered): {resp}"
    );
    assert!(err.contains("no answers are expected"), "rejects the answer: {resp}");
}

// ── 5. edit ops under the paused run behave per 0099 D6 ───────────────────

/// branch under a paused `ask_calibration` run re-runs the run and pauses
/// again at a FRESH sibling C (variant 2) — the branch is legal and the new
/// head is a fresh continuation pause.
#[tokio::test]
async fn ask_calibration_branch_under_pause() {
    let forest = Forest::fresh().await;
    let pool = get_db_pool().await;

    let spec = TreeSpec::new("ask_cal_branch")
        .root_user(mock::ask_calibration(None))
        .root_tools(["ask_calibration"])
        .root_assy("ignored — the mock decides the reply")
        .branch(BranchOp { target: "$root_assistant", assy: "", tools: vec!["ask_calibration".to_string()] });
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    let u_id = tree.sole_id("user");

    // Pre-branch (at the pause): the root chat's relayed `new_messages` are
    // EXACTLY [U, C] — the U has exactly one child (the head C). Wire = DB at
    // the pause, so this is the faithful "pre-branch: the U has one child".
    let root_chat = forest.op_response("root_chat").expect("the root chat op response is recorded");
    let relayed = root_chat["new_messages"].as_array().expect("new_messages is an array: {root_chat}");
    assert_eq!(relayed.len(), 2, "pre-branch: exactly 2 relayed nodes (U, C) — the U has one child: {root_chat}");
    assert_eq!(relayed[0]["role"], "user", "line 0 is U: {root_chat}");
    assert_eq!(relayed[1]["role"], "tool_use", "line 1 is the continuation-pause C: {root_chat}");

    // The branch re-ran the run and paused again at a fresh sibling C.
    let branch_resp = forest.op_response("$root_assistant_branch_0").expect("the branch op response is recorded");
    assert_eq!(branch_resp["variant"], 2, "the new head is a fresh sibling variant (2) under the U: {branch_resp}");

    assert_eq!(count_children(&pool, &u_id).await, 2, "the U now has two children (the old + the new head C)");
    assert_eq!(tree.ids_by_role("tool_use").len(), 2, "two C heads (the re-run paused again at its own C)");
    assert_eq!(tree.ids_by_role("assistant").len(), 0, "no terminal A (the re-run paused)");
}

/// fork at a paused `ask_calibration` run's head C clones the visible path
/// (U' → C') into a NEW conversation whose C is a fresh continuation pause
/// (childless, carrying the clone's run_id).
#[tokio::test]
async fn ask_calibration_fork_under_pause() {
    let forest = Forest::fresh().await;
    let pool = get_db_pool().await;

    let spec = TreeSpec::new("ask_cal_fork")
        .root_user(mock::ask_calibration(None))
        .root_tools(["ask_calibration"])
        .root_assy("ignored — the mock decides the reply")
        .fork("$root_assistant", "ask_cal_fork_clone");
    let forest = forest.grow(spec).await;

    let fork_resp = forest.op_response("$root_assistant_fork_0").expect("the fork op response is recorded");
    let new_conv_id = fork_resp["id"].as_str().expect("the fork response has an id: {fork_resp}").to_string();
    // The forest owns the forked conversation's cleanup (push_cleanup at grow
    // time) — the original's manual `guard.track(&new_conv_id)` is subsumed.

    // The clone is U' → C' (one user + one tool_use node; no R, no A).
    let tree = forest.trees.get(&new_conv_id).expect("the forked conversation's tree is grown");
    assert_eq!(tree.ids_by_role("user").len(), 1, "the clone has one U node");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "the clone has one C node (the pending head)");
    assert_eq!(tree.ids_by_role("tool_result").len(), 0, "the clone has no R");
    assert_eq!(tree.ids_by_role("assistant").len(), 0, "the clone has no terminal A");

    // The clone's C is a fresh continuation pause: the ask_calibration
    // tool_use, childless, carrying the clone's run_id.
    let clone_head = tree.sole_head_id("tool_use");
    let c_blocks = get_node_blocks(&pool, &clone_head).await;
    let c_blocks = c_blocks.as_array().expect("the clone's C content is a block array: {c_blocks}");
    assert_eq!(c_blocks[0]["name"], "ask_calibration", "the clone's pending tool_use is ask_calibration: {c_blocks:?}");
    let c_run_id: Option<String> =
        sqlx::query_scalar!("SELECT run_id FROM conversation_messages WHERE id = ?", clone_head)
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
    let forest = Forest::fresh().await;

    let spec = TreeSpec::new("ask_cal_del")
        .root_user(mock::ask_calibration(None))
        .root_tools(["ask_calibration"])
        .root_assy("ignored — the mock decides the reply")
        .delete("$root_assistant", DeleteMode::Single);
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    assert_eq!(tree.ids_by_role("tool_use").len(), 0, "the run subtree (the head C) is deleted");
    assert_eq!(tree.ids_by_role("user").len(), 1, "the U remains (now a childless leaf)");
}

// ── 6. chat under the paused run is rejected ──────────────────────────────

/// chat under a paused `ask_calibration` run is rejected by the generation
/// gate, naming the state (a C at a continuation pause) and the specific
/// pending continuation tool_use (mock_tu_1) — the answer comes via `continue`.
#[tokio::test]
async fn ask_calibration_chat_rejected_under_pause() {
    let forest = Forest::fresh().await;

    let spec = TreeSpec::new("ask_cal_chat_rej")
        .root_user(mock::ask_calibration(None))
        .root_tools(["ask_calibration"])
        .root_assy("ignored — the mock decides the reply")
        .expect_chat_rejected_with_tools(
            "$root_assistant",
            "hi",
            vec!["ask_calibration".to_string()],
            "continuation pause",
        );
    let forest = forest.grow(spec).await;

    // The rejection names the state (a C at a continuation pause), the
    // pending continuation tool_use (mock_tu_1), and the op that answers it
    // (`continue`). The 400 + the "continuation pause" substring are asserted
    // at grow (the trailing expect_status + the arm's substring check); the
    // full error is re-checked post-grow (the original's three substrings).
    let resp =
        forest.op_response("$root_assistant_chat_rejected_0").expect("the rejected chat op response is recorded");
    let err = resp["error"].as_str().unwrap_or_default();
    assert!(err.contains("continuation pause"), "names the state (a C at a continuation pause): {resp}");
    assert!(err.contains("mock_tu_1"), "names the pending continuation tool_use (mock_tu_1): {resp}");
    assert!(err.contains("answer it with `continue`"), "names the op that answers it (`continue`): {resp}");

    // Pre-write: no new nodes were created.
    let tree = forest.first_tree();
    assert_eq!(tree.ids_by_role("user").len(), 1, "no new U was inserted");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "no new C was inserted");
}

// ── 7. D4: the durable library row survives the conversation-content delete ─

/// D4: deleting the run that produced an answer keeps the durable library row.
/// There is no public conversation-delete endpoint; the run subtree (C → R →
/// A) is the deepest conversation-content delete the public API offers. The
/// row has no `conversation_id` column and no FK cascade to the conversation,
/// so it survives — calibration is about the user, not the thread.
#[tokio::test]
async fn ask_calibration_library_row_survives_run_delete() {
    let forest = Forest::fresh().await;

    const ANSWER: &str = "Choice B";
    let spec = TreeSpec::new("ask_cal_survive")
        .root_user(mock::ask_calibration(None))
        .root_tools(["ask_calibration"])
        .root_assy("ignored — the mock decides the reply")
        .continue_with(
            "$root_assistant",
            ContinueAnswer { tool_use_id: "mock_tu_1".to_string(), content: ANSWER.to_string() },
            vec!["ask_calibration".to_string()],
        )
        .delete("$root_assistant", DeleteMode::Single);
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();

    // The continue completed the run.
    let resp = forest.op_response("continue_0").expect("the continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(true));

    let list = list_library(&forest.client, &forest.base_url).await;
    let rows = matching_rows(&list, MOCK_QUESTION, ANSWER);
    assert_eq!(rows.len(), 1, "the answered Q&A is recorded: {list}");
    let row_id = rows[0]["id"].as_str().expect("the row has an id: {list}").to_string();

    // The run subtree (C → R → A) is deleted; the U remains.
    assert_eq!(tree.ids_by_role("tool_use").len(), 0, "the run subtree's head C is deleted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 0, "the run subtree's R is deleted");
    assert_eq!(tree.ids_by_role("assistant").len(), 0, "the run subtree's A is deleted");
    assert_eq!(tree.ids_by_role("user").len(), 1, "the U remains");

    // D4: the durable library row SURVIVES the conversation-content delete.
    let list2 = list_library(&forest.client, &forest.base_url).await;
    assert!(
        matching_rows(&list2, MOCK_QUESTION, ANSWER).iter().any(|r| r["id"] == serde_json::json!(row_id)),
        "the durable row survives the run delete (D4 — the library is not GC'd with conversation content): {list2}"
    );

    delete_row(&forest.client, &forest.base_url, &row_id).await;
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
    let forest = Forest::fresh().await;
    let pool = get_db_pool().await;

    // A `[MOCK_MULTI_CALIBRATION: 2]` root chat: the mock emits TWO parallel
    // `ask_calibration` tool_uses in one round, so the conversation-creating
    // run PAUSES at a childless C-leaf carrying BOTH (a 2-element
    // pure-continuation pending set). `continue_multi` resumes it with BOTH
    // answers in ONE continue.
    let spec = TreeSpec::new("ask_cal_multi")
        .root_user(mock::multi_calibration(2))
        .root_tools(["ask_calibration"])
        .root_assy("ignored — the mock decides the reply")
        .continue_multi(
            "$root_assistant",
            vec![
                ContinueAnswer { tool_use_id: "mock_tu_1".to_string(), content: "multi answer one".to_string() },
                ContinueAnswer { tool_use_id: "mock_tu_2".to_string(), content: "multi answer two".to_string() },
            ],
            vec!["ask_calibration".to_string()],
        );
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    let head_id = tree.sole_head_id("tool_use");
    let run_id = format!("r_{head_id}");

    // The pause: the root chat's final line carries no reply.
    let root_chat = forest.op_response("root_chat").expect("the root chat op response is recorded");
    assert!(root_chat["reply"].is_null(), "the pause carries no reply: {root_chat}");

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

    // (b, c) THE BATCHED WIRE: ONE continue = ONE stream = ONE generation. The
    // run RESUMES (no re-pause): completed, the same run, terminal A — and the
    // merged R and terminal A are EXACTLY new_messages [R, A] (a single merged
    // R node, not two; one assistant message, one generation).
    let resp = forest.op_response("continue_0").expect("the continue op response is recorded");
    assert_eq!(resp["completed"], true, "the run resumed and completed (no re-pause): {resp}");
    assert_eq!(resp["run_id"], run_id, "the run_id is unchanged (the same run advanced): {resp}");
    assert_eq!(resp["final_leaf"]["role"], "assistant", "the final leaf is a terminal A: {resp}");
    let new_messages = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new_messages.len(), 2, "new_messages has 2 nodes (R, A): {resp}");
    assert_eq!(new_messages[0]["role"], "tool_result", "new_messages[0] is the merged R: {resp}");
    assert_eq!(new_messages[1]["role"], "assistant", "new_messages[1] is the terminal A: {resp}");

    // (b, cont.) the two answers merged into ONE R node (not two).
    assert_eq!(tree.ids_by_role("tool_result").len(), 1, "ONE merged R node persisted");

    // (a) BOTH rows recorded ALL-OR-NOTHING: the R carries both STAMPED
    // tool_results (the stamp id IS the row's id), and the library has exactly
    // one row per (question, answer).
    let r_id = tree.sole_id("tool_result");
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

    let list = list_library(&forest.client, &forest.base_url).await;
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
    delete_row(&forest.client, &forest.base_url, &q1).await;
    delete_row(&forest.client, &forest.base_url, &q2).await;
}
