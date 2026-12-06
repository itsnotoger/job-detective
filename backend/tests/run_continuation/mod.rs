//! Run continuation over the public HTTP API: a stopped run keeps its
//! committed units (the in-flight unit rolls back; a client disconnect alone
//! does not halt a run — only the stop endpoint does), and the NDJSON run
//! response relays each persisted node, ending in the full type-less
//! `ChatResponse`.
//!
//! Local tests: `interrupted_run_keeps_intermediates` (a stop in the round-1
//! LLM window leaves U/C/R committed and A uncommitted),
//! `completing_run_final_line_is_full_response` (the final line is the full
//! `ChatResponse`, relayed in order, byte-equivalent to `new_messages`),
//! `tool_side_effects_and_result_commit_atomically` (the application side
//! effect and its R node commit together, or neither).
//!
//! Child modules: `continue_endpoint` — the `continue` endpoint;
//! `op_legality` — the chat / branch / fork / delete op-legality matrix against
//! the four pending leaf states; `chat_continuation` — the
//! `[MOCK_CONTINUATION]` chat-flow pause at a resumable C-leaf;
//! `ask_calibration` — the `[MOCK_ASK_CALIBRATION]` embedded continuation tool
//! (pause, record-on-answer `continue` including skips, generalized validation,
//! edit ops under the pause, the chat gate, `records_calibration` keying).

mod ask_calibration;
mod chat_continuation;
mod continue_endpoint;
mod notice_on_resume;
mod op_legality;
mod truncation;

use reqwest::{Client, StatusCode};
use sqlx::sqlite::SqlitePool;

use crate::testkit::mock;
use crate::testkit::{
    asserts, check_backend, get_backend_url, get_db_pool, get_parsed, post_json_status, post_run_stream,
    seed_conversation, BranchCtx, Forest, Tree,
};

async fn count_nodes(pool: &SqlitePool, conv_id: &str, role: &str) -> i64 {
    sqlx::query_scalar!(
        "SELECT COUNT(*) FROM conversation_messages WHERE conversation_id = ? AND role = ?",
        conv_id,
        role
    )
    .fetch_one(pool)
    .await
    .expect("count the run nodes")
}

/// (a) An interrupted run keeps its committed intermediates: a stop in the
/// round-1 LLM window leaves U, C and R committed, A uncommitted.
#[tokio::test]
async fn interrupted_run_keeps_intermediates() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;

    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": format!("{} {}", mock::hang(), mock::native_tool(None)),
        "model_id": "mock-chat-v1",
        "tools": ["query_sql"],
    });

    let resp = client
        .post(format!("{base_url}/"))
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .expect("the chat request succeeds");
    asserts::status(resp.status(), StatusCode::OK);
    drop(resp);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if count_nodes(&pool, &conv_id, "tool_result").await == 1 {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "the round-0 R node was never committed");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    let (status, text) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/stop"), &serde_json::json!({})).await;
    asserts::status(status, StatusCode::OK);
    assert!(text.contains("stopped"), "the stop names the outcome: {text}");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let (gstatus, gen) = get_parsed(&client, &format!("{base_url}/generations")).await;
        asserts::status(gstatus, StatusCode::OK);
        if gen == serde_json::json!({ "generations": [] }) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "the generation never cleared after the stop");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    let u = tree.ids_by_role("user").len();
    let c = tree.ids_by_role("tool_use").len();
    let r = tree.ids_by_role("tool_result").len();
    let a = tree.ids_by_role("assistant").len();
    assert_eq!(u, 1, "U (unit 0) is committed");
    assert_eq!(c, 1, "C (unit 1, the tool_use node) is committed");
    assert_eq!(r, 1, "R (unit 2: the tool result + side effects) is committed");
    assert_eq!(
        a, 0,
        "A (the final text node) is NOT committed — the run was stopped in the round-1 LLM window, before the final unit"
    );
}

#[tokio::test]
async fn completing_run_final_line_is_full_response() {
    let forest = Forest::fresh().await;
    let client = &forest.client;
    let base_url = &forest.base_url;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;

    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": mock::native_tool(None),
        "model_id": "mock-chat-v1",
        "tools": ["query_sql"],
    });

    let lines = post_run_stream(client, &format!("{base_url}/"), &body).await;

    assert_eq!(lines.len(), 7, "exactly 7 lines (U, st, C, R, st, A + final): {lines:?}");
    for i in [0usize, 2, 3, 5] {
        assert_eq!(lines[i]["type"], "message", "line {i} is a relayed message line: {lines:?}");
    }
    for i in [1usize, 4] {
        assert_eq!(lines[i]["type"], "status", "line {i} is a status line: {lines:?}");
        assert_eq!(lines[i]["stage"], "started", "line {i} is the started stage: {lines:?}");
    }
    assert!(lines[6].get("type").is_none(), "line 6 is the final (type-less) line: {lines:?}");

    assert_eq!(lines[0]["message"]["role"], "user", "line 0 is U: {lines:?}");
    assert_eq!(lines[2]["message"]["role"], "tool_use", "line 2 is C: {lines:?}");
    assert_eq!(lines[3]["message"]["role"], "tool_result", "line 3 is R: {lines:?}");
    assert_eq!(lines[5]["message"]["role"], "assistant", "line 5 is A: {lines:?}");

    let final_line = &lines[6];
    for field in [
        "reply",
        "conversation_id",
        "model_id",
        "user_message_id",
        "assistant_message_id",
        "variant",
        "selected_path_variants",
        "branch_viewed_child_variant",
        "new_messages",
    ] {
        assert!(final_line.get(field).is_some(), "the final line has the {field} field: {final_line}");
    }
    assert_eq!(final_line["conversation_id"], conv_id, "the final line's conversation_id matches: {final_line}");
    assert_eq!(
        final_line["model_id"], "mock-chat-v1",
        "the final line's model_id is the mock chat model: {final_line}"
    );

    let new_messages = final_line["new_messages"].as_array().expect("new_messages is an array: {final_line}");
    assert_eq!(new_messages.len(), 4, "new_messages has 4 nodes (U, C, R, A): {final_line}");
    assert_eq!(new_messages[0]["role"], "user", "new_messages[0] is U");
    assert_eq!(new_messages[1]["role"], "tool_use", "new_messages[1] is C");
    assert_eq!(new_messages[2]["role"], "tool_result", "new_messages[2] is R");
    assert_eq!(new_messages[3]["role"], "assistant", "new_messages[3] is A");
    for (i, &line_i) in [0usize, 2, 3, 5].iter().enumerate() {
        assert_eq!(
            lines[line_i]["message"], new_messages[i],
            "relay line {line_i} is byte-equivalent to new_messages[{i}]"
        );
    }

    let u_id = &new_messages[0]["id"];
    let c_id = &new_messages[1]["id"];
    let r_id = &new_messages[2]["id"];

    assert_eq!(
        new_messages[0]["parent_message_id"],
        serde_json::Value::Null,
        "U's parent_message_id is NULL (root): {new_messages:?}"
    );
    assert_eq!(
        new_messages[0]["run_id"],
        serde_json::Value::Null,
        "U's run_id is NULL (a U node belongs to no run): {new_messages:?}"
    );
    assert_eq!(new_messages[0]["variant"], serde_json::json!(0), "U's variant is 0: {new_messages:?}");

    assert_eq!(new_messages[1]["parent_message_id"], *u_id, "C's parent is U: {new_messages:?}");
    assert_eq!(
        new_messages[1]["run_id"],
        serde_json::json!(format!("r_{}", c_id.as_str().expect("C id is a string"))),
        "C's run_id is 'r_' || its own id: {new_messages:?}"
    );
    assert_eq!(
        new_messages[1]["variant"],
        serde_json::json!(1),
        "C (the run head) is variant 1 under U: {new_messages:?}"
    );

    assert_eq!(new_messages[2]["parent_message_id"], *c_id, "R's parent is C: {new_messages:?}");
    assert_eq!(new_messages[2]["run_id"], new_messages[1]["run_id"], "R shares the run's run_id: {new_messages:?}");
    assert_eq!(new_messages[2]["variant"], serde_json::json!(0), "R (run-internal) is variant 0: {new_messages:?}");

    assert_eq!(new_messages[3]["parent_message_id"], *r_id, "A's parent is R: {new_messages:?}");
    assert_eq!(new_messages[3]["run_id"], new_messages[1]["run_id"], "A shares the run's run_id: {new_messages:?}");
    assert_eq!(new_messages[3]["variant"], serde_json::json!(0), "A (run-internal) is variant 0: {new_messages:?}");

    for (i, &line_i) in [0usize, 2, 3, 5].iter().enumerate() {
        assert_eq!(
            lines[line_i]["message"]["parent_message_id"], new_messages[i]["parent_message_id"],
            "relay line {line_i} parent_message_id matches new_messages"
        );
        assert_eq!(
            lines[line_i]["message"]["run_id"], new_messages[i]["run_id"],
            "relay line {line_i} run_id matches new_messages"
        );
        assert_eq!(
            lines[line_i]["message"]["variant"], new_messages[i]["variant"],
            "relay line {line_i} variant matches new_messages"
        );
    }

    let tree = Tree::from_api(client, base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("user").len(), 1, "U persisted");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "C persisted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 1, "R persisted");
    assert_eq!(tree.ids_by_role("assistant").len(), 1, "A persisted");
}

#[tokio::test]
async fn tool_side_effects_and_result_commit_atomically() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;

    {
        let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;
        let body = serde_json::json!({
            "conversation_id": conv_id,
            "message": mock::app_create(),
            "model_id": "mock-chat-v1",
            "tools": ["create_application"],
        });
        let lines = post_run_stream(&client, &format!("{base_url}/"), &body).await;
        assert!(
            lines.iter().any(|l| l.get("type").is_none()),
            "the run completed (a final line is present): {lines:?}"
        );

        let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
        let r = tree.ids_by_role("tool_result").len();
        assert_eq!(r, 1, "R is committed");

        let app_ids: Vec<String> = sqlx::query_scalar!(
            "SELECT application_id FROM conversation_applications WHERE conversation_id = ?",
            &conv_id
        )
        .fetch_all(&pool)
        .await
        .expect("query the conversation's linked applications");
        assert_eq!(app_ids.len(), 1, "exactly one application is linked: {app_ids:?}");
        let company: String = sqlx::query_scalar!("SELECT company FROM applications WHERE id = ?", &app_ids[0])
            .fetch_one(&pool)
            .await
            .expect("the linked application row exists");
        assert_eq!(company, "Mock Co", "the created application's company is 'Mock Co'");
    }

    // NEGATIVE: stop the generation during its round-0 LLM window (the
    // `[MOCK_HANG]` 3s), before the round-0 LLM returns a tool_use — unit 2
    // (the application side effect + its R node, one tx) never runs. Do NOT
    // assert on C: its committed state races the exact stop point.
    {
        let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;
        let body = serde_json::json!({
            "conversation_id": conv_id,
            "message": format!("{} {}", mock::hang(), mock::app_create()),
            "model_id": "mock-chat-v1",
            "tools": ["create_application"],
        });
        let resp = client
            .post(format!("{base_url}/"))
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .expect("the chat request succeeds");
        asserts::status(resp.status(), StatusCode::OK);
        drop(resp);

        let (status, text) =
            post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/stop"), &serde_json::json!({}))
                .await;
        asserts::status(status, StatusCode::OK);
        assert!(text.contains("stopped"), "the stop names the outcome: {text}");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let (gstatus, gen) = get_parsed(&client, &format!("{base_url}/generations")).await;
            asserts::status(gstatus, StatusCode::OK);
            if gen == serde_json::json!({ "generations": [] }) {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "the generation never cleared after the stop");
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }

        let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
        let r = tree.ids_by_role("tool_result").len();
        assert_eq!(r, 0, "R is NOT committed — the run was stopped before unit 2");
        let app_ids: Vec<String> = sqlx::query_scalar!(
            "SELECT application_id FROM conversation_applications WHERE conversation_id = ?",
            &conv_id
        )
        .fetch_all(&pool)
        .await
        .expect("query the conversation's linked applications");
        assert_eq!(app_ids.len(), 0, "no application is committed — the run was killed before unit 2");
    }
}
