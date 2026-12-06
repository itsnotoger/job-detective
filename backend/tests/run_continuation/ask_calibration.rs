use reqwest::StatusCode;
use sqlx::sqlite::SqlitePool;

use crate::testkit::mock;
use crate::testkit::{
    asserts, delete_row, get_db_pool, list_library, matching_rows, BranchOp, ContinueAnswer, DeleteMode, Forest,
    ForestGrow, TreeSpec,
};

const MOCK_QUESTION: &str = "mock calibration question (pause 1/1 of the run)";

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

#[tokio::test]
async fn ask_calibration_chat_pauses_at_c_leaf() {
    let forest = Forest::fresh().await;
    let pool = get_db_pool().await;

    let spec = TreeSpec::new("ask_cal_pause")
        .root_user(mock::ask_calibration(None))
        .root_tools(["ask_calibration"])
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

#[tokio::test]
async fn ask_calibration_continue_records_qa_verbatim_once() {
    let forest = Forest::fresh().await;
    let pool = get_db_pool().await;

    const ANSWER: &str = "Choice A";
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

    let list = list_library(&forest.client, &forest.base_url).await;
    let rows = matching_rows(&list, MOCK_QUESTION, ANSWER);
    assert_eq!(rows.len(), 1, "exactly one library row for the answered question: {list}");
    let row_id = rows[0]["id"].as_str().expect("the row has an id: {list}").to_string();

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

    let list2 = list_library(&forest.client, &forest.base_url).await;
    assert_eq!(
        matching_rows(&list2, MOCK_QUESTION, ANSWER).len(),
        1,
        "still exactly one row (no duplicate on re-processing): {list2}"
    );

    delete_row(&forest.client, &forest.base_url, &row_id).await;
}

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

    let list = list_library(&forest.client, &forest.base_url).await;
    let rows = matching_rows(&list, MOCK_QUESTION, SKIP);
    assert_eq!(rows.len(), 1, "the skip records a row (the answer is the skip signal, verbatim): {list}");
    let row_id = rows[0]["id"].as_str().expect("the row has an id: {list}").to_string();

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

#[tokio::test]
async fn truncated_run_rejects_answer() {
    let forest = Forest::fresh().await;

    // The truncated state (a C-leaf with a pending NON-continuation tool_use)
    // can no longer arise from a client drop — the generation churns past
    // disconnect and commits the tool's R — and delete never executes pending
    // tools, so build it by complete-then-delete: grow the completing
    // [MOCK_NATIVE_TOOL] run (U→C→R→A), then delete the A and the R. The
    // answer names the mock's deterministic mock_tu_1 (validated post-grow via
    // tool_use_id_name), so the rejection is about the tool's kind, not a dummy id.
    let spec = TreeSpec::new("ask_cal_trunc")
        .root_user(mock::native_tool(None))
        .root_tools(["query_sql"])
        .root_assy("poc final: []")
        .delete("$root_assistant", DeleteMode::Message)
        .delete("$root_tool_result_1", DeleteMode::Message)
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

    assert_eq!(tree.ids_by_role("assistant").len(), 0, "A is gone (the completing run's terminal A was deleted)");
    assert_eq!(tree.ids_by_role("tool_result").len(), 0, "R is gone (the completing run's echo R was deleted)");
    assert_eq!(tree.ids_by_role("user").len(), 1, "the U remains");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "the C-leaf (the pending query_sql) remains");

    let (pending_id, pending_name) = tree.tool_use_id_name("$root_tool_use_1");
    assert_eq!(pending_id, "mock_tu_1", "the C's pending tool_use is the real mock_tu_1 (the id the answer names)");
    assert_eq!(pending_name, "query_sql", "the C's pending tool_use is query_sql (non-continuation)");

    let resp = forest.op_response("continue_0").expect("the rejected continue op response is recorded");
    let err = resp["error"].as_str().unwrap_or_default();
    assert!(
        err.contains("non-continuation tool_use(s) still pending"),
        "names the state (pending non-continuation tool_use — they will be executed, not answered): {resp}"
    );
    assert!(err.contains("no answers are expected"), "rejects the answer: {resp}");
}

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

    let root_chat = forest.op_response("root_chat").expect("the root chat op response is recorded");
    let relayed = root_chat["new_messages"].as_array().expect("new_messages is an array: {root_chat}");
    assert_eq!(relayed.len(), 2, "pre-branch: exactly 2 relayed nodes (U, C) — the U has one child: {root_chat}");
    assert_eq!(relayed[0]["role"], "user", "line 0 is U: {root_chat}");
    assert_eq!(relayed[1]["role"], "tool_use", "line 1 is the continuation-pause C: {root_chat}");

    let branch_resp = forest.op_response("$root_assistant_branch_0").expect("the branch op response is recorded");
    assert_eq!(branch_resp["variant"], 2, "the new head is a fresh sibling variant (2) under the U: {branch_resp}");

    assert_eq!(count_children(&pool, &u_id).await, 2, "the U now has two children (the old + the new head C)");
    assert_eq!(tree.ids_by_role("tool_use").len(), 2, "two C heads (the re-run paused again at its own C)");
    assert_eq!(tree.ids_by_role("assistant").len(), 0, "no terminal A (the re-run paused)");
}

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

    let tree = forest.trees.get(&new_conv_id).expect("the forked conversation's tree is grown");
    assert_eq!(tree.ids_by_role("user").len(), 1, "the clone has one U node");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "the clone has one C node (the pending head)");
    assert_eq!(tree.ids_by_role("tool_result").len(), 0, "the clone has no R");
    assert_eq!(tree.ids_by_role("assistant").len(), 0, "the clone has no terminal A");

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

    let resp = forest.op_response("continue_0").expect("the continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(true));

    let list = list_library(&forest.client, &forest.base_url).await;
    let rows = matching_rows(&list, MOCK_QUESTION, ANSWER);
    assert_eq!(rows.len(), 1, "the answered Q&A is recorded: {list}");
    let row_id = rows[0]["id"].as_str().expect("the row has an id: {list}").to_string();

    assert_eq!(tree.ids_by_role("tool_use").len(), 0, "the run subtree's head C is deleted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 0, "the run subtree's R is deleted");
    assert_eq!(tree.ids_by_role("assistant").len(), 0, "the run subtree's A is deleted");
    assert_eq!(tree.ids_by_role("user").len(), 1, "the U remains");

    let list2 = list_library(&forest.client, &forest.base_url).await;
    assert!(
        matching_rows(&list2, MOCK_QUESTION, ANSWER).iter().any(|r| r["id"] == serde_json::json!(row_id)),
        "the durable row survives the run delete (D4 — the library is not GC'd with conversation content): {list2}"
    );

    delete_row(&forest.client, &forest.base_url, &row_id).await;
}

const MOCK_MULTI_Q1: &str = "mock multi calibration question 1/2";
const MOCK_MULTI_Q2: &str = "mock multi calibration question 2/2";

#[tokio::test]
async fn continue_batched_multi_calibration_records_both_and_resumes() {
    let forest = Forest::fresh().await;
    let pool = get_db_pool().await;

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

    let root_chat = forest.op_response("root_chat").expect("the root chat op response is recorded");
    assert!(root_chat["reply"].is_null(), "the pause carries no reply: {root_chat}");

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

    let resp = forest.op_response("continue_0").expect("the continue op response is recorded");
    assert_eq!(resp["completed"], true, "the run resumed and completed (no re-pause): {resp}");
    assert_eq!(resp["run_id"], run_id, "the run_id is unchanged (the same run advanced): {resp}");
    assert_eq!(resp["final_leaf"]["role"], "assistant", "the final leaf is a terminal A: {resp}");
    let new_messages = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new_messages.len(), 2, "new_messages has 2 nodes (R, A): {resp}");
    assert_eq!(new_messages[0]["role"], "tool_result", "new_messages[0] is the merged R: {resp}");
    assert_eq!(new_messages[1]["role"], "assistant", "new_messages[1] is the terminal A: {resp}");

    assert_eq!(tree.ids_by_role("tool_result").len(), 1, "ONE merged R node persisted");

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

    let expected_reply = format!("mock multi ask_calibration completed: {}", stamped.join(" | "));
    assert_eq!(resp["reply"], expected_reply, "the reply echoes the stamped tool_results verbatim: {resp}");

    delete_row(&forest.client, &forest.base_url, &q1).await;
    delete_row(&forest.client, &forest.base_url, &q2).await;
}
