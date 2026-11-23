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
//!
//! Tree DSL (plan 0136 I1 B1): the six continuation-resume / form-B-start /
//! pre-stream-rejection tests are grown through the Tree DSL. The
//! continuation-pause runs use the pause-aware root chat (a root user carrying
//! `[MOCK_CONTINUATION[: <depth>]]` + `root_tools(["ask_calibration"])`, which
//! pauses the conversation-creating run at the resumable C-leaf — the run
//! head, `$root_assistant`) and are resumed with `continue_with`; the form-B
//! starts adopt a pre-seeded childless-U (or `[U, N]`) conversation
//! (`pre_seeded_conv` + `continue_off_head`); and the pre-stream rejections
//! are recorded via `expect_continue_rejected(_answered)`, whose grow arm
//! asserts the error substring and the status (the full DYNAMIC message — the
//! cross-conversation d3 names the head and both convs — is then asserted
//! post-grow on the recorded `continue_{k}` response). The three remaining
//! tests (`continue_crash_resume_from_c_tools_executes_pending`,
//! `continue_crash_resume_from_r_next_round`,
//! `continue_mixed_turn_executes_then_pauses_then_completes`) are NOT migrated
//! here: they need a C-leaf / R-leaf mid-run state (a completed-run-then-
//! delete, or a mixed turn) that the pause-aware root chat does not produce,
//! and they stay on the hand-rolled surface.

use reqwest::{Client, StatusCode};
use sqlx::sqlite::SqlitePool;

use crate::testkit::mock;
use crate::testkit::{
    asserts, check_backend, delete_json_status, delete_row, get_backend_url, get_db_pool, list_library, matching_rows,
    post_continue, post_json_status, post_run_stream, seed_childless_u, seed_conversation, BranchCtx, ContinueAnswer,
    Forest, ForestGrow, Tree, TreeSpec, MOCK_CONTINUATION_CONTENT,
};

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
        "message": mock::native_tool(None),
        "model_id": "mock-chat-v1",
        "tools": ["query_sql"],
    });
    post_run_stream(client, &format!("{base_url}/"), &body).await;
    let tree = Tree::from_api(client, base_url, conv_id, BranchCtx::new(conv_id.to_string())).await;
    let u_id = tree.sole_id("user");
    let head_id = tree.sole_head_id("tool_use"); // the C (head)
    let a_id = tree.sole_id("assistant");
    let r_id = tree.sole_id("tool_result");
    let delete_body =
        serde_json::json!({ "branch_viewed_child_variant": bvcv_map(&u_id), "delete_sibling_set": false });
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
        "message": mock::mixed(),
        "model_id": "mock-chat-v1",
        "tools": ["ask_calibration", "query_sql"],
    });
    post_run_stream(client, &format!("{base_url}/"), &body).await;
    let tree = Tree::from_api(client, base_url, conv_id, BranchCtx::new(conv_id.to_string())).await;
    let u_id = tree.sole_id("user");
    let head_id = tree.sole_head_id("tool_use"); // the C (head)
    let r_id = tree.sole_id("tool_result");
    let delete_body =
        serde_json::json!({ "branch_viewed_child_variant": bvcv_map(&u_id), "delete_sibling_set": false });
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
    let forest = Forest::fresh().await;

    // A depth-1 continuation chat: the conversation-creating run PAUSES at the
    // resumable C-leaf (the run head, `$root_assistant` — the C carries
    // ask_calibration / mock_tu_1, a pure continuation pause). `continue_with`
    // resumes the SAME run with the answer → a terminal A.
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

    // Form A: the SAME run advanced at its C leaf with the continuation answer.
    let resp = forest.op_response("continue_0").expect("the continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(true));
    asserts::field(resp, "/run_id", &serde_json::json!(run_id));
    asserts::field(resp, "/conversation_id", &serde_json::json!(conv_id));
    // Record-on-answer: the answered `ask_calibration` pause recorded a
    // calibration_questions row (the library stores the answer verbatim) and
    // stamped the R content with the question_id — so the reply (which echoes
    // the last tool result content verbatim, wire = DB) carries the stamp.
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

    // The persisted chain matches: U, C (head), R (the answer), A (terminal).
    assert_eq!(tree.ids_by_role("user").len(), 1, "U persisted");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "C (head) persisted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 1, "R (the answer) persisted");
    assert_eq!(tree.ids_by_role("assistant").len(), 1, "A (terminal) persisted");

    // Cleanup: delete the test's own calibration_questions row (the library is
    // global and the tests run concurrently). The conversation and its messages
    // are cleaned up by the forest.
    delete_row(&forest.client, &forest.base_url, &row_id).await;
}

/// (b) A depth-2 continuation run pauses, resumes to a SECOND (chained) pause,
/// then resumes to a terminal A. The first continue answers pause 1 and the
/// advance emits pause 2 (completed=false, final leaf a tool_use C); the second
/// continue answers pause 2 and the run completes.
#[tokio::test]
async fn continue_chains_continuation_points() {
    let forest = Forest::fresh().await;

    // A depth-2 continuation chat: the conversation-creating run PAUSES at
    // pause 1 (the run head, `$root_assistant` — C1 carries ask_calibration /
    // mock_tu_1). Continue #1 answers pause 1 → the advance emits pause 2 (a
    // chained pause, C2 / mock_tu_2); continue #2 answers pause 2 → a terminal A.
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

    // Continue #1: answer pause 1. The advance emits pause 2 (a chained pause).
    let resp1 = forest.op_response("continue_0").expect("continue #1 op response is recorded");
    asserts::field(resp1, "/completed", &serde_json::json!(false));
    asserts::field(resp1, "/run_id", &serde_json::json!(run_id));
    assert!(resp1["reply"].is_null(), "no reply at a pause (reply is absent): {resp1}");
    asserts::field(resp1, "/final_leaf/role", &serde_json::json!("tool_use"));
    let new1 = resp1["new_messages"].as_array().expect("new_messages is an array: {resp1}");
    assert_eq!(new1.len(), 2, "continue #1 new_messages has 2 nodes (R, C): {resp1}");
    asserts::field(resp1, "/new_messages/0/role", &serde_json::json!("tool_result"));
    asserts::field(resp1, "/new_messages/1/role", &serde_json::json!("tool_use"));

    // Continue #2: answer pause 2. The run completes at a terminal A.
    let resp2 = forest.op_response("continue_1").expect("continue #2 op response is recorded");
    asserts::field(resp2, "/completed", &serde_json::json!(true));
    asserts::field(resp2, "/run_id", &serde_json::json!(run_id));
    // Record-on-answer: pause 2's answer recorded a calibration_questions row
    // and stamped the R content — the reply echoes the stamped answer verbatim.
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

    // The persisted chain: U, C1, R1, C2, R2, A.
    assert_eq!(tree.ids_by_role("user").len(), 1, "U persisted");
    assert_eq!(tree.ids_by_role("tool_use").len(), 2, "C1 and C2 persisted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 2, "R1 and R2 persisted");
    assert_eq!(tree.ids_by_role("assistant").len(), 1, "A persisted");

    // Cleanup: delete the test's own two calibration_questions rows (one per
    // answered pause; the library is global and the tests run concurrently).
    for (question, answer) in [(CONT_Q_1_2, "first"), (CONT_Q_2_2, "second")] {
        let rows = matching_rows(&list, question, answer);
        assert_eq!(rows.len(), 1, "exactly one library row for ({question}, {answer}): {rows:?}");
        let row_id = rows[0]["id"].as_str().expect("the library row carries an id").to_string();
        delete_row(&forest.client, &forest.base_url, &row_id).await;
    }
}

/// (c) Continuing a run already at its terminal A is rejected (400), naming the
/// terminal leaf — a completed run has nothing to advance.
#[tokio::test]
async fn continue_rejects_completed_run_naming_terminal_leaf() {
    let forest = Forest::fresh().await;

    // A completing (non-continuation) run → U, C, R, A (a terminal A leaf). The
    // run head is the C (`$root_tool_use_1`); a form-A continue names it.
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
    // The full DYNAMIC message names the terminal A leaf (the grow arm asserted
    // the static prefix + the 400 status; the leaf id is only knowable post-grow).
    let resp = forest.op_response("continue_0").expect("the rejection op response is recorded");
    assert!(
        resp["error"]
            .as_str()
            .unwrap_or_default()
            .contains(&format!("the run already completed at its terminal A node {a_id}")),
        "the rejection names the terminal A leaf: {resp}"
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
///
/// Tree DSL (plan 0136 I1 B1): every sub-case is a pre-stream rejection (the
/// check fires before any run DB read), so the DSL's constructions are
/// behavior-equivalent to the originals' raw POSTs. d1/d2 adopt a pre-seeded
/// childless-U conv (the pre-seed surface's minimal expressible pre-state — the
/// extra U row is invisible to the wire, since the rejection fires before the
/// run is read); d3 grows conv_a (a run with a head — a pause root chat, whose
/// content is irrelevant: the cross-conv check fires before leaf derivation)
/// and conv_b (a childless-U pre-seed), and rejects a continue on conv_b that
/// names conv_a's head via a RAW run_id; d5/d6 share one pause root chat. The
/// rejections are recorded via `expect_continue_rejected(_answered)`, whose grow
/// arm asserts the (static) error substring + the status. Only d3's error is
/// dynamic (it names the head and both conversations) — that full text is
/// asserted post-grow on the recorded `continue_0` response, captured BEFORE the
/// next grow clears the op responses.
#[tokio::test]
async fn continue_rejection_set() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;

    // d3: a cross-conversation run_id → 404 naming the head and both
    // conversations. conv_a has a run (head); the continue targets conv_b.
    // Grown first so its tree is addressable by name; the run's content is
    // irrelevant — the cross-conv check fires before leaf derivation.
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

    // conv_b: a childless-U pre-seed; the continue targets conv_b (the spec's
    // own conv) with a run_id naming conv_a's head (a RAW string) → cross-conv
    // 404. The cross-conv-ness is the run_id, not the URL (conv: None).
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
    // The full DYNAMIC message names the head and both conversations (the grow
    // arm asserted the static prefix + the 404; the ids are only knowable
    // post-grow). Capture BEFORE any further grow clears the op responses.
    let d3_body = forest.op_response("continue_0").expect("the cross-conv rejection is recorded").clone();
    assert!(
        d3_body["error"].as_str().unwrap_or_default().contains(&format!(
            "run {head_a} (run_id r_{head_a}) is in conversation {conv_a_id}, not conversation {conv_b_id}"
        )),
        "names the head and both conversations: {d3_body}"
    );

    // d1: a malformed run_id (no 'r_' prefix) → 400 naming the value.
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

    // d2: a well-formed run_id whose head does not exist → 404 naming it.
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

    // d5/d6 share a pure continuation pause (U + C with ask_calibration /
    // mock_tu_1). Both are pre-stream rejections, so the state is unchanged
    // between them — the rejections leave no trace. Both errors are static
    // (mock_tu_1 is deterministic), so the grow arm asserts them verbatim.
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

    // The pre-seeded convs (conv_b, d1, d2) are owned by this test (the forest
    // does not adopt pre-seeded convs); their guards live to end-of-test. conv_a
    // and d5d6 are root-chat convs, cleaned up by the forest on drop.
    let _ = forest;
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
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;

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
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;

    // A completing run → U, C, R, A.
    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": mock::native_tool(None),
        "model_id": "mock-chat-v1",
        "tools": ["query_sql"],
    });
    post_run_stream(&client, &format!("{base_url}/"), &body).await;

    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    let u_id = tree.sole_id("user");
    let head_id = tree.sole_head_id("tool_use");
    let a_id = tree.sole_id("assistant");
    let run_id = format!("r_{head_id}");
    let bvcv = bvcv_map(&u_id);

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
/// same as `seed_conversation` seeding the conversation itself.
///
/// Tree DSL (plan 0136 I1 B1): the pre-seeded childless-U conv is adopted via
/// `pre_seeded_conv`, and `continue_off_head` (form B — the `run_id` key is
/// omitted from the payload, wire-faithful) starts the run off the viewed
/// childless U. The pause-state wire facts (completed=false, reply null, final
/// leaf the head C, the minted run_id, new_messages [C]) are asserted on the
/// recorded `continue_0` response (wire = DB at the pause); the persisted chain
/// is read from the tree oracle.
#[tokio::test]
async fn continue_off_childless_u_starts_run() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;

    // A childless U (the run's first resumable row, D4): the run has not started
    // (no head). Content is the encoded single text block `[MOCK_CONTINUATION]`,
    // so the mock's first round emits a continuation-pause C.
    // The test never needs the U's id (the bvcv is empty — a childless U
    // carries no key), so the seed's returned id is discarded.
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;
    seed_childless_u(&pool, &conv_id, MOCK_CONTINUATION_CONTENT).await;

    // Form B (run_id absent): the viewed leaf is the childless U (empty bvcv — a
    // childless U carries no key). The run starts; the first round produces the
    // head (a continuation-pause C), minting the run_id.
    let forest = forest
        .grow(TreeSpec::new("off_u").pre_seeded_conv(&conv_id).continue_off_head(vec!["ask_calibration".to_string()]))
        .await;

    let tree = forest.first_tree();
    let head_id = tree.sole_head_id("tool_use");
    let run_id = format!("r_{head_id}");

    // The form-B continue (the PAUSE): completed=false, no reply, final leaf the
    // head C, the minted run_id.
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
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;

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
///
/// Tree DSL (plan 0136 I1 B1): the `[U, N]` pre-state is adopted via
/// `pre_seeded_conv` (the notice N is inserted raw BEFORE the adopt — the
/// pre-seed surface reads and asserts the `[U, N]` shape, registering U as
/// `$root_user` and N as `$root_notice`). `continue_off_head` (form B) starts
/// the run off the user-run unit (bvcv `{U:1}` is synced from the adopt's GET —
/// U views N at variant 1); the trailing `continue_with` (form A) resumes the
/// SAME run — the run head is the C the form-B continue created (`$continue_0_0`)
/// — to a terminal A. The pause-state wire facts are asserted on the recorded
/// `continue_0` response; the heavy DB asserts on the N/U columns (raw sqlx
/// reads) and the persisted chain are preserved.
#[tokio::test]
async fn continue_off_user_run_notice_starts_run() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;

    // Seed the `[U, N]` user run: U (run_id NULL, bvcv col 1 — it has a child)
    // and N (the chat-flow synthetic notice: role 'synthetic', content_type
    // 'text', run_id NULL, parent U, variant 1, bvcv col 0 — non-U rows store
    // 0). U's content is the encoded single text block `[MOCK_CONTINUATION]`,
    // so the mock's first round emits a continuation-pause C.
    let u_id = seed_childless_u(&pool, &conv_id, MOCK_CONTINUATION_CONTENT).await;
    let n_id = uuid::Uuid::new_v4().to_string();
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
    // the run_id. The trailing form-A `continue_with` resumes the SAME run —
    // the run head is the C the form-B continue created (`$continue_0_0`) — to
    // a terminal A, proving the head under the notice is a valid resume point
    // (form A's head-lookup plus the TargetViewed walk of the U -> N -> C path).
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

    // The form-B continue (the PAUSE): completed=false, no reply, final leaf the
    // head C. The head's id is read from the PAUSE response's final_leaf — NOT
    // the final tree's sole_head_id (after the re-continue the C is no longer a
    // leaf, the terminal A is).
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

    // The form-A re-continue (the RESUME): the SAME run advanced to a terminal A
    // — the run_id is unchanged, new_messages is [R (the answer), A (the
    // terminal)].
    let resp2 = forest.op_response("continue_1").expect("the form-A re-continue op response is recorded");
    asserts::field(resp2, "/completed", &serde_json::json!(true));
    asserts::field(resp2, "/run_id", &serde_json::json!(run_id));
    // Record-on-answer: the answered `ask_calibration` pause recorded a
    // calibration_questions row (the library stores the answer verbatim) and
    // stamped the R content — the reply echoes the stamped answer verbatim.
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

    // The final persisted chain: U -> N (run_id NULL, preserved) -> C (head)
    // -> R -> A. (The intermediate "no R yet / no A yet" is the form-B response's
    // new_messages = [C] above.)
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
    // global and the tests run concurrently). The conversation and its messages
    // are owned by this test (the ConvGuard) — the forest does not adopt the
    // pre-seeded conv.
    delete_row(&forest.client, &forest.base_url, &row_id).await;
}
