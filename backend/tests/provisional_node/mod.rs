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
//!
//! Layout: `lifecycle` (the quiet-branch status/promote/rollback contract),
//! `rejections` (the edit/fork/continue op-guards), and `stale_notice` (the
//! STALE provisional shape, plan 0123 Inc 5). The shared helpers live here,
//! in the module.

mod lifecycle;
mod rejections;
mod stale_notice;

// Re-exports so child modules' `use super::*` reliably sees these:
pub(crate) use crate::testkit::{
    check_backend, get_backend_url, get_db_pool, get_parsed, post_json_status, post_run_stream, put_json_status,
    ConvGuard,
};
pub(crate) use reqwest::{Client, Response, StatusCode};
use sqlx::sqlite::SqlitePool;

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
    /// The provisional node's run_id (S7: self-referencing during the window,
    /// `r_<its own id>` — in the quiet shape the provisional node IS the head
    /// (so `r_<own id>` == `r_<head id>`); in the stale shape it is the notice,
    /// whose run_id is re-pointed to `r_<head id>` only at promotion).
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

/// Chat a quiet "hello" U→A (no marker, so the chat is quiet), then EDIT the U
/// to carry the `[MOCK_HANG]` seam (the branch's 3s LLM window) AND a
/// `[MOCK_FORCE_STALENESS: …]` marker (the branch's staleness notice), then
/// branch the run. The branch's staleness scan (root→U) finds the marker and
/// produces a BRANCH-FLOW NOTICE (the STALE provisional shape — the provisional
/// node is the notice, not the head); the `[MOCK_HANG]` in the U (the first
/// user message in the branch's LLM input) makes the branch's LLM call hang
/// 3s. Reading the branch's `status`/`started` line places the test
/// deterministically mid-flight — the provisional NOTICE is ALREADY persisted
/// at run start (the persist precedes the status line) but not yet promoted.
///
/// The edit is a PUBLIC frontend operation (a user can edit any message's
/// content) — not a DSL hack — and is what makes the STALE shape reachable:
/// the chat itself is quiet (no marker), and only the branch's re-run of the
/// edited U carries the marker that fires the notice.
async fn start_mid_flight_stale_branch(
    client: &Client,
    pool: &SqlitePool,
    conv_id: &str,
    base_url: &str,
) -> MidFlightBranch {
    // 1. A quiet "hello" chat: U (variant 0) + head A (variant 1). No marker in
    //    the U, so the chat is quiet (no chat-flow notice). The final line
    //    carries the head A id and the post-chat bvcv { U_id: 1 }.
    let chat_lines = post_run_stream(
        client,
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
    let head_id = chat_final["assistant_message_id"]
        .as_str()
        .expect("the chat final line carries the head A id: {chat_final}")
        .to_string();
    let u_id = get_u_id(pool, conv_id).await;

    // 2. Edit the U to carry the `[MOCK_HANG]` seam AND a `[MOCK_FORCE_STALENESS: …]`
    //    marker. An edit changes only content (never structure), so the post-op
    //    dense map equals the pre-op one (the chat's post-chat bvcv, { U_id: 1 }).
    //    A uuid not in the `applications` table makes the branch's
    //    `decide_notices` emit a "removed" line → the notice fires (STALE shape).
    let force_uuid = uuid::Uuid::new_v4().to_string();
    let edit_body = serde_json::json!({
        "content": format!("[MOCK_HANG]\n[MOCK_FORCE_STALENESS: {force_uuid}]"),
        "branch_viewed_child_variant": chat_final["branch_viewed_child_variant"],
    });
    let edit_resp = client
        .put(format!("{base_url}/conversations/{conv_id}/messages/{u_id}"))
        .header("content-type", "application/json")
        .body(edit_body.to_string())
        .send()
        .await
        .expect("the edit request is sent");
    let edit_status = edit_resp.status();
    let edit_json: serde_json::Value = edit_resp.json().await.expect("the edit response is JSON");
    assert_eq!(edit_status, StatusCode::OK, "the edit is 200 (no active generation): {edit_json}");

    // 3. Branch the run (re-runs the edited U, so its LLM call hangs 3s — the
    //    mid-flight window). The branch's staleness scan finds the marker → a
    //    BRANCH-FLOW NOTICE (the STALE provisional shape). The provisional
    //    notice is persisted at run start and carried on the status/started line.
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
    assert_eq!(status_line["node"]["provisional"], true, "the provisional notice is flagged: {status_line}");

    MidFlightBranch {
        node_id: status_line["node"]["id"].as_str().expect("the provisional notice's id: {status_line}").to_string(),
        u_id,
        run_id: status_line["node"]["run_id"]
            .as_str()
            .expect("the provisional notice's run_id: {status_line}")
            .to_string(),
        variant: status_line["node"]["variant"].as_i64().expect("the provisional notice's variant: {status_line}"),
        resp,
        buf,
    }
}
