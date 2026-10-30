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
    check_backend, get_backend_url, get_db_pool, get_parsed, post_json_status, post_run_stream, put_json_status,
    ConvGuard,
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

/// Plan 0125 Inc 2 — the WIRE CONTRACT the frontend's attach-path fix relies on:
/// the quiet-branch provisional→promoted SAME-ID in-place UPDATE. A GET snapshot
/// taken DURING the first LLM round (the provisional is committed but NOT yet
/// promoted — the 0125 reload window) carries the provisional node in the head
/// slot (an EMPTY assistant row, provisional flag set), and the post-promotion
/// `message` line for the head RE-COMMITS the SAME id with the FINAL (promoted)
/// content and the provisional flag CLEARED. The relayed line therefore re-commits
/// an already-known id with the newer form — exactly the shape the frontend's
/// `seq > seqWatermark`-only application (plan 0125) depends on.
///
/// Determinism: `[MOCK_HANG]` (via `start_mid_flight_branch`) widens the first
/// round to a 3s LLM window, and reading the branch's status line places the test
/// deterministically mid-flight (the provisional persist precedes the status line,
/// which precedes the LLM call's 3s window). A GET landing in that window is
/// therefore GUARANTEED to snapshot [provisional committed, promotion not yet
/// committed] — no timing race. The promotion commit, and the relay of the head
/// line, happen only after the 3s window (relay-after-commit, plan 0125 Q1).
#[tokio::test]
async fn mid_generation_get_carries_the_provisional_head_and_promotion_recommits_the_same_id() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = ConvGuard::new();
    guard.track(&conv_id);

    // Mid-flight: a QUIET branch whose provisional node (the head slot, an empty
    // assistant row) is persisted but NOT yet promoted (the branch's [MOCK_HANG]
    // LLM is in its 3s window). Reading the status line placed the test here
    // deterministically (the persist precedes the status line, which precedes the
    // LLM call's 3s window).
    let mut mf = start_mid_flight_branch(&client, &pool, &conv_id, &base_url).await;

    // (a) A GET snapshot taken DURING the first round (provisional committed,
    //     NOT yet promoted) carries the provisional node in the head slot: an
    //     EMPTY assistant row with the provisional flag set, matching the status
    //     line's identity. The generation is still active (the snapshot is a true
    //     mid-generation reload — the 0125 window), not an idle conv.
    let (status, view) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    assert_eq!(status, StatusCode::OK, "the mid-flight view-GET succeeds: {view}");
    assert!(
        view["active_generation_seq"].is_u64(),
        "the mid-flight snapshot reports an ACTIVE generation (the 0125 reload window), not idle: {view}"
    );
    let provisional = view["messages"]
        .as_array()
        .expect("the view carries the messages: {view}")
        .iter()
        .find(|m| m["id"].as_str() == Some(mf.node_id.as_str()))
        .unwrap_or_else(|| panic!("the mid-flight snapshot carries the provisional node: {view}"));
    assert_eq!(
        provisional["role"].as_str(),
        Some("assistant"),
        "the provisional node is the head slot (assistant) in the snapshot: {provisional}"
    );
    assert_eq!(
        provisional["provisional"], true,
        "the provisional node is FLAGGED in the mid-flight snapshot: {provisional}"
    );
    assert!(
        provisional["content"].as_array().is_some_and(|a| a.is_empty()),
        "the provisional node is EMPTY (no final content yet) in the snapshot: {provisional}"
    );
    // The snapshot's provisional node matches the status line's identity (the GET
    // and the status line agree on the head slot's identity: parent, variant, run).
    assert_eq!(
        provisional["parent_message_id"].as_str(),
        Some(mf.u_id.as_str()),
        "the provisional node hangs off the U (the branch point) in the snapshot: {provisional}"
    );
    assert_eq!(
        provisional["variant"].as_i64(),
        Some(mf.variant),
        "the provisional node is the head-slot variant in the snapshot: {provisional}"
    );
    assert_eq!(
        provisional["run_id"].as_str(),
        Some(mf.run_id.as_str()),
        "the provisional node carries the branch run's run_id in the snapshot: {provisional}"
    );

    // (b) The post-promotion `message` line for the head RE-COMMITS the SAME id
    //     (the quiet-branch id-match) with the FINAL (promoted) content and the
    //     provisional flag CLEARED. The relay happens only AFTER the promotion
    //     commit (relay-after-commit, plan 0125 Q1), so the line carries the
    //     NEWER form of the already-known id.
    let head_line = next_line(&mut mf.resp, &mut mf.buf).await.expect("the promoted head is relayed");
    assert_eq!(head_line["type"].as_str(), Some("message"), "the head is a relayed message line: {head_line}");
    assert_eq!(
        head_line["message"]["id"].as_str(),
        Some(mf.node_id.as_str()),
        "the WIRE CONTRACT: the promoted head's id == the provisional node's id (the same-id in-place update): {head_line} vs {node_id}",
        node_id = mf.node_id
    );
    assert_eq!(
        head_line["message"]["provisional"], false,
        "promotion CLEARS the provisional flag on the relayed head: {head_line}"
    );
    assert_eq!(head_line["message"]["role"].as_str(), Some("assistant"), "the promoted head is assistant: {head_line}");
    assert!(
        head_line["message"]["content"].as_array().is_some_and(|a| !a.is_empty()),
        "the relayed head carries the FINAL (non-empty) content, not the empty provisional: {head_line}"
    );

    // The final (type-less) line completes the branch, carrying the SAME head id
    // (== the provisional node's id).
    let final_line = next_line(&mut mf.resp, &mut mf.buf).await.expect("the final BranchResponse is relayed");
    assert!(final_line.get("type").is_none(), "the final line is type-less: {final_line}");
    assert_eq!(
        final_line["assistant_message_id"].as_str(),
        Some(mf.node_id.as_str()),
        "the final line carries the head id (== the provisional node's id): {final_line} vs {node_id}",
        node_id = mf.node_id
    );
    assert!(next_line(&mut mf.resp, &mut mf.buf).await.is_none(), "the stream ends after the final line");

    // DB consistency: the promoted head (the SAME id) is committed with the FINAL
    // content and the flag CLEARED — the relayed line matches the DB.
    let (status, view) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    assert_eq!(status, StatusCode::OK, "the post-completion view-GET succeeds: {view}");
    let head_node = view["messages"]
        .as_array()
        .expect("the view carries the messages: {view}")
        .iter()
        .find(|m| m["id"].as_str() == Some(mf.node_id.as_str()))
        .expect("the head node is in the view: {view}");
    assert_eq!(head_node["provisional"], false, "the head is promoted (provisional=false) in the DB: {head_node}");
    assert!(
        head_node["content"].as_array().is_some_and(|a| !a.is_empty()),
        "the head carries the FINAL content in the DB: {head_node}"
    );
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

/// Plan 0123 Inc 6 (X7): a stop landing in the branch's mid-flight LLM window,
/// while the user still views the SOURCE sibling (the non-max child viewed
/// before branching), re-packs the branch point's stored bvcv to the SOURCE —
/// NOT the max surviving sibling. The provisional node's `source_variant` (the
/// payload bvcv at the branch point at run start) is the re-pack target.
///
/// Setup: U → A_1 (v1) → (branch) → A_2 (v2). The branch point U then has two
/// children (A_1 v1, A_2 v2); the max survivor is A_2 (v2). The user navigates
/// to A_1 (the non-max sibling, client bvcv `{ U: 1 }`) and branches the run
/// `r_<A_1>` AGAIN — the branch persists a provisional node A_3 (v3) with
/// `source_variant = 1` (the payload bvcv[U] at run start — the user was
/// viewing A_1) and re-points the U's stored bvcv to 3. Stopping the branch
/// rolls back A_3 and re-packs the U's stored bvcv to `source_variant` (1) —
/// NOT the max survivor (2). Pre-fix this would land on 2 (the max-surviving
/// clamp), so the final assertion discriminates.
#[tokio::test]
async fn rollback_repacks_to_the_source_not_the_max_survivor() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = ConvGuard::new();
    guard.track(&conv_id);

    // 1. Chat [MOCK_HANG] → U (v0) + A_1 (v1). The final line carries the head
    //    A_1 id and the post-chat bvcv `{ U: 1 }`.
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
    let head_id = chat_final["assistant_message_id"].as_str().expect("the head A_1 id: {chat_final}").to_string();
    let run_id = format!("r_{head_id}");
    let u_id = get_u_id(&pool, &conv_id).await;

    // 2. Branch the run `r_<A_1>` (a FULL branch — it completes). The branch
    //    re-runs the [MOCK_HANG] U (hangs 3s; post_run_stream waits for
    //    completion) and creates A_2 (v2), a sibling of A_1. After this, the U
    //    has two children (A_1 v1, A_2 v2) and the stored bvcv[U] is re-pointed
    //    to the new head (2). The max survivor is now A_2 (v2).
    let branch1_body = serde_json::json!({
        "run_id": run_id,
        "branch_viewed_child_variant": chat_final["branch_viewed_child_variant"],
    });
    let branch1_lines =
        post_run_stream(&client, &format!("{base_url}/conversations/{conv_id}/branch"), &branch1_body).await;
    let branch1_final = branch1_lines
        .iter()
        .find(|l| l.get("type").is_none())
        .expect("the first branch completes with a final line: {branch1_lines:?}");
    let a2_id = branch1_final["assistant_message_id"].as_str().expect("the head A_2 id: {branch1_final}").to_string();
    assert_ne!(a2_id, head_id, "the first branch created a NEW head (A_2), distinct from A_1: {a2_id} vs {head_id}");

    // After the first branch the U's stored bvcv is re-pointed to its new head
    // (A_2, variant 2) — the max survivor.
    let u_bvcv_after_branch1: i64 =
        sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?", &u_id)
            .fetch_one(&pool)
            .await
            .expect("the U's bvcv query runs");
    assert_eq!(
        u_bvcv_after_branch1, 2,
        "after the first branch the U's stored bvcv is 2 (A_2, the max survivor): {u_bvcv_after_branch1}"
    );

    // 3. The user navigates to A_1 (the non-max sibling) — client bvcv
    //    `{ U: 1 }` — and branches the run `r_<A_1>` AGAIN. This branch goes
    //    MID-FLIGHT (the [MOCK_HANG] window): it persists a provisional node
    //    A_3 (v3) with `source_variant = 1` (the payload bvcv[U] at run start —
    //    the user was viewing A_1) and re-points the U's stored bvcv to 3.
    let branch2_body = serde_json::json!({
        "run_id": run_id,
        "branch_viewed_child_variant": serde_json::json!({ u_id.clone(): 1 }),
    });
    let mut branch2 = client
        .post(format!("{base_url}/conversations/{conv_id}/branch"))
        .header("content-type", "application/json")
        .body(branch2_body.to_string())
        .send()
        .await
        .expect("the second branch request succeeds");
    assert_eq!(branch2.status(), StatusCode::OK, "the second branch is 200");
    let mut buf: Vec<u8> = Vec::new();
    let status_line = next_line(&mut branch2, &mut buf).await.expect("the second branch relays its status line");
    assert_eq!(status_line["type"], "status", "line 0 is the status line: {status_line}");
    assert_eq!(status_line["stage"], "started", "line 0 is the started stage: {status_line}");
    let provisional_id =
        status_line["node"]["id"].as_str().expect("the provisional node's id: {status_line}").to_string();
    let provisional_variant =
        status_line["node"]["variant"].as_i64().expect("the provisional node's variant: {status_line}");
    assert_eq!(provisional_variant, 3, "the second branch's provisional node is the next variant (3): {status_line}");

    // The provisional node is persisted with `source_variant = 1` (the payload
    // bvcv[U] at run start — the user was viewing A_1, the non-max sibling).
    let source_variant: Option<i64> =
        sqlx::query_scalar!("SELECT source_variant FROM conversation_messages WHERE id = ?", &provisional_id)
            .fetch_one(&pool)
            .await
            .expect("the source_variant query runs");
    assert_eq!(
        source_variant,
        Some(1),
        "the provisional node's source_variant is 1 (the source sibling A_1, not the max survivor A_2): {source_variant:?}"
    );

    // Mid-flight, the U's stored bvcv is re-pointed to the provisional's
    // variant (3) at run start.
    let u_bvcv_mid: i64 =
        sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?", &u_id)
            .fetch_one(&pool)
            .await
            .expect("the U's bvcv query runs");
    assert_eq!(
        u_bvcv_mid, 3,
        "mid-flight the U's stored bvcv is re-pointed to the provisional's variant (3): {u_bvcv_mid}"
    );

    // 4. Stop the in-flight branch: the rollback deletes A_3 and re-packs the
    //    U's stored bvcv to `source_variant` (1) — NOT the max survivor
    //    (A_2, v2).
    let (status, text) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/stop"), &serde_json::json!({})).await;
    assert_eq!(status, StatusCode::OK, "stop mid-flight succeeds: {text}");
    let stopped_line = next_line(&mut branch2, &mut buf).await.expect("the stopped line is relayed");
    assert_eq!(stopped_line["type"], "stopped", "the terminal line is `stopped`: {stopped_line}");
    assert!(
        next_line(&mut branch2, &mut buf).await.is_none(),
        "the stream ends after the stopped line (the channel closed on task exit)"
    );

    // The rollback DELETED the provisional node.
    let remaining: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ?", &provisional_id)
            .fetch_one(&pool)
            .await
            .expect("the remaining-count query runs");
    assert_eq!(remaining, 0, "the provisional node is deleted after the rollback: {provisional_id}");

    // The U's stored bvcv is re-packed to the SOURCE (1, A_1) — NOT the max
    // survivor (2, A_2). This is the discriminating assertion: a max-surviving
    // clamp would land on 2.
    let u_bvcv_final: i64 =
        sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?", &u_id)
            .fetch_one(&pool)
            .await
            .expect("the U's bvcv query runs");
    assert_eq!(
        u_bvcv_final, 1,
        "the U's stored bvcv re-packs to the source (1, A_1), not the max survivor (2, A_2): {u_bvcv_final}"
    );

    // The net node count: U (v0) + A_1 (v1) + A_2 (v2). The provisional (v3)
    // was rolled back and left no residue.
    assert_eq!(count_nodes(&pool, &conv_id, "user", "text").await, 1, "U is committed");
    assert_eq!(
        count_nodes(&pool, &conv_id, "assistant", "text").await,
        2,
        "A_1 and A_2 are committed (the provisional A_3 was rolled back)"
    );
}

/// Plan 0123 Inc 6 (edit guard): editing a provisional node is a 400 — the
/// node has no final content yet (it is the in-flight branch run's run-start
/// placeholder), and editing it would corrupt the run's promotion (which
/// overwrites the row in place). Consistent with the branch/fork/continue
/// op-guards: the 400 fires mid-flight (a provisional node only exists while a
/// generation is active) and names the offending node. The rejected edit is
/// non-mutating — the row is untouched (still present, still flagged
/// provisional, content unchanged).
#[tokio::test]
async fn edit_rejects_a_provisional_node_mid_flight() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = ConvGuard::new();
    guard.track(&conv_id);

    // Mid-flight: the provisional node (variant 2 under the U) is persisted
    // but not yet promoted (the branch's [MOCK_HANG] LLM window).
    let mut mf = start_mid_flight_branch(&client, &pool, &conv_id, &base_url).await;

    // Edit the provisional node → 400 (the edit guard). The target is the
    // provisional node (mf.node_id); the bvcv `{ U: mf.variant }` selects it
    // (PathCheck::TargetViewed) — but the guard fires before the bvcv
    // validation, so the 400 is returned regardless.
    let edit_content = "an edit of the provisional node";
    let (status, text) = put_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/messages/{}", mf.node_id),
        &serde_json::json!({
            "content": edit_content,
            "branch_viewed_child_variant": serde_json::json!({ mf.u_id.clone(): mf.variant }),
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "editing a provisional node is a 400: {text}");
    assert!(text.contains(&mf.node_id), "the 400 names the offending node: {text}");
    assert!(text.contains("provisional"), "the 400 names the provisional reason: {text}");

    // The rejected edit is NON-MUTATING: the provisional row is untouched
    // (still present, still flagged provisional, content unchanged).
    let row = sqlx::query!("SELECT content, provisional FROM conversation_messages WHERE id = ?", mf.node_id)
        .fetch_optional(&pool)
        .await
        .expect("the row query runs")
        .expect("the provisional row is still present (the edit was rejected)");
    assert!(row.provisional, "the provisional flag is still set (the edit was rejected)");
    assert!(!row.content.contains(edit_content), "the content is unchanged (the edit was rejected): {}", row.content);

    // Cleanup: stop the in-flight branch (rolls the provisional node back).
    stop_mid_flight_branch(&client, &base_url, &conv_id, &mut mf).await;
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

/// A STALE branch's `status`/`started` line carries the BRANCH-FLOW NOTICE (the
/// STALE provisional shape) — and, under plan 0123 Inc 5 (S7), the notice's
/// `run_id` is SELF-REFERENCING (`r_<its own id>`), not the not-yet-born
/// head's run id. The uniform invariant: a provisional node's `run_id` always
/// names an EXISTING row — itself. The final (post-promotion) data is
/// byte-identical to the pre-S7 shape (the head's row and the re-pointed
/// notice's row are the same); S7 changes only the provisional window's value.
#[tokio::test]
async fn branch_status_line_carries_the_stale_provisional_notice_with_self_run_id() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = ConvGuard::new();
    guard.track(&conv_id);

    // Mid-flight: the provisional node is the BRANCH-FLOW NOTICE (the STALE
    // shape), persisted at run start and carried on the status/started line.
    let mut mf = start_mid_flight_stale_branch(&client, &pool, &conv_id, &base_url).await;

    // The S7 invariant: the provisional notice's run_id is SELF-REFERENCING
    // (r_<its own id>), not a not-yet-born head's run id. (The quiet shape's
    // provisional head ALSO satisfies this — r_<own id> == r_<head id> there,
    // because the provisional node IS the head.)
    assert_eq!(
        mf.run_id,
        format!("r_{}", mf.node_id),
        "the provisional notice's run_id is SELF-REFERENCING (r_<own id>, plan 0123 Inc 5 S7), not a not-yet-born head: {run_id} vs {node_id}",
        run_id = mf.run_id,
        node_id = mf.node_id
    );

    // The STALE provisional node is the BRANCH-FLOW NOTICE (role synthetic),
    // hanging off the U (the branch point) at the next dense variant (2) —
    // distinct from the quiet shape (where the provisional node is the head,
    // role assistant, directly under the U).
    let role: String = sqlx::query_scalar!("SELECT role FROM conversation_messages WHERE id = ?", &mf.node_id)
        .fetch_one(&pool)
        .await
        .expect("the provisional notice exists mid-flight");
    assert_eq!(
        role, "synthetic",
        "the STALE provisional node is the branch-flow NOTICE (synthetic), not the head (assistant): {role}"
    );
    let parent: Option<String> =
        sqlx::query_scalar!("SELECT parent_message_id FROM conversation_messages WHERE id = ?", &mf.node_id)
            .fetch_one(&pool)
            .await
            .expect("the provisional notice exists mid-flight");
    assert_eq!(
        parent.as_deref(),
        Some(mf.u_id.as_str()),
        "the provisional notice hangs off the U (the branch point): {parent:?}"
    );
    assert_eq!(
        mf.variant,
        2,
        "the provisional notice is the next variant under the U (2): {variant}",
        variant = mf.variant
    );

    // The notice is provisional (flag set) mid-flight.
    let provisional_count: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ? AND provisional = 1", &mf.node_id)
            .fetch_one(&pool)
            .await
            .expect("the provisional count query runs");
    assert_eq!(provisional_count, 1, "the provisional notice is flagged mid-flight: {node_id}", node_id = mf.node_id);

    // Cleanup: stop the in-flight branch (rolls the provisional notice back).
    stop_mid_flight_branch(&client, &base_url, &conv_id, &mut mf).await;
}

/// A STALE branch's COMPLETION: the run's `persist_head` (STALE promotion arm,
/// same transaction) clears the provisional NOTICE's flag, RE-POINTS its
/// `run_id` from `r_<own id>` (the S7 self-referencing value) to `r_<head id>`,
/// and INSERTS the head under the notice at variant 1. The final shape is the
/// canonical STALE shape (byte-identical to pre-S7):
///
///   U (v0) → A_old (v1), notice (v2, run_id r_<head id>, provisional 0)
///   notice → A_new (v1, run_id r_<head id>).
///
/// The relayed lines (after the already-read status line): the re-pointed
/// notice (seq 2), the head (seq 3), the type-less final (seq 4) — 4 lines
/// total (the STALE relay carries the notice as a separate line, unlike the
/// quiet 3-line relay).
#[tokio::test]
async fn branch_promotes_the_stale_notice_repointing_run_id_and_inserting_the_head() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = ConvGuard::new();
    guard.track(&conv_id);

    // Mid-flight: the provisional NOTICE (the STALE shape), run_id SELF
    // (r_<own id>).
    let mut mf = start_mid_flight_stale_branch(&client, &pool, &conv_id, &base_url).await;
    assert_eq!(
        mf.run_id,
        format!("r_{}", mf.node_id),
        "mid-flight the notice's run_id is SELF-REFERENCING: {run_id} vs {node_id}",
        run_id = mf.run_id,
        node_id = mf.node_id
    );

    // Let the branch complete (the [MOCK_HANG] LLM window ends). The STALE
    // promotion arm (same tx) re-points the notice's run_id to r_<head id> and
    // inserts the head under the notice at variant 1. The relayed lines (after
    // the already-read status line): the re-pointed notice, the head, the
    // type-less final.
    let notice_line = next_line(&mut mf.resp, &mut mf.buf).await.expect("the re-pointed notice is relayed");
    assert_eq!(notice_line["type"], "message", "the promoted notice is a relayed message line: {notice_line}");
    assert_eq!(
        notice_line["message"]["id"],
        mf.node_id,
        "the relayed notice is the provisional notice: {notice_line} vs {node_id}",
        node_id = mf.node_id
    );
    assert_eq!(
        notice_line["message"]["provisional"], false,
        "promotion clears the notice's provisional flag: {notice_line}"
    );
    assert_eq!(notice_line["message"]["role"], "synthetic", "the promoted notice is still synthetic: {notice_line}");

    let head_line = next_line(&mut mf.resp, &mut mf.buf).await.expect("the head is relayed");
    assert_eq!(head_line["type"], "message", "the head is a relayed message line: {head_line}");
    assert_eq!(head_line["message"]["role"], "assistant", "the head is an assistant node: {head_line}");
    let head_id = head_line["message"]["id"].as_str().expect("the head's id: {head_line}").to_string();
    assert_eq!(
        head_line["message"]["parent_message_id"],
        mf.node_id,
        "the head hangs off the notice: {head_line} vs {node_id}",
        node_id = mf.node_id
    );
    assert_eq!(head_line["message"]["variant"], 1, "the head is variant 1 under the notice: {head_line}");
    assert_eq!(head_line["message"]["provisional"], false, "the head is not provisional: {head_line}");

    let final_line = next_line(&mut mf.resp, &mut mf.buf).await.expect("the final BranchResponse is relayed");
    assert!(final_line.get("type").is_none(), "the final line is type-less: {final_line}");
    assert_eq!(
        final_line["assistant_message_id"], head_id,
        "the final line carries the head id: {final_line} vs {head_id}"
    );
    assert!(next_line(&mut mf.resp, &mut mf.buf).await.is_none(), "the stream ends after the final line");

    // The canonical STALE shape (byte-identical to pre-S7):
    //   notice: run_id RE-POINTED to r_<head id> (was r_<own id>), provisional
    //     cleared, still under the U at variant 2, still synthetic.
    let notice_run_id: Option<String> =
        sqlx::query_scalar!("SELECT run_id FROM conversation_messages WHERE id = ?", &mf.node_id)
            .fetch_one(&pool)
            .await
            .expect("the notice exists after promotion");
    assert_eq!(
        notice_run_id.as_deref(),
        Some(format!("r_{head_id}").as_str()),
        "the notice's run_id is RE-POINTED to r_<head id> (was SELF r_<own id>): {run_id:?} vs expected r_{head_id}",
        run_id = notice_run_id
    );
    let notice_variant: i64 =
        sqlx::query_scalar!("SELECT variant FROM conversation_messages WHERE id = ?", &mf.node_id)
            .fetch_one(&pool)
            .await
            .expect("the notice exists after promotion");
    assert_eq!(notice_variant, 2, "the notice is variant 2 under the U: {notice_variant}");
    let notice_parent: Option<String> =
        sqlx::query_scalar!("SELECT parent_message_id FROM conversation_messages WHERE id = ?", &mf.node_id)
            .fetch_one(&pool)
            .await
            .expect("the notice exists after promotion");
    assert_eq!(notice_parent.as_deref(), Some(mf.u_id.as_str()), "the notice still hangs off the U: {notice_parent:?}");
    let notice_role: String = sqlx::query_scalar!("SELECT role FROM conversation_messages WHERE id = ?", &mf.node_id)
        .fetch_one(&pool)
        .await
        .expect("the notice exists after promotion");
    assert_eq!(notice_role, "synthetic", "the notice is still synthetic: {notice_role}");
    let notice_provisional: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ? AND provisional = 1", &mf.node_id)
            .fetch_one(&pool)
            .await
            .expect("the notice's provisional count query runs");
    assert_eq!(
        notice_provisional,
        0,
        "the notice's provisional flag is cleared after promotion: {node_id}",
        node_id = mf.node_id
    );

    // The head is a FRESH node under the notice at variant 1, sharing the
    // re-pointed run id (both are members of the new run r_<head id>).
    let head_run_id: Option<String> =
        sqlx::query_scalar!("SELECT run_id FROM conversation_messages WHERE id = ?", &head_id)
            .fetch_one(&pool)
            .await
            .expect("the head exists after promotion");
    assert_eq!(
        head_run_id.as_deref(),
        Some(format!("r_{head_id}").as_str()),
        "the head's run_id is r_<head id>: {head_run_id:?} vs expected r_{head_id}"
    );
    let head_variant: i64 = sqlx::query_scalar!("SELECT variant FROM conversation_messages WHERE id = ?", &head_id)
        .fetch_one(&pool)
        .await
        .expect("the head exists after promotion");
    assert_eq!(head_variant, 1, "the head is variant 1 under the notice: {head_variant}");
    let head_parent: Option<String> =
        sqlx::query_scalar!("SELECT parent_message_id FROM conversation_messages WHERE id = ?", &head_id)
            .fetch_one(&pool)
            .await
            .expect("the head exists after promotion");
    assert_eq!(
        head_parent.as_deref(),
        Some(mf.node_id.as_str()),
        "the head hangs off the notice: {head_parent:?} vs {node_id}",
        node_id = mf.node_id
    );
    let head_role: String = sqlx::query_scalar!("SELECT role FROM conversation_messages WHERE id = ?", &head_id)
        .fetch_one(&pool)
        .await
        .expect("the head exists after promotion");
    assert_eq!(head_role, "assistant", "the head is assistant: {head_role}");
    let head_provisional: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ? AND provisional = 1", &head_id)
            .fetch_one(&pool)
            .await
            .expect("the head's provisional count query runs");
    assert_eq!(head_provisional, 0, "the head is not provisional: {head_id}");

    // The U's stored bvcv is re-pointed to the notice's variant (2) — the new
    // branch's topmost child (the notice), so the view follows the new branch.
    let u_bvcv: i64 =
        sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?", &mf.u_id)
            .fetch_one(&pool)
            .await
            .expect("the U's bvcv query runs");
    assert_eq!(u_bvcv, 2, "the U's stored bvcv points at the notice (variant 2) after the branch: {u_bvcv}");
}

/// A stop landing in a STALE branch's mid-flight LLM window rolls the
/// provisional NOTICE back: the single row is DELETED (the head was never
/// inserted — it is a separate row, born only at promotion), the branch
/// point's (the U's) stored bvcv clamps to the max surviving child (the chat
/// head A at variant 1), and the net node count is unchanged — a provisional
/// that never promoted leaves no residue (the one-row rollback).
#[tokio::test]
async fn branch_rolls_back_the_stale_provisional_notice_on_stop() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = ConvGuard::new();
    guard.track(&conv_id);

    // Mid-flight: the provisional NOTICE (the STALE shape) is persisted but not
    // yet promoted (the branch's LLM is in its [MOCK_HANG] 3s window).
    let mut mf = start_mid_flight_stale_branch(&client, &pool, &conv_id, &base_url).await;

    // The provisional notice is the ONLY provisional row in the conversation
    // (the STALE shape persists just the notice at run start; the head is a
    // separate row, not yet inserted).
    let provisional_count: i64 = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM conversation_messages WHERE conversation_id = ? AND provisional = 1",
        conv_id
    )
    .fetch_one(&pool)
    .await
    .expect("the provisional count query runs");
    assert_eq!(
        provisional_count, 1,
        "the STALE shape persists exactly one provisional row (the notice) at run start: {conv_id}"
    );

    // Stop the in-flight branch: the run task's Stopped arm rolls the
    // provisional NOTICE back (deletes the single row + re-packs the U's bvcv)
    // BEFORE the terminal `stopped` line.
    stop_mid_flight_branch(&client, &base_url, &conv_id, &mut mf).await;

    // The rollback DELETED the single provisional notice row (it never
    // promoted; the head was never inserted).
    let remaining: i64 = sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ?", &mf.node_id)
        .fetch_one(&pool)
        .await
        .expect("the remaining-count query runs");
    assert_eq!(remaining, 0, "the provisional notice is deleted after the rollback: {node_id}", node_id = mf.node_id);

    // The branch point's (the U's) stored bvcv is CLAMPED to the max surviving
    // child: at run start it was re-pointed to the notice's variant (2); the
    // rollback re-packs it to the max survivor (the chat head A at 1).
    let u_bvcv: i64 =
        sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?", &mf.u_id)
            .fetch_one(&pool)
            .await
            .expect("the U's bvcv query runs");
    assert_eq!(u_bvcv, 1, "the U's stored bvcv clamps to the max survivor (1) after the rollback: {u_bvcv}");

    // The net node count is UNCHANGED by the stopped stale branch (the rollback
    // deletes the notice; the head was never inserted): U (v0) + the chat head
    // A (v1) = 2 nodes. No synthetic row (the notice was rolled back).
    assert_eq!(count_nodes(&pool, &conv_id, "user", "text").await, 1, "U is committed");
    assert_eq!(
        count_nodes(&pool, &conv_id, "assistant", "text").await,
        1,
        "only the chat head A is committed (the notice was rolled back, the head was never inserted)"
    );
    assert_eq!(
        count_nodes(&pool, &conv_id, "synthetic", "text").await,
        0,
        "no synthetic row (the provisional notice was rolled back)"
    );
}
