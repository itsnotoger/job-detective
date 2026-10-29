//! Plan 0123 Inc 4 (Option B) — the backend-owned provisional node.
//!
//! A branch run persists its not-yet-answered node at RUN START, flagged
//! `provisional` (the head slot itself on a quiet run, the staleness notice on
//! a stale one). The run's `persist_head` PROMOTES the row when it lands; a
//! stopped or errored run that never promoted it is ROLLED BACK (the row is
//! deleted and the branch point's stored bvcv re-packed). These tests pin the
//! public wire + DB contract through HTTP, using the `[MOCK_HANG]` seam as the
//! mid-flight window — no DSL hacks, no shortcuts, no fallbacks:
//!
//! - `branch_status_line_carries_the_provisional_node_and_promotes_on_completion`:
//!   a quiet branch's `status`/`started` line carries the provisional node
//!   (full identity: id, `provisional: true`, role, variant, parent, run_id);
//!   the id is the FINAL head id (the quiet-branch id-match), and the run's
//!   completion PROMOTES the row — the relayed head A and the view-GET both
//!   report `provisional: false`.
//! - `branch_provisional_node_rolls_back_on_stop`: a stop landing in the
//!   branch's mid-flight LLM window rolls the provisional node back — the row
//!   is deleted, the branch point's stored bvcv clamps to the max surviving
//!   child, and the net node count is unchanged (the provisional never
//!   promoted, so it leaves no residue).
//! - `fork_rejects_a_selected_path_through_a_provisional_node`: a fork whose
//!   selected path — the mid-flight bvcv, which the branch re-pointed to the
//!   provisional node's variant — passes through the provisional node is a 400
//!   (the escape hatch: wait for the run to complete or stop it); forking
//!   would clone a half-run into the new conversation.
//! - `continue_rejects_a_provisional_head_run`: a continue targeting the
//!   provisional node's run (its `run_id`) is a 400 (the same escape hatch);
//!   continuing would advance a half-run.
//!
//! The wire contract these pin (the frontend's adopt-by-id path, plan 0123
//! Inc 4): the `status` line's `node` is the FULL persisted row (the load
//! shape), so the frontend retires every client-side heuristic (the
//! `placeholder-` mint, the max-variant scan, the parent/variant handoff) in
//! favour of adopting the server-allocated node by id.

use reqwest::{Client, Response, StatusCode};
use sqlx::sqlite::SqlitePool;

use crate::testkit::{
    check_backend, get_backend_url, get_db_pool, get_parsed, post_json_status, post_run_stream, ConvGuard,
};

/// Pre-create a conversation (Mode A) with a fresh UUID and the mock chat
/// model, returning its id. Every test pre-creates its own conversation so the
/// id is known for cleanup even when a generation is stopped mid-flight (a
/// stopped generation has no final line to read the id from).
async fn pre_create_conversation(pool: &SqlitePool) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        r#"INSERT INTO conversations (id, title, model_id) VALUES (?, ?, 'mock-chat-v1')"#,
        &id,
        "provisional_node"
    )
    .execute(pool)
    .await
    .expect("pre-create the conversation");
    id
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

/// The (sole) U node id of a single-turn conversation — the branch point of a
/// quiet U→A branch.
async fn get_u_id(pool: &SqlitePool, conv_id: &str) -> String {
    sqlx::query_scalar!("SELECT id FROM conversation_messages WHERE conversation_id = ? AND role = 'user'", conv_id)
        .fetch_one(pool)
        .await
        .expect("the conversation's single U node exists")
}

/// Read the next complete NDJSON line from a streaming response, buffering
/// partial chunks. Returns `None` at end of stream (the channel closed — the
/// generation's task exited, which also implies its registry entry is removed).
async fn next_line(resp: &mut Response, buf: &mut Vec<u8>) -> Option<serde_json::Value> {
    loop {
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let line_bytes: Vec<u8> = buf.drain(..=pos).collect();
            let line = String::from_utf8(line_bytes).expect("an NDJSON line is valid UTF-8");
            let line = line.trim_end_matches('\r').to_string();
            if line.is_empty() {
                continue;
            }
            return Some(serde_json::from_str(&line).expect("an NDJSON line is valid JSON"));
        }
        let chunk = resp.chunk().await.expect("failed to read an NDJSON chunk");
        let Some(bytes) = chunk else {
            // End of stream: flush any final unterminated line, else None.
            if buf.is_empty() {
                return None;
            }
            let line = String::from_utf8(std::mem::take(buf)).expect("a trailing NDJSON line is valid UTF-8");
            let line = line.trim_end_matches('\r').to_string();
            if line.is_empty() {
                return None;
            }
            return Some(serde_json::from_str(&line).expect("a trailing NDJSON line is valid JSON"));
        };
        buf.extend_from_slice(&bytes);
    }
}

/// The mid-flight state of a quiet branch whose provisional node is persisted
/// but not yet promoted (the branch's `[MOCK_HANG]` LLM window): the
/// provisional node's FINAL identity (id, run_id, variant) and the in-flight
/// branch handle (for cleanup).
struct MidFlightBranch {
    /// The provisional node's id (the FINAL head id, the quiet-branch id-match).
    node_id: String,
    /// The U node's id (the branch point).
    u_id: String,
    /// The provisional node's run_id (the branch run's id, `r_<head id>`).
    run_id: String,
    /// The provisional node's variant under the U (2 for a first branch).
    variant: i64,
    /// The in-flight branch handle (read the terminal `stopped` line on cleanup).
    resp: Response,
    /// The NDJSON read buffer (continues after the status line).
    buf: Vec<u8>,
}

/// Chat a `[MOCK_HANG]` U (it completes to a single A), then branch it (the
/// branch re-runs the `[MOCK_HANG]` U, so its LLM call hangs 3s). Reading the
/// branch's `status`/`started` line places the test deterministically
/// mid-flight — the provisional node is ALREADY persisted at run start (the
/// persist precedes the status line) but not yet promoted (the LLM is in its
/// 3s window), so the op guards see it.
async fn start_mid_flight_branch(client: &Client, pool: &SqlitePool, conv_id: &str, base_url: &str) -> MidFlightBranch {
    let chat_lines = post_run_stream(
        client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": "[MOCK_HANG]",
            "model_id": "mock-chat-v1",
        }),
    )
    .await;
    let chat_final = chat_lines.iter().find(|l| l.get("type").is_none()).expect("the chat completes with a final line");
    let head_id = chat_final["assistant_message_id"].as_str().expect("the head A id").to_string();
    let u_id = get_u_id(pool, conv_id).await;

    let branch_body = serde_json::json!({
        "run_id": format!("r_{head_id}"),
        "branch_viewed_child_variant": chat_final["branch_viewed_child_variant"],
    });
    let mut resp = client
        .post(format!("{base_url}/conversations/{conv_id}/branch"))
        .header("content-type", "application/json")
        .body(branch_body.to_string())
        .send()
        .await
        .expect("the branch request succeeds");
    assert_eq!(resp.status(), StatusCode::OK, "the branch is 200");
    let mut buf: Vec<u8> = Vec::new();

    // Reading the status line places the test mid-flight (the persist precedes
    // the status line, which precedes the LLM call's 3s window).
    let status_line = next_line(&mut resp, &mut buf).await.expect("the branch relays its status line");
    assert_eq!(status_line["type"], "status", "line 0 is the status line: {status_line}");
    assert_eq!(status_line["stage"], "started", "line 0 is the started stage: {status_line}");
    assert_eq!(status_line["node"]["provisional"], true, "the provisional node is flagged: {status_line}");

    MidFlightBranch {
        node_id: status_line["node"]["id"].as_str().expect("the provisional node's id: {status_line}").to_string(),
        u_id,
        run_id: status_line["node"]["run_id"]
            .as_str()
            .expect("the provisional node's run_id: {status_line}")
            .to_string(),
        variant: status_line["node"]["variant"].as_i64().expect("the provisional node's variant: {status_line}"),
        resp,
        buf,
    }
}

/// Stop the mid-flight branch and consume its terminal `stopped` line. The run
/// task's Stopped arm rolls the provisional node back (deletes it + clamps the
/// branch point's bvcv) BEFORE the `stopped` line, so a post-stop sync sees the
/// rolled-back tree; the task exit also removes the registry entry, so the
/// ConvGuard cleanup cannot race a still-running generation.
async fn stop_mid_flight_branch(client: &Client, base_url: &str, conv_id: &str, mf: &mut MidFlightBranch) {
    let (status, text) =
        post_json_status(client, &format!("{base_url}/conversations/{conv_id}/stop"), &serde_json::json!({})).await;
    assert_eq!(status, StatusCode::OK, "stop mid-flight succeeds: {text}");
    let stopped_line = next_line(&mut mf.resp, &mut mf.buf).await.expect("the stopped line is relayed");
    assert_eq!(stopped_line["type"], "stopped", "the terminal line is `stopped`: {stopped_line}");
}

/// A quiet branch's `status`/`started` line carries the provisional node — the
/// full persisted row (the load shape) with the FINAL identity — and the run's
/// completion PROMOTES it: the relayed head A (the same id, the quiet-branch
/// id-match) and the view-GET both report `provisional: false`.
#[tokio::test]
async fn branch_status_line_carries_the_provisional_node_and_promotes_on_completion() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = ConvGuard::new();
    guard.track(&conv_id);

    // A quiet U→A chat ("hello", no hang): U (variant 0) + head A (variant 1).
    // The final line carries the head A id and the post-chat bvcv { U_id: 1 }.
    let chat_lines = post_run_stream(
        &client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": "hello",
            "model_id": "mock-chat-v1",
        }),
    )
    .await;
    let chat_final = chat_lines
        .iter()
        .find(|l| l.get("type").is_none())
        .expect("the chat completes with a final line: {chat_lines:?}");
    let head_id =
        chat_final["assistant_message_id"].as_str().expect("the chat final line carries the head A id: {chat_final}");
    let run_id = format!("r_{head_id}");
    let u_id = get_u_id(&pool, &conv_id).await;

    // Branch the run (a QUIET branch: the U message is "hello", no staleness).
    // The branch re-runs the run; its provisional node is persisted at run
    // start and carried on the status/started line. The branch body uses the
    // chat's authoritative post-chat bvcv (an empty {} is a navigation
    // mismatch — the branch validates the navigation state).
    let branch_body = serde_json::json!({
        "run_id": run_id,
        "branch_viewed_child_variant": chat_final["branch_viewed_child_variant"],
    });
    let branch_lines =
        post_run_stream(&client, &format!("{base_url}/conversations/{conv_id}/branch"), &branch_body).await;
    assert_eq!(branch_lines.len(), 3, "exactly 3 lines (status, head A + final): {branch_lines:?}");

    // Line 0: the status/started line (seq 1) carries the provisional node —
    // the FULL persisted row (the load shape), with the FINAL identity.
    let status_line = &branch_lines[0];
    assert_eq!(status_line["type"], "status", "line 0 is the status line: {status_line}");
    assert_eq!(status_line["stage"], "started", "line 0 is the started stage: {status_line}");
    assert_eq!(status_line["seq"], 1, "the status line is seq 1: {status_line}");
    let node = &status_line["node"];
    assert!(node.is_object(), "the status line carries the provisional node: {status_line}");
    let node_id = node["id"].as_str().expect("the provisional node's id: {node}");
    assert_eq!(node["provisional"], true, "the provisional node is flagged: {node}");
    assert_eq!(node["role"], "assistant", "a quiet branch's provisional node is the head slot (assistant): {node}");
    assert_eq!(node["parent_message_id"], u_id, "the provisional node hangs off the U (the branch point): {node}");
    assert_eq!(node["variant"], 2, "the provisional node is the next variant under the U (2): {node}");
    // The provisional node carries the NEW branch run's run_id — a FRESH id
    // (`r_` + its own id, the pre-generated head id), NOT the branched run's id
    // (`run_id` above is the run being branched; the branch mints a new run).
    // Quiet-branch id-match: the provisional node id IS that head id.
    assert_eq!(
        node["run_id"],
        format!("r_{node_id}"),
        "the provisional node carries the new branch run's run_id (r_<its own id>): {node}"
    );

    // Line 1: the promoted head A (seq 2) — the SAME id as the provisional node
    // (the quiet-branch id-match: provisional id == final head id), and its
    // flag is CLEARED (promotion).
    let head_line = &branch_lines[1];
    assert_eq!(head_line["type"], "message", "line 1 is a relayed message line: {head_line}");
    assert_eq!(head_line["message"]["role"], "assistant", "line 1 is the head A: {head_line}");
    assert_eq!(head_line["seq"], 2, "the head A is seq 2: {head_line}");
    assert_eq!(
        head_line["message"]["id"], node["id"],
        "the id-match: the promoted head's id == the provisional node's id: {head_line} vs {node}"
    );
    assert_eq!(
        head_line["message"]["provisional"], false,
        "promotion clears the provisional flag on the relayed head: {head_line}"
    );

    // Line 2: the type-less final (seq 3) — the BranchResponse.
    let branch_final = &branch_lines[2];
    assert!(branch_final.get("type").is_none(), "line 2 is the final (type-less) line: {branch_final}");
    assert_eq!(branch_final["seq"], 3, "the final line is seq 3: {branch_final}");
    assert_eq!(
        branch_final["variant"], 2,
        "the branch final line carries the new branch's variant (2): {branch_final}"
    );
    assert_eq!(
        branch_final["assistant_message_id"], node["id"],
        "the branch head id == the provisional node's id: {branch_final} vs {node}"
    );

    // The node is PROMOTED in the DB (the flag is cleared): the frontend's
    // view-GET sees provisional=false on the head.
    let (status, view) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    assert_eq!(status, StatusCode::OK, "the view-GET succeeds after the branch completes: {view}");
    let head_node = view["messages"]
        .as_array()
        .expect("the view carries the messages: {view}")
        .iter()
        .find(|m| m["id"] == node["id"])
        .expect("the head node is in the view: {view}");
    assert_eq!(head_node["provisional"], false, "the head is promoted (provisional=false) in the view: {head_node}");
    assert_eq!(head_node["variant"], 2, "the head is variant 2 in the view: {head_node}");
}

/// A stop landing in the branch's mid-flight LLM window rolls the provisional
/// node back: the row is DELETED, the branch point's (the U's) stored bvcv
/// clamps to the max surviving child (the chat head A at variant 1), and the
/// net node count is unchanged — a provisional that never promoted leaves no
/// residue.
#[tokio::test]
async fn branch_provisional_node_rolls_back_on_stop() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = ConvGuard::new();
    guard.track(&conv_id);

    // A chat [MOCK_HANG] completes to a single A after its 3s LLM window. The
    // final line carries the head A id and the post-chat bvcv { U_id: 1 }.
    let chat_lines = post_run_stream(
        &client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": "[MOCK_HANG]",
            "model_id": "mock-chat-v1",
        }),
    )
    .await;
    let chat_final = chat_lines
        .iter()
        .find(|l| l.get("type").is_none())
        .expect("the chat completes with a final line: {chat_lines:?}");
    let head_id =
        chat_final["assistant_message_id"].as_str().expect("the chat final line carries the head A id: {chat_final}");
    let run_id = format!("r_{head_id}");
    let u_id = get_u_id(&pool, &conv_id).await;

    // Branch the run (re-runs the [MOCK_HANG] U, so the branch's LLM call hangs
    // 3s — the mid-flight window). The branch's provisional node is persisted
    // at run start and carried on the status/started line.
    let branch_body = serde_json::json!({
        "run_id": run_id,
        "branch_viewed_child_variant": chat_final["branch_viewed_child_variant"],
    });
    let mut branch = client
        .post(format!("{base_url}/conversations/{conv_id}/branch"))
        .header("content-type", "application/json")
        .body(branch_body.to_string())
        .send()
        .await
        .expect("the branch request succeeds");
    assert_eq!(branch.status(), StatusCode::OK, "the branch is 200");
    let mut buf: Vec<u8> = Vec::new();

    // Line 0: the status/started line (seq 1) carries the provisional node.
    // Reading it places the test deterministically mid-flight (the [MOCK_HANG]
    // LLM window), with the provisional node ALREADY persisted at run start
    // (the persist precedes the spawn, which precedes the status line).
    let status_line = next_line(&mut branch, &mut buf).await.expect("the branch relays its status line");
    assert_eq!(status_line["type"], "status", "line 0 is the status line: {status_line}");
    assert_eq!(status_line["stage"], "started", "line 0 is the started stage: {status_line}");
    assert_eq!(status_line["seq"], 1, "the status line is seq 1: {status_line}");
    let node_id = status_line["node"]["id"]
        .as_str()
        .expect("the status line carries the provisional node's id: {status_line}")
        .to_string();
    assert_eq!(status_line["node"]["provisional"], true, "the provisional node is flagged: {status_line}");

    // The provisional node is in the DB (persisted at run start).
    let provisional_count: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ? AND provisional = 1", &node_id)
            .fetch_one(&pool)
            .await
            .expect("the provisional count query runs");
    assert_eq!(provisional_count, 1, "the provisional node is persisted mid-flight: {node_id}");

    // Stop the in-flight branch: the run task's Stopped arm rolls back the
    // provisional node (deletes it + clamps the branch point's bvcv) BEFORE
    // the terminal `stopped` line — so a post-terminal sync sees the rolled-back
    // tree (deterministic ordering).
    let (status, text) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/stop"), &serde_json::json!({})).await;
    assert_eq!(status, StatusCode::OK, "stop mid-flight succeeds: {text}");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&text).expect("the stop response is JSON"),
        serde_json::json!({ "status": "stopped", "conversation_id": conv_id }),
        "the stop response confirms the stop: {text}"
    );

    // The terminal `stopped` line is emitted, then the stream ends (the channel
    // closes on task exit — the guard dropped, the registry entry removed).
    let stopped_line = next_line(&mut branch, &mut buf).await.expect("the stopped line is relayed");
    assert_eq!(stopped_line["type"], "stopped", "the terminal line is `stopped`: {stopped_line}");
    assert!(
        next_line(&mut branch, &mut buf).await.is_none(),
        "the stream ends after the stopped line (the channel closed on task exit)"
    );

    // The rollback DELETED the provisional node (it never promoted).
    let remaining: i64 = sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ?", &node_id)
        .fetch_one(&pool)
        .await
        .expect("the remaining-count query runs");
    assert_eq!(remaining, 0, "the provisional node is deleted after the rollback: {node_id}");

    // The branch point's (the U's) stored bvcv is CLAMPED to the max surviving
    // child: at run start it was re-pointed to the provisional's variant (2);
    // the rollback re-packs it to the max survivor (the chat head A at 1).
    let u_bvcv: i64 =
        sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?", &u_id)
            .fetch_one(&pool)
            .await
            .expect("the U's bvcv query runs");
    assert_eq!(u_bvcv, 1, "the U's stored bvcv clamps to the max survivor (1) after the rollback: {u_bvcv}");

    // The net node count is UNCHANGED by the stopped branch (the rollback
    // deletes the provisional): U (v0) + the chat head A (v1) = 2 nodes.
    assert_eq!(count_nodes(&pool, &conv_id, "user", "text").await, 1, "U is committed");
    assert_eq!(
        count_nodes(&pool, &conv_id, "assistant", "text").await,
        1,
        "only the chat head A is committed (the provisional was rolled back)"
    );
    assert_eq!(count_nodes(&pool, &conv_id, "synthetic", "text").await, 0, "no synthetic row (a quiet branch)");
    assert_eq!(count_nodes(&pool, &conv_id, "tool_use", "tool_use").await, 0, "no tool node is committed");
    assert_eq!(count_nodes(&pool, &conv_id, "tool_result", "tool_result").await, 0, "no result node is committed");
}

/// A fork whose selected path passes through a provisional node is a 400 (the
/// escape hatch: wait for the run to complete or stop it). The branch
/// re-pointed the U's stored bvcv to the provisional node's variant (2), so the
/// mid-flight navigation state `{ U_id: 2 }` selects the provisional node —
/// forking it would clone a half-run into the new conversation. The op guard
/// scans the selected path (a provisional node is always a leaf, so a path
/// scan is a complete test) and rejects, naming the offending node.
#[tokio::test]
async fn fork_rejects_a_selected_path_through_a_provisional_node() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = ConvGuard::new();
    guard.track(&conv_id);

    // Mid-flight: the provisional node (variant 2 under the U) is persisted but
    // not yet promoted (the branch's LLM is in its [MOCK_HANG] 3s window).
    let mut mf = start_mid_flight_branch(&client, &pool, &conv_id, &base_url).await;

    // Fork with the mid-flight navigation state (bvcv { U_id: variant }, which
    // selects the provisional node). The forking point is the U (the branch
    // point), which is on the selected path.
    let mut bvcv = serde_json::Map::new();
    bvcv.insert(mf.u_id.clone(), serde_json::Value::from(mf.variant));
    let fork_body = serde_json::json!({
        "forking_point_id": mf.u_id,
        "branch_viewed_child_variant": bvcv,
    });
    let resp = client
        .post(format!("{base_url}/conversations/{conv_id}/fork"))
        .header("content-type", "application/json")
        .body(fork_body.to_string())
        .send()
        .await
        .expect("the fork request is sent");
    let status = resp.status();
    let body: serde_json::Value = resp.json().await.expect("the fork response is JSON");
    assert_eq!(status, StatusCode::BAD_REQUEST, "a fork of a provisional path is a 400: {body}");
    let error = body["error"].as_str().unwrap_or("");
    assert!(error.contains("provisional"), "the fork error names the provisional node: {body}");
    assert!(error.contains(&mf.node_id), "the fork error names the offending node's id: {body}");

    // The 400 is non-mutating: the provisional node is still in the DB (the op
    // guard rejects without deleting it — the run is still in-flight).
    let still_there: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ? AND provisional = 1", &mf.node_id)
            .fetch_one(&pool)
            .await
            .expect("the provisional count query runs");
    assert_eq!(still_there, 1, "the 400 is non-mutating (the provisional node persists): {0}", mf.node_id);

    // Cleanup: stop the in-flight branch (rolls the provisional node back).
    stop_mid_flight_branch(&client, &base_url, &conv_id, &mut mf).await;
}

/// A continue targeting the provisional node's run is a 400 (the escape hatch:
/// wait for the run to complete or stop it). The provisional node IS the
/// branch's run head (the quiet-branch id-match: node id == head id, so its
/// `run_id` is `r_<node id>`); continuing it would advance a half-run. The op
/// guard fires on the head PK lookup — before any bvcv validation — so a valid
/// navigation state is not required for the 400.
#[tokio::test]
async fn continue_rejects_a_provisional_head_run() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = ConvGuard::new();
    guard.track(&conv_id);

    // Mid-flight: the provisional node (the branch's run head) is persisted but
    // not yet promoted (the branch's LLM is in its [MOCK_HANG] 3s window).
    let mut mf = start_mid_flight_branch(&client, &pool, &conv_id, &base_url).await;

    // Continue the provisional node's run (its run_id, read off the status
    // line). The head PK lookup finds the provisional row and the op guard
    // rejects before any bvcv validation (a valid state is included to mirror
    // the frontend, but is not load-bearing for the 400).
    let mut bvcv = serde_json::Map::new();
    bvcv.insert(mf.u_id.clone(), serde_json::Value::from(mf.variant));
    let continue_body = serde_json::json!({
        "run_id": mf.run_id,
        "branch_viewed_child_variant": bvcv,
    });
    let resp = client
        .post(format!("{base_url}/conversations/{conv_id}/continue"))
        .header("content-type", "application/json")
        .body(continue_body.to_string())
        .send()
        .await
        .expect("the continue request is sent");
    let status = resp.status();
    let body: serde_json::Value = resp.json().await.expect("the continue response is JSON");
    assert_eq!(status, StatusCode::BAD_REQUEST, "a continue of a provisional head is a 400: {body}");
    let error = body["error"].as_str().unwrap_or("");
    assert!(error.contains("provisional"), "the continue error names the provisional node: {body}");
    assert!(error.contains(&mf.node_id), "the continue error names the offending head's id: {body}");

    // The 400 is non-mutating: the provisional node is still in the DB (the run
    // is still in-flight).
    let still_there: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ? AND provisional = 1", &mf.node_id)
            .fetch_one(&pool)
            .await
            .expect("the provisional count query runs");
    assert_eq!(still_there, 1, "the 400 is non-mutating (the provisional node persists): {0}", mf.node_id);

    // Cleanup: stop the in-flight branch (rolls the provisional node back).
    stop_mid_flight_branch(&client, &base_url, &conv_id, &mut mf).await;
}
