//! Plan 0099 inc 1 — the NDJSON run response + per-unit persistence (D8).
//!
//! A chat run (`POST /`) returns an NDJSON stream (`application/x-ndjson`):
//! each line is a relayed run node (`{"type":"message","message":{…}}`)
//! emitted as the node is persisted and committed, and the FINAL line is the
//! full, type-less, byte-equivalent `ChatResponse` (the D2 retained
//! completion — its absence of a `type` field is the completion marker).
//!
//! Nodes are persisted and committed per D8 atomicity unit, so a client that
//! disconnects mid-run leaves the already-committed units in the DB and the
//! in-flight unit rolls back. These three tests pin that contract through the
//! PUBLIC API (HTTP + the DB), using pre-existing mock seams only:
//!
//! - `interrupted_run_keeps_intermediates`: a run dropped after the U node
//!   leaves U and C committed (unit 0 + unit 1) and halts at the post-C unit
//!   boundary — so the tool round's unit 2 (tool execution + R node + side
//!   effects) never runs, and there is no final A.
//! - `completing_run_final_line_is_full_response`: a completing run's final
//!   line is the full `ChatResponse` (the D2 retained completion), and the
//!   intermediate message lines are relayed in order and match `new_messages`.
//! - `tool_side_effects_and_result_commit_atomically`: a completing tool run
//!   commits the application side effect AND its R node together (one tx, D8
//!   unit 2); a run killed before the first unit boundary commits neither.
//!
//! Plan 0099 inc 2 — the `continue` endpoint (O6 / D4 / D5 / D6) is covered by
//! the `continue_endpoint` child module.
//!
//! Plan 0099 inc 3 (part 1) — the D7 op-legality for chat / branch / fork /
//! delete against the new D4 leaf states (the `continue` column is inc 2) is
//! covered by the `op_legality` child module.
//!
//! Plan 0099 inc 7 (point 1b) — the chat flow's continuation pause (a
//! `[MOCK_CONTINUATION]` chat stops at a resumable C-leaf instead of executing
//! the continuation tool) is covered by the `chat_continuation` child module.
//!
//! Plan 0048 inc 3a — the `ask_calibration` embedded continuation tool (the
//! `[MOCK_ASK_CALIBRATION]` seam driving the PRODUCTION tool: the chat-flow
//! pause, the record-on-answer `continue` (D3/D10, including skips), the
//! generalized validation, edit ops under the pause, the chat gate, D4
//! durability, and the `records_calibration` keying) is covered by the
//! `ask_calibration` child module.

mod ask_calibration;
mod chat_continuation;
mod continue_endpoint;
mod notice_on_resume;
mod op_legality;
mod truncation;

use reqwest::Client;
use sqlx::sqlite::SqlitePool;

use crate::testkit::{
    check_backend, get_backend_url, get_db_pool, post_run_abort_immediately, post_run_abort_on_line, post_run_stream,
};

/// Pre-create a conversation (Mode A) with a fresh UUID and the mock chat
/// model, returning its id. Every test pre-creates its own conversation so the
/// id is known for cleanup even when the run is aborted (an aborted run has no
/// final line to read the id from). For an EXISTING conversation the backend
/// uses the conversation's stored `model_id` (not the request's), so it is set
/// to the mock chat model here.
async fn pre_create_conversation(pool: &SqlitePool) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        r#"INSERT INTO conversations (id, title, model_id) VALUES (?, ?, 'mock-chat-v1')"#,
        &id,
        "run_continuation"
    )
    .execute(pool)
    .await
    .expect("pre-create the conversation");
    id
}

/// Delete the conversation, its messages, and any application it is linked to
/// (via the `conversation_applications` m2m). Robust to a partial run: it
/// deletes whatever exists, leaving no orphans.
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

/// Count the run nodes of a given (role, content_type) in the conversation.
/// The two-axis discriminators (plan 0050): U = user/text, C = tool_use/
/// tool_use, R = tool_result/tool_result, A = assistant/text.
async fn count_nodes(pool: &SqlitePool, conv_id: &str, role: &str, content_type: &str) -> i64 {
    sqlx::query_scalar!(
        "SELECT COUNT(*) FROM conversation_messages WHERE conversation_id = ? AND role = ? AND content_type = ?",
        conv_id,
        role,
        content_type
    )
    .fetch_one(pool)
    .await
    .expect("count the run nodes")
}

/// (a) An interrupted run keeps its committed intermediates: a run dropped
/// after the U node leaves U and C committed (units 0 and 1) and halts at the
/// post-C unit boundary — so the tool round's unit 2 (tool execution + R node
/// + side effects) never runs, and the run loop never commits the next node
/// (A in this mock scenario; a further C in a multi-round run).
///
/// The drop point is after the U line (the first relayed message). The
/// `[MOCK_HANG]` 3s window is what makes the drop point deterministic: there
/// is NO yield between the server relaying U and the round-0 top check, so the
/// client has not even received U when that check runs (not yet disconnected).
/// The 3s `call_llm` sleep is the FIRST yield, and it is during that sleep that
/// hyper writes U, the client reads U and drops, and the FIN is detected. The
/// round-0 LLM call then returns a ToolUse, `persist_head` commits C (unit 1),
/// and the post-C check (`is_disconnected`) fires — so the run halts BEFORE
/// unit 2 (the tool execution + R node). Result: U and C committed; R and A
/// absent. This is the C-leaf — the largest committed leaf reachable by a
/// mid-run drop (a drop late enough to let R commit necessarily also lets A
/// commit, because the post-R check runs before the client can read R).
#[tokio::test]
async fn interrupted_run_keeps_intermediates() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;

    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "[MOCK_HANG] [MOCK_NATIVE_TOOL]",
        "model_id": "mock-chat-v1",
        "tools": ["puzzle"],
    });

    // Drop the connection right after the U node: the predicate matches the
    // first relayed message line (U, role "user"); the helper reads it, then
    // drops the response (aborting the connection).
    let lines = post_run_abort_on_line(&client, &format!("{base_url}/"), &body, |line| {
        line["type"] == "message" && line["message"]["role"] == "user"
    })
    .await;

    assert_eq!(lines.len(), 1, "the client read exactly the U line before dropping: {lines:?}");
    assert_eq!(lines[0]["message"]["role"], "user", "the dropped-after line is U: {lines:?}");

    // The server needs its first LLM round's 3s [MOCK_HANG] window to commit C
    // (unit 1) and reach the post-C disconnect check that halts the run. C is
    // the last committed unit, so poll for it (rather than a fixed sleep); once
    // C lands the run has already halted (unit 2 never runs), so the state is
    // settled.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if count_nodes(&pool, &conv_id, "tool_use", "tool_use").await == 1 {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "the round-0 C node was never committed after the drop");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    let u = count_nodes(&pool, &conv_id, "user", "text").await;
    let c = count_nodes(&pool, &conv_id, "tool_use", "tool_use").await;
    let r = count_nodes(&pool, &conv_id, "tool_result", "tool_result").await;
    let a = count_nodes(&pool, &conv_id, "assistant", "text").await;
    assert_eq!(u, 1, "U (unit 0) is committed");
    assert_eq!(c, 1, "C (unit 1, the tool_use node) is committed");
    assert_eq!(r, 0, "R is NOT committed — the run halted at the post-C boundary, before unit 2 ran the tool");
    assert_eq!(a, 0, "A (the final text node) is NOT created — the run halted at the disconnect");

    cleanup_conversation_and_apps(&pool, &conv_id).await;
}

/// (b) A completing run's final line is the full `ChatResponse` — the D2
/// retained completion — and the intermediate message lines are relayed in
/// order, byte-equivalent to `new_messages`.
#[tokio::test]
async fn completing_run_final_line_is_full_response() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;

    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "[MOCK_NATIVE_TOOL]",
        "model_id": "mock-chat-v1",
        "tools": ["puzzle"],
    });

    let lines = post_run_stream(&client, &format!("{base_url}/"), &body).await;

    // Exactly 5 lines: 4 relayed message lines (U, C, R, A) + 1 final (type-less) line.
    assert_eq!(lines.len(), 5, "exactly 5 lines (U, C, R, A + final): {lines:?}");
    for line in &lines[0..4] {
        assert_eq!(line["type"], "message", "lines 0-3 are relayed message lines: {lines:?}");
    }
    assert!(lines[4].get("type").is_none(), "line 4 is the final (type-less) line: {lines:?}");

    // The relayed nodes arrive in order: U (user), C (tool_use), R (tool_result), A (assistant).
    assert_eq!(lines[0]["message"]["role"], "user", "line 0 is U: {lines:?}");
    assert_eq!(lines[1]["message"]["role"], "tool_use", "line 1 is C: {lines:?}");
    assert_eq!(lines[2]["message"]["role"], "tool_result", "line 2 is R: {lines:?}");
    assert_eq!(lines[3]["message"]["role"], "assistant", "line 3 is A: {lines:?}");

    // The final line carries the full ChatResponse top-level shape.
    let final_line = &lines[4];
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

    // new_messages is the full chain U, C, R, A (4 nodes), in order — and each
    // relayed message line is byte-equivalent to its new_messages entry.
    let new_messages = final_line["new_messages"].as_array().expect("new_messages is an array: {final_line}");
    assert_eq!(new_messages.len(), 4, "new_messages has 4 nodes (U, C, R, A): {final_line}");
    assert_eq!(new_messages[0]["role"], "user", "new_messages[0] is U");
    assert_eq!(new_messages[1]["role"], "tool_use", "new_messages[1] is C");
    assert_eq!(new_messages[2]["role"], "tool_result", "new_messages[2] is R");
    assert_eq!(new_messages[3]["role"], "assistant", "new_messages[3] is A");
    for (i, line) in lines[0..4].iter().enumerate() {
        assert_eq!(line["message"], new_messages[i], "relay line {i} is byte-equivalent to new_messages[{i}]");
    }

    // O7-enrich: the relayed / new_messages rows carry the FULL persisted row
    // (the load shape) — placement fields present and correct for the U→C→R→A
    // chain of a chat run off a fresh (empty) conversation.
    let u_id = &new_messages[0]["id"];
    let c_id = &new_messages[1]["id"];
    let r_id = &new_messages[2]["id"];

    // U (root of the tree, no run): parent NULL, run_id NULL, variant 0.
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

    // C (the run head): parent is U, run_id is 'r_' || its own id, variant 1.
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

    // R (run-internal): parent is C, same run_id, variant 0.
    assert_eq!(new_messages[2]["parent_message_id"], *c_id, "R's parent is C: {new_messages:?}");
    assert_eq!(new_messages[2]["run_id"], new_messages[1]["run_id"], "R shares the run's run_id: {new_messages:?}");
    assert_eq!(new_messages[2]["variant"], serde_json::json!(0), "R (run-internal) is variant 0: {new_messages:?}");

    // A (run-internal, terminal): parent is R, same run_id, variant 0.
    assert_eq!(new_messages[3]["parent_message_id"], *r_id, "A's parent is R: {new_messages:?}");
    assert_eq!(new_messages[3]["run_id"], new_messages[1]["run_id"], "A shares the run's run_id: {new_messages:?}");
    assert_eq!(new_messages[3]["variant"], serde_json::json!(0), "A (run-internal) is variant 0: {new_messages:?}");

    // The relayed lines carry the same placement fields (byte-equivalence
    // already proves this, but assert explicitly for clarity).
    for (i, line) in lines[0..4].iter().enumerate() {
        assert_eq!(
            line["message"]["parent_message_id"], new_messages[i]["parent_message_id"],
            "relay line {i} parent_message_id matches new_messages"
        );
        assert_eq!(line["message"]["run_id"], new_messages[i]["run_id"], "relay line {i} run_id matches new_messages");
        assert_eq!(
            line["message"]["variant"], new_messages[i]["variant"],
            "relay line {i} variant matches new_messages"
        );
    }

    // The persisted chain matches too (the DB is the source of truth).
    assert_eq!(count_nodes(&pool, &conv_id, "user", "text").await, 1, "U persisted");
    assert_eq!(count_nodes(&pool, &conv_id, "tool_use", "tool_use").await, 1, "C persisted");
    assert_eq!(count_nodes(&pool, &conv_id, "tool_result", "tool_result").await, 1, "R persisted");
    assert_eq!(count_nodes(&pool, &conv_id, "assistant", "text").await, 1, "A persisted");

    cleanup_conversation_and_apps(&pool, &conv_id).await;
}

/// (c) Tool side effects and their R node land in ONE transaction (D8 unit 2).
///
/// Positive: a completing `create_application` run commits the application
/// row AND its R node together. Negative: a run killed before the first unit
/// boundary commits NEITHER the application nor its R node — the in-flight
/// unit-2 transaction rolls back.
#[tokio::test]
async fn tool_side_effects_and_result_commit_atomically() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;

    // POSITIVE: the run completes; the application side effect and its R node
    // are both committed (they are one tx, so both land together).
    {
        let conv_id = pre_create_conversation(&pool).await;
        let body = serde_json::json!({
            "conversation_id": conv_id,
            "message": "[MOCK_APP_CREATE:]",
            "model_id": "mock-chat-v1",
            "tools": ["create_application"],
        });
        let lines = post_run_stream(&client, &format!("{base_url}/"), &body).await;
        assert!(
            lines.iter().any(|l| l.get("type").is_none()),
            "the run completed (a final line is present): {lines:?}"
        );

        let r = count_nodes(&pool, &conv_id, "tool_result", "tool_result").await;
        assert_eq!(r, 1, "R is committed");

        // The application side effect is committed and linked to this
        // conversation (the mock's fixed company is "Mock Co").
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

        cleanup_conversation_and_apps(&pool, &conv_id).await;
    }

    // NEGATIVE: drop the connection immediately (before the first LLM round's
    // unit boundary). The server detects the disconnect before unit 2 runs, so
    // the application side effect and its R node are never committed (the
    // in-flight unit-2 transaction never starts — or rolls back). Per the spec,
    // do NOT assert on C (its committed state depends on the exact drop point).
    {
        let conv_id = pre_create_conversation(&pool).await;
        let body = serde_json::json!({
            "conversation_id": conv_id,
            "message": "[MOCK_HANG] [MOCK_APP_CREATE:]",
            "model_id": "mock-chat-v1",
            "tools": ["create_application"],
        });
        post_run_abort_immediately(&client, &format!("{base_url}/"), &body).await;

        // The run needs its first LLM round's 3s [MOCK_HANG] window to settle at
        // its disconnect-detection yield. Wait past it so a would-be unit-2
        // commit (if the drop were late) has had time to land — making a
        // spurious "absent" a real failure, not a timing artifact.
        tokio::time::sleep(std::time::Duration::from_secs(4)).await;

        let r = count_nodes(&pool, &conv_id, "tool_result", "tool_result").await;
        assert_eq!(r, 0, "R is NOT committed — the run was killed before unit 2");
        let app_ids: Vec<String> = sqlx::query_scalar!(
            "SELECT application_id FROM conversation_applications WHERE conversation_id = ?",
            &conv_id
        )
        .fetch_all(&pool)
        .await
        .expect("query the conversation's linked applications");
        assert_eq!(app_ids.len(), 0, "no application is committed — the run was killed before unit 2");

        cleanup_conversation_and_apps(&pool, &conv_id).await;
    }
}
