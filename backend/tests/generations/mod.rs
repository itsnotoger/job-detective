//! Plan 0111 Inc 4 — generation lifecycle: stop + reconnect (D5 / D6 / D7).
//!
//! A **generation** is the in-flight generating process behind one chat /
//! continue / branch request. While in flight it is registered (in-memory,
//! keyed by conversation id) and owns a cancellation token, a broadcast
//! channel (every relay line), and a replay ring. These tests pin the public
//! contract through HTTP + the DB, using the pre-existing `[MOCK_HANG]` seam
//! (a bounded 3s LLM sleep) as the mid-flight window — no DSL hacks, no
//! shortcuts, no fallbacks:
//!
//! - `generations_list_is_empty_when_idle`: `GET /generations` returns the
//!   empty list when no generation is in flight.
//! - `stop_unknown_conversation_is_404`: `POST /conversations/:id/stop` for an
//!   unknown conversation is a 404 (the conversation-scoped guard, D5).
//! - `stop_idle_conversation_is_409`: stop for a KNOWN but IDLE conversation
//!   is a 409 "no active generation" (a client-side race surfaced, not
//!   swallowed).
//! - `stream_idle_conversation_is_409`: `GET /conversations/:id/stream` for an
//!   idle conversation is a 409 (the client falls back to a plain sync).
//! - `stop_mid_flight_ends_the_generation_at_its_leaf`: a stop landing in the
//!   mid-flight LLM window aborts the in-flight round (nothing of it commits),
//!   emits the terminal `stopped` line, ends the stream at the current leaf,
//!   and clears the registry + the sync watermark.
//! - `attach_replays_the_ring_and_survives_the_original_client_drop`: an
//!   attach (reconnect) replays the ring's buffered lines then goes live, and
//!   the generation SURVIVES the original client's disconnect (D6: the old
//!   per-request mpsc is retired — a client drop no longer halts the run).
//! - `second_branch_while_generation_active_is_409`: a second generation for
//!   the same conversation (here via a second `branch` while the first branch
//!   is in flight) is a 409 Conflict from the registry (the public-API route
//!   to the double-spawn guard — a second `chat` is rejected earlier by the
//!   generation gate, because the mid-chat leaf is the U, not an assistant).
//!
//! Plan 0114 Inc 1 — the mid-run `status`/`started` signal (the D1 started
//! hint; the mock path emits it deterministically, the real path races it
//! against the dispatch):
//!
//! - `status_started_line_is_seqd_between_u_and_head`: a single-round chat's
//!   stream is U → status/started → head A → type-less final; the status line
//!   is seq'd and ordered strictly between the U's and the head A's seqs.
//! - `status_line_recurs_once_per_round_before_its_content`: a two-round tool
//!   run emits exactly ONE status line per LLM round, each before its round's
//!   content row (wire: U, st, C, R, st, A, final).
//! - `continue_path_emits_status_before_continued_head`: an answered
//!   `ask_calibration` continue emits its status line (seq 2) before the
//!   continued head A (seq 3) — the continue path owns a generation too.
//! - `attach_replays_the_status_line_with_zero_content`: a re-attached client
//!   receives the status line replayed from the ring, with the mid-flight
//!   watermark at exactly 2 (U + status — zero content lines beyond the U).
//! - `provider_error_still_terminates_with_error_after_started`: invariant
//!   (b) — when the provider fails after the started ping, the send-side
//!   error still surfaces: the stream ends with the `error` line (no final
//!   line), unswallowed and unreordered (wire: U, st, error).
//! - `status_line_creates_no_db_row`: the status line is a stream-only
//!   signal — a single-round chat with its status line leaves exactly two
//!   `conversation_messages` rows (U + A).

use reqwest::{Client, Response, StatusCode};
use sqlx::sqlite::SqlitePool;

use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_db_pool, get_json_status, get_parsed, post_json_status,
};

/// Pre-create a conversation (Mode A) with a fresh UUID and the mock chat
/// model, returning its id. Every test pre-creates its own conversation so the
/// id is known for cleanup even when a generation is stopped mid-flight (a
/// stopped generation has no final line to read the id from). For an EXISTING
/// conversation the backend uses the conversation's stored `model_id` (not the
/// request's), so it is set to the mock chat model here.
async fn pre_create_conversation(pool: &SqlitePool) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        r#"INSERT INTO conversations (id, title, model_id) VALUES (?, ?, 'mock-chat-v1')"#,
        &id,
        "generations"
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

/// Send a chat (`POST /`) with `[MOCK_HANG]` and return the streaming response
/// (the status confirmed 200). The `[MOCK_HANG]` seam blocks the LLM call for
/// a bounded 3s, so once the first relayed line (the U node) is read the
/// generation is guaranteed to be mid-flight (in the LLM window) — the stop /
/// attach window. The U node is committed + relayed (unit 0) BEFORE the LLM
/// call, so reading it places the test deterministically inside the window.
async fn send_hang_chat(client: &Client, base_url: &str, conv_id: &str) -> Response {
    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "[MOCK_HANG]",
        "model_id": "mock-chat-v1",
    });
    let resp = client
        .post(format!("{base_url}/"))
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .expect("POST {base_url} failed (transport error — is the backend running?)");
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        panic!("POST / failed with status {status}: body={text}");
    }
    resp
}

/// Read the next complete NDJSON line from a streaming response, buffering
/// partial chunks. Returns `None` at end of stream (the channel closed — the
/// generation's task exited, which also implies its registry entry is removed
/// and the broadcast Sender dropped).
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

/// `GET /generations` while the backend is idle (no in-flight generation)
/// returns the empty list — the sidebar's coarse status poll (D6/D7) carries
/// NO content, only the active conversation ids + their seq watermarks.
#[tokio::test]
async fn generations_list_is_empty_when_idle() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, value) = get_parsed(&client, &format!("{base_url}/generations")).await;
    assert_eq!(status, StatusCode::OK, "GET /generations is 200 when idle: {value}");
    assert_eq!(value, serde_json::json!({ "generations": [] }), "the idle list is exactly the empty list: {value}");
}

/// `POST /conversations/:id/stop` for an UNKNOWN conversation is a 404 (the
/// conversation-scoped guard, D5) — the error names the missing conversation
/// (never obfuscated).
#[tokio::test]
async fn stop_unknown_conversation_is_404() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, text) =
        post_json_status(&client, &format!("{base_url}/conversations/does-not-exist/stop"), &serde_json::json!({}))
            .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "stop for an unknown conversation is a 404: {text}");
    assert!(text.contains("Conversation not found"), "the 404 names the missing conversation: {text}");
}

/// `POST /conversations/:id/stop` for a KNOWN but IDLE conversation is a 409
/// "no active generation" (D5) — a client-side race (a stop with nothing to
/// stop) is surfaced, never swallowed as a success.
#[tokio::test]
async fn stop_idle_conversation_is_409() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    let (status, text) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/stop"), &serde_json::json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "stop for an idle conversation is a 409: {text}");
    assert!(text.contains("no active generation for conversation"), "the 409 names the idle state: {text}");
}

/// `GET /conversations/:id/stream` for an IDLE conversation is a 409 (D7) —
/// there is nothing to attach to; the client's fallback is a plain sync
/// (view-GET), which is a state, not a fake stream.
#[tokio::test]
async fn stream_idle_conversation_is_409() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    let (status, text) = get_json_status(&client, &format!("{base_url}/conversations/{conv_id}/stream")).await;
    assert_eq!(status, StatusCode::CONFLICT, "stream for an idle conversation is a 409: {text}");
    assert!(text.contains("no active generation for conversation"), "the 409 names the idle state: {text}");
}

/// A stop landing in the mid-flight LLM window (D5) aborts the in-flight
/// round: the partial LLM response is discarded, NOTHING of the aborted round
/// is committed (commits are post-unit), and the generation ends at its
/// current leaf (the U node — a resumable state). The terminal `stopped` line
/// is emitted on the stream before it ends (no silent endings), the registry
/// entry is cleared, and the sync (view-GET) watermark drops to null.
///
/// Sequence: chat `[MOCK_HANG]` → read the U line (seq 1) → read the
/// `status`/`started` line (seq 2; the mock dispatch is the started-hint
/// stand-in, so it is always published before the 3s sleep) → the sync
/// watermark is 2 (U + the status line are published) → stop → the stream's
/// next line is `stopped` (seq 3) → end of stream (the channel closes on
/// task exit) → the registry is empty and the watermark is null → the DB
/// leaf is the U node (no A).
#[tokio::test]
async fn stop_mid_flight_ends_the_generation_at_its_leaf() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    let mut resp = send_hang_chat(&client, &base_url, &conv_id).await;
    let mut buf: Vec<u8> = Vec::new();

    // Unit 0: the U node is committed + relayed (seq 1) BEFORE the LLM call.
    // Reading it places the test deterministically inside the 3s LLM window.
    let u_line = next_line(&mut resp, &mut buf).await.expect("the U line is relayed");
    assert_eq!(u_line["type"], "message", "line 1 is a relayed message line: {u_line}");
    assert_eq!(u_line["message"]["role"], "user", "line 1 is the U node: {u_line}");
    assert_eq!(u_line["seq"], 1, "the U node is seq 1: {u_line}");

    // The `status`/`started` line (seq 2, plan 0114): published before the
    // mock dispatch blocks, so reading it places the test deterministically
    // mid-flight with exactly two lines published.
    let started_line = next_line(&mut resp, &mut buf).await.expect("the started line is relayed");
    assert_eq!(started_line["type"], "status", "line 2 is a status line: {started_line}");
    assert_eq!(started_line["stage"], "started", "line 2 is the started stage: {started_line}");
    assert_eq!(started_line["seq"], 2, "the started line is seq 2: {started_line}");

    // The sync (view-GET) watermark is 2: the U and the started status line
    // are published so far (the in-flight A round has not committed, so no
    // message line beyond the U is relayed).
    let (status, view) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    assert_eq!(status, StatusCode::OK, "the view-GET succeeds mid-flight: {view}");
    assert_eq!(
        view["active_generation_seq"], 2,
        "the sync watermark is 2 mid-flight (the U and the started line are published): {view}"
    );

    // Stop the generation: the in-flight LLM round is aborted mid-unit.
    let (status, text) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/stop"), &serde_json::json!({})).await;
    assert_eq!(status, StatusCode::OK, "stop mid-flight succeeds: {text}");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&text).expect("the stop response is JSON"),
        serde_json::json!({ "status": "stopped", "conversation_id": conv_id }),
        "the stop response confirms the stop: {text}"
    );

    // The terminal `stopped` line (seq 3) is emitted, then the stream ends
    // (the channel closes on task exit).
    let stopped_line = next_line(&mut resp, &mut buf).await.expect("the stopped line is relayed");
    assert_eq!(stopped_line["type"], "stopped", "the terminal line is `stopped`: {stopped_line}");
    assert_eq!(stopped_line["seq"], 3, "the stopped line is seq 3: {stopped_line}");
    assert!(
        next_line(&mut resp, &mut buf).await.is_none(),
        "the stream ends after the stopped line (the channel closed on task exit)"
    );

    // The registry is empty and the sync watermark is null (reading the stream
    // to its end guarantees the task exited and the registry entry was removed
    // — the channel close implies the last Sender, and hence the guard, dropped).
    let (status, gen) = get_parsed(&client, &format!("{base_url}/generations")).await;
    assert_eq!(status, StatusCode::OK, "GET /generations is 200: {gen}");
    assert_eq!(
        gen,
        serde_json::json!({ "generations": [] }),
        "the generation is no longer active after the stop: {gen}"
    );

    let (status, view) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    assert_eq!(status, StatusCode::OK, "the view-GET succeeds after the stop: {view}");
    assert!(view["active_generation_seq"].is_null(), "the sync watermark is null after the generation ended: {view}");

    // The aborted round committed nothing: the DB leaf is the U node. U is
    // committed (unit 0); the in-flight A (and any tool nodes) are absent.
    assert_eq!(count_nodes(&pool, &conv_id, "user", "text").await, 1, "U (unit 0) is committed");
    assert_eq!(count_nodes(&pool, &conv_id, "assistant", "text").await, 0, "the aborted A round committed nothing");
    assert_eq!(count_nodes(&pool, &conv_id, "tool_use", "tool_use").await, 0, "no tool node is committed");
    assert_eq!(count_nodes(&pool, &conv_id, "tool_result", "tool_result").await, 0, "no result node is committed");
}

/// An attach (reconnect, D7) replays the ring's buffered lines then goes
/// live, and the generation SURVIVES the original client's disconnect (D6):
/// the old per-request mpsc relay is retired, so dropping the original HTTP
/// response no longer halts the run — the generation runs to completion and
/// the attached (reconnected) client receives the remaining lines.
///
/// Sequence: chat `[MOCK_HANG]` → read the U line (seq 1) → read the
/// `status`/`started` line (seq 2; published before the 3s mock sleep, so
/// mid-flight the watermark is exactly 2) → `GET /generations` shows the
/// generation at seq 2 → attach (`GET /conversations/:id/stream`) → DROP the
/// original chat response → the attach stream yields the replayed U (seq 1)
/// and status (seq 2), then the live A (seq 3) and the live final line
/// (seq 4) → end of stream → the registry is empty and the DB has the
/// completed run (U + A).
#[tokio::test]
async fn attach_replays_the_ring_and_survives_the_original_client_drop() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    let mut resp = send_hang_chat(&client, &base_url, &conv_id).await;
    let mut buf: Vec<u8> = Vec::new();

    // Read the U line (seq 1); the generation is now mid-flight (3s LLM window).
    let u_line = next_line(&mut resp, &mut buf).await.expect("the U line is relayed");
    assert_eq!(u_line["type"], "message", "line 1 is a relayed message line: {u_line}");
    assert_eq!(u_line["message"]["role"], "user", "line 1 is the U node: {u_line}");
    assert_eq!(u_line["seq"], 1, "the U node is seq 1: {u_line}");

    // The `status`/`started` line (seq 2, plan 0114): published before the
    // mock dispatch blocks, so reading it makes the mid-flight watermark
    // deterministically exactly 2 (no race with a concurrent read).
    let started_line = next_line(&mut resp, &mut buf).await.expect("the started line is relayed");
    assert_eq!(started_line["type"], "status", "line 2 is a status line: {started_line}");
    assert_eq!(started_line["stage"], "started", "line 2 is the started stage: {started_line}");
    assert_eq!(started_line["seq"], 2, "the started line is seq 2: {started_line}");

    // The registry shows the generation at its current watermark (seq 2).
    let (status, gen) = get_parsed(&client, &format!("{base_url}/generations")).await;
    assert_eq!(status, StatusCode::OK, "GET /generations is 200 mid-flight: {gen}");
    assert_eq!(
        gen,
        serde_json::json!({ "generations": [{ "conversation_id": conv_id, "seq": 2 }] }),
        "the generation is listed at seq 2 mid-flight: {gen}"
    );

    // Attach to the active generation (D7).
    let attach_resp = client
        .get(format!("{base_url}/conversations/{conv_id}/stream"))
        .send()
        .await
        .expect("the attach request succeeds");
    assert_eq!(attach_resp.status(), StatusCode::OK, "the attach is 200");
    let content_type = attach_resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    assert!(content_type.starts_with("application/x-ndjson"), "the attach stream is NDJSON: {content_type}");

    // DROP the original chat response: the original client disconnects.
    // D6: the generation must survive (the old per-request mpsc is retired).
    drop(resp);
    drop(buf);

    // The attach stream yields: the replayed U (seq 1) and the replayed
    // `status`/`started` (seq 2), then the live A (seq 3) and the live final
    // (type-less, seq 4) — the generation ran to completion despite the
    // original client's disconnect.
    let mut attach = attach_resp;
    let mut abuf: Vec<u8> = Vec::new();
    let replay_u = next_line(&mut attach, &mut abuf).await.expect("the attach replays the U line");
    assert_eq!(replay_u["type"], "message", "the attach's first line is the replayed U: {replay_u}");
    assert_eq!(replay_u["message"]["role"], "user", "the replayed line is the U node: {replay_u}");
    assert_eq!(replay_u["seq"], 1, "the replayed U is seq 1: {replay_u}");

    let replay_started = next_line(&mut attach, &mut abuf).await.expect("the attach replays the started line");
    assert_eq!(replay_started["type"], "status", "the attach's second line is the replayed status: {replay_started}");
    assert_eq!(replay_started["stage"], "started", "the replayed status is the started stage: {replay_started}");
    assert_eq!(replay_started["seq"], 2, "the replayed status line is seq 2: {replay_started}");

    let live_a = next_line(&mut attach, &mut abuf).await.expect("the attach receives the live A line");
    assert_eq!(live_a["type"], "message", "the attach's third line is the live A: {live_a}");
    assert_eq!(live_a["message"]["role"], "assistant", "the live line is the A node: {live_a}");
    assert_eq!(live_a["seq"], 3, "the live A is seq 3: {live_a}");

    let final_line = next_line(&mut attach, &mut abuf).await.expect("the attach receives the final line");
    assert!(final_line.get("type").is_none(), "the final line is type-less (the completion marker): {final_line}");
    assert_eq!(final_line["seq"], 4, "the final line is seq 4: {final_line}");
    assert_eq!(final_line["conversation_id"], conv_id, "the final line's conversation_id matches: {final_line}");

    assert!(
        next_line(&mut attach, &mut abuf).await.is_none(),
        "the attach stream ends with the generation (the channel closed on task exit)"
    );

    // The generation completed: the registry is empty and the DB has the full
    // run (U + A) despite the original client's disconnect.
    let (status, gen) = get_parsed(&client, &format!("{base_url}/generations")).await;
    assert_eq!(status, StatusCode::OK, "GET /generations is 200 after completion: {gen}");
    assert_eq!(
        gen,
        serde_json::json!({ "generations": [] }),
        "the generation is no longer active after completion: {gen}"
    );

    assert_eq!(count_nodes(&pool, &conv_id, "user", "text").await, 1, "U is committed");
    assert_eq!(
        count_nodes(&pool, &conv_id, "assistant", "text").await,
        1,
        "A is committed — the run completed despite the original client's disconnect"
    );
}

/// A second generation for the same conversation is a 409 Conflict from the
/// registry (D6: at most one in-flight generation per conversation). The
/// public-API route to the guard is a second `branch` while the first branch
/// is in flight: the branch re-runs the original run's U message (carrying
/// `[MOCK_HANG]`), so the first branch's generation stays in flight through
/// its 3s LLM window, and the second branch — having passed all pre-stream
/// validation (the run is valid; the branch point is still the leaf) — reaches
/// the registry insert and is rejected with a 409. (A second `chat` would be
/// rejected EARLIER by the generation gate, because the mid-chat leaf is the
/// U, not an assistant — so the branch is the reachable route.)
#[tokio::test]
async fn second_branch_while_generation_active_is_409() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // A chat `[MOCK_HANG]` (no tools) completes to a single A after its 3s
    // LLM window. The final line carries the head A id (the run is
    // `'r_' || <A id>`).
    let chat_lines = crate::testkit::post_run_stream(
        &client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": "[MOCK_HANG]",
            "model_id": "mock-chat-v1",
        }),
    )
    .await;
    let final_line =
        chat_lines.iter().find(|line| line.get("type").is_none()).expect("the chat completes with a final line");
    let head_id = final_line["assistant_message_id"].as_str().expect("the final line carries the head A id");
    let run_id = format!("r_{head_id}");

    // Branch the run: the branch re-runs the original U (carrying
    // `[MOCK_HANG]`), so its generation stays in flight for its 3s LLM window.
    // The branch's registry entry exists as soon as its response headers return
    // (the insert is synchronous in the handler, before the spawn).
    // The branch re-runs the U at the current navigation state: after the
    // U→A chat the dense bvcv is `{ U_id: 1 }` (the U is the sole branching
    // point, its child at variant 1). The chat's final line carries the
    // authoritative post-chat bvcv, so we branch from it (an empty `{}` is a
    // bvcv mismatch — the branch validates the navigation state).
    let branch_body = serde_json::json!({
        "run_id": run_id,
        "branch_viewed_child_variant": final_line["branch_viewed_child_variant"],
    });
    let mut first_branch = client
        .post(format!("{base_url}/conversations/{conv_id}/branch"))
        .header("content-type", "application/json")
        .body(branch_body.to_string())
        .send()
        .await
        .expect("the first branch request succeeds");
    assert_eq!(first_branch.status(), StatusCode::OK, "the first branch is 200");

    // A SECOND branch for the same conversation, while the first is in flight,
    // passes all pre-stream validation (the run is valid; the branch point is
    // still the leaf) and is rejected by the registry with a 409.
    let (status, text) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/branch"), &branch_body).await;
    assert_eq!(status, StatusCode::CONFLICT, "a second branch while one is in flight is a 409: {text}");
    assert!(text.contains("a generation is already active"), "the 409 names the double-spawn state: {text}");

    // The first branch runs to completion: it yields the `status`/`started`
    // line (seq 1, plan 0114), the head A (seq 2) and the final (type-less,
    // seq 3). Reading it to its end also clears the registry.
    let mut bbuf: Vec<u8> = Vec::new();
    let started_line = next_line(&mut first_branch, &mut bbuf).await.expect("the first branch relays its started line");
    assert_eq!(started_line["type"], "status", "the first branch's line 1 is the status line: {started_line}");
    assert_eq!(started_line["stage"], "started", "the first branch's status line is the started stage: {started_line}");
    assert_eq!(started_line["seq"], 1, "the started line is seq 1: {started_line}");
    let head_line = next_line(&mut first_branch, &mut bbuf).await.expect("the first branch relays its head A");
    assert_eq!(head_line["type"], "message", "the first branch's line 2 is the head A: {head_line}");
    assert_eq!(head_line["message"]["role"], "assistant", "the head is an assistant node: {head_line}");
    assert_eq!(head_line["seq"], 2, "the head A is seq 2: {head_line}");
    let branch_final = next_line(&mut first_branch, &mut bbuf).await.expect("the first branch's final line");
    assert!(branch_final.get("type").is_none(), "the first branch's final line is type-less: {branch_final}");
    assert_eq!(branch_final["seq"], 3, "the first branch's final line is seq 3: {branch_final}");
    assert!(
        next_line(&mut first_branch, &mut bbuf).await.is_none(),
        "the first branch's stream ends with the generation"
    );

    let (status, gen) = get_parsed(&client, &format!("{base_url}/generations")).await;
    assert_eq!(status, StatusCode::OK, "GET /generations is 200 after the branch completes: {gen}");
    assert_eq!(
        gen,
        serde_json::json!({ "generations": [] }),
        "the generation is no longer active after the branch completes: {gen}"
    );
}

/// The guard-based regression for the D6 "generation outlives its client" leak:
/// the SAME mid-flight client drop — a generation that OUTLIVES its connection
/// (D6) — but the conversation is registered with a `ConvGuard`, which on drop
/// signals the D5 `POST /conversations/:id/stop` (aborting the in-flight
/// generation so it commits no further rows) and then deletes the conversation.
/// The suite leaves the DB as it found it: no orphan conversation, even though
/// the generation was still running when the test body ended.
#[tokio::test]
async fn guard_stops_inflight_generation_and_leaves_no_orphan() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;

    // Register the conversation with the guard BEFORE the in-flight generation
    // starts, so the guard stops + deletes it on drop regardless of the
    // generation's state (success, panic, or mid-flight).
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // Start an in-flight [MOCK_HANG] generation; reading the U line (seq 1)
    // places the test deterministically inside the 3s LLM window (mid-flight).
    let mut resp = send_hang_chat(&client, &base_url, &conv_id).await;
    let mut buf: Vec<u8> = Vec::new();
    let u_line = next_line(&mut resp, &mut buf).await.expect("the U line is relayed");
    assert_eq!(u_line["seq"], 1, "mid-flight: the U node is seq 1: {u_line}");

    // D6: drop the client mid-flight. The generation OUTLIVES the connection —
    // it is still running when the test body ends.
    drop(resp);
    drop(buf);

    // Drop the guard EXPLICITLY so its stop + cleanup runs before the
    // assertion (the guard would otherwise drop at end-of-scope, after the
    // test body). The guard stops the in-flight generation (D5), then deletes
    // the conversation — deterministically, without racing the task.
    drop(guard);

    // The suite leaves the DB as it found it: no orphan conversation.
    let orphan: i64 = sqlx::query_scalar!("SELECT COUNT(*) FROM conversations WHERE id = ?", &conv_id)
        .fetch_one(&pool)
        .await
        .expect("count the orphan conversation");
    assert_eq!(
        orphan, 0,
        "no orphan conversation remains after the guard stops the in-flight generation and deletes the conversation"
    );
}

// ── Plan 0114 Inc 1 — the `status`/`started` wire contract ─────────────────

/// The dense bvcv map for a single-run chain whose head hangs off the (sole) U
/// at variant 1: `{ U_id: 1 }`.
fn bvcv_map(u_id: &str) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    m.insert(u_id.to_string(), serde_json::json!(1));
    serde_json::Value::Object(m)
}

/// The (sole) U node id of a single-turn conversation.
async fn get_u_id(pool: &SqlitePool, conv_id: &str) -> String {
    sqlx::query_scalar!("SELECT id FROM conversation_messages WHERE conversation_id = ? AND role = 'user'", conv_id)
        .fetch_one(pool)
        .await
        .expect("the conversation's single U node exists")
}

/// The run's head id: the `tool_use` node at variant 1 (a head keeps variant 1
/// under its U; run-internal members are variant 0).
async fn get_head_id(pool: &SqlitePool, conv_id: &str) -> String {
    sqlx::query_scalar!(
        "SELECT id FROM conversation_messages WHERE conversation_id = ? AND role = 'tool_use' AND variant = 1",
        conv_id
    )
    .fetch_one(pool)
    .await
    .expect("the run's head (the tool_use variant-1 node) exists")
}

/// (1) Presence + ordering: a single-round chat's stream is
/// U → status/started → head A → type-less final. The status line is seq'd and
/// ordered strictly between the U's and the head A's seqs, and is NEVER
/// terminal (the type-less final line still ends the stream after it).
#[tokio::test]
async fn status_started_line_is_seqd_between_u_and_head() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    let lines = crate::testkit::post_run_stream(
        &client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": "hello",
            "model_id": "mock-chat-v1",
        }),
    )
    .await;

    assert_eq!(lines.len(), 4, "exactly 4 lines (U, status, A + final): {lines:?}");

    // U (seq 1).
    assert_eq!(lines[0]["type"], "message", "line 0 is a relayed message line: {lines:?}");
    assert_eq!(lines[0]["message"]["role"], "user", "line 0 is the U: {lines:?}");
    assert_eq!(lines[0]["seq"], 1, "the U is seq 1: {lines:?}");

    // The status/started line (seq 2).
    assert_eq!(lines[1]["type"], "status", "line 1 is the status line: {lines:?}");
    assert_eq!(lines[1]["stage"], "started", "line 1 is the started stage: {lines:?}");
    assert_eq!(lines[1]["seq"], 2, "the status line is seq 2: {lines:?}");

    // Head A (seq 3).
    assert_eq!(lines[2]["type"], "message", "line 2 is a relayed message line: {lines:?}");
    assert_eq!(lines[2]["message"]["role"], "assistant", "line 2 is the head A: {lines:?}");
    assert_eq!(lines[2]["seq"], 3, "the head A is seq 3: {lines:?}");

    // Type-less final (seq 4): the status line is NEVER terminal.
    assert!(lines[3].get("type").is_none(), "line 3 is the final (type-less) line: {lines:?}");
    assert_eq!(lines[3]["seq"], 4, "the final line is seq 4: {lines:?}");

    // The ordering contract: the status line's seq is strictly between the U's
    // and the head A's seqs.
    assert!(
        lines[0]["seq"].as_u64() < lines[1]["seq"].as_u64() && lines[1]["seq"].as_u64() < lines[2]["seq"].as_u64(),
        "the status line's seq (2) is strictly between the U's (1) and the head A's (3): {lines:?}"
    );
}

/// (2) Per-round recurrence: a two-round tool run (`[MOCK_NATIVE_TOOL]` +
/// `query_sql`) emits exactly ONE status/started line per LLM round, each
/// before its round's content row. Wire: U, st, C, R, st, A, final — the
/// round-1 status precedes the C (round 1's content), the round-2 status
/// precedes the A (round 2's content).
#[tokio::test]
async fn status_line_recurs_once_per_round_before_its_content() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    let lines = crate::testkit::post_run_stream(
        &client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": "[MOCK_NATIVE_TOOL]",
            "model_id": "mock-chat-v1",
            "tools": ["query_sql"],
        }),
    )
    .await;

    assert_eq!(lines.len(), 7, "exactly 7 lines (U, st, C, R, st, A + final): {lines:?}");

    // Wire order: U, st, C, R, st, A, final.
    assert_eq!(lines[0]["type"], "message", "line 0 is the U: {lines:?}");
    assert_eq!(lines[0]["message"]["role"], "user", "line 0 is the U: {lines:?}");
    assert_eq!(lines[1]["type"], "status", "line 1 is the round-1 status: {lines:?}");
    assert_eq!(lines[2]["type"], "message", "line 2 is the C: {lines:?}");
    assert_eq!(lines[2]["message"]["role"], "tool_use", "line 2 is the C (round 1's content): {lines:?}");
    assert_eq!(lines[3]["type"], "message", "line 3 is the R: {lines:?}");
    assert_eq!(lines[3]["message"]["role"], "tool_result", "line 3 is the R: {lines:?}");
    assert_eq!(lines[4]["type"], "status", "line 4 is the round-2 status: {lines:?}");
    assert_eq!(lines[5]["type"], "message", "line 5 is the A: {lines:?}");
    assert_eq!(lines[5]["message"]["role"], "assistant", "line 5 is the A (round 2's content): {lines:?}");
    assert!(lines[6].get("type").is_none(), "line 6 is the final (type-less) line: {lines:?}");

    // Exactly ONE status line per LLM round — two rounds, two status lines,
    // both the `started` stage.
    let status_lines: Vec<&serde_json::Value> = lines.iter().filter(|l| l["type"] == "status").collect();
    assert_eq!(status_lines.len(), 2, "exactly one status line per LLM round (2 rounds): {lines:?}");
    for st in &status_lines {
        assert_eq!(st["stage"], "started", "every status line is the started stage: {st}");
    }

    // Each status line precedes its round's content row (seq order):
    // round 1: status (2) < C (3); round 2: status (5) < A (6); and the
    // status lines are monotonic across rounds.
    assert!(lines[1]["seq"].as_u64() < lines[2]["seq"].as_u64(), "the round-1 status precedes the C: {lines:?}");
    assert!(lines[4]["seq"].as_u64() < lines[5]["seq"].as_u64(), "the round-2 status precedes the A: {lines:?}");
    assert!(
        lines[1]["seq"].as_u64() < lines[4]["seq"].as_u64(),
        "the status lines are monotonic across rounds: {lines:?}"
    );
}

/// (3) The continue path: an answered `ask_calibration` continue emits its
/// status/started line (seq 2) BEFORE the continued head A (seq 3) — the
/// continue owns a generation too (plan 0114: the chat AND continue paths
/// pass the relay). Wire: R (the answer, seq 1) → status (seq 2) → A (seq 3)
/// → final (seq 4).
#[tokio::test]
async fn continue_path_emits_status_before_continued_head() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // Phase 1: the chat pauses at the C-leaf (the depth-1 ask_calibration
    // continuation pause).
    let chat_lines = crate::testkit::post_run_stream(
        &client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": "[MOCK_ASK_CALIBRATION]",
            "model_id": "mock-chat-v1",
            "tools": ["ask_calibration"],
        }),
    )
    .await;
    let final_line = chat_lines
        .iter()
        .find(|l| l.get("type").is_none())
        .expect("the chat terminates with a final line: {chat_lines:?}");
    assert!(final_line["reply"].is_null(), "the chat pauses at the C (no reply): {final_line}");
    let u_id = get_u_id(&pool, &conv_id).await;
    let head_id = get_head_id(&pool, &conv_id).await;

    // Phase 2: continue with the answer — the advance persists the R (the
    // answer), then its LLM round (the status line), then the continued head A.
    // A module-UNIQUE answer disambiguates this test's record-on-answer row
    // from the run_continuation::ask_calibration tests (same mock question
    // text; the per-test answer is the disambiguator).
    const ANSWER: &str = "status-line continue probe (generations module)";
    let continue_body = serde_json::json!({
        "run_id": format!("r_{head_id}"),
        "tools": ["ask_calibration"],
        "answers": [{ "tool_use_id": "mock_tu_1", "content": ANSWER }],
        "branch_viewed_child_variant": bvcv_map(&u_id),
    });
    let lines = crate::testkit::post_run_stream(
        &client,
        &format!("{base_url}/conversations/{conv_id}/continue"),
        &continue_body,
    )
    .await;

    assert_eq!(lines.len(), 4, "the continue yields 4 lines (R, status, A + final): {lines:?}");

    // R (the answer) — seq 1.
    assert_eq!(lines[0]["type"], "message", "line 0 is a relayed message line: {lines:?}");
    assert_eq!(lines[0]["message"]["role"], "tool_result", "line 0 is the R (the answer): {lines:?}");
    assert_eq!(lines[0]["seq"], 1, "the R is seq 1: {lines:?}");

    // The status/started line — seq 2.
    assert_eq!(lines[1]["type"], "status", "line 1 is the status line: {lines:?}");
    assert_eq!(lines[1]["stage"], "started", "line 1 is the started stage: {lines:?}");
    assert_eq!(lines[1]["seq"], 2, "the status line is seq 2: {lines:?}");

    // The continued head A — seq 3.
    assert_eq!(lines[2]["type"], "message", "line 2 is a relayed message line: {lines:?}");
    assert_eq!(lines[2]["message"]["role"], "assistant", "line 2 is the continued head A: {lines:?}");
    assert_eq!(lines[2]["seq"], 3, "the continued head A is seq 3: {lines:?}");

    // The type-less final — seq 4.
    assert!(lines[3].get("type").is_none(), "line 3 is the final (type-less) line: {lines:?}");
    assert_eq!(lines[3]["seq"], 4, "the final line is seq 4: {lines:?}");
    assert!(lines[3]["reply"].is_string(), "the continue completes with a reply: {lines:?}");

    // The ordering contract: the status line precedes the continued head.
    assert!(
        lines[1]["seq"].as_u64() < lines[2]["seq"].as_u64(),
        "the status line precedes the continued head A: {lines:?}"
    );

    // Cleanup: the answer was recorded verbatim on answer (record-on-answer) —
    // delete the test's own row via the public DELETE endpoint so the suite
    // leaves the calibration library as it found it.
    const MOCK_QUESTION: &str = "mock calibration question (pause 1/1 of the run)";
    let (status, list) = get_parsed(&client, &format!("{base_url}/calibration/questions")).await;
    assert_eq!(status, StatusCode::OK, "the library list is 200: {list}");
    let row_id = list
        .as_array()
        .expect("the library list is an array: {list}")
        .iter()
        .find(|row| row["question"] == MOCK_QUESTION && row["answer"] == ANSWER)
        .expect("the test's recorded row exists: {list}")["id"]
        .as_str()
        .expect("the row has an id: {list}")
        .to_string();
    let (status, text) =
        delete_json_status(&client, &format!("{base_url}/calibration/questions/{row_id}"), &serde_json::json!({}))
            .await;
    assert_eq!(status.as_u16(), 200, "the test's library row is deleted: {status}, {text}");
}

/// (4) Replay/reconnection: a re-attached client (`GET /conversations/:id/stream`,
/// the original client still connected) receives the status/started line
/// REPLAYED from the ring, with zero content lines beyond the U at attach
/// time — the mid-flight watermark is exactly 2 (U + the status line; the A
/// round is still in its `[MOCK_HANG]` sleep).
#[tokio::test]
async fn attach_replays_the_status_line_with_zero_content() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    let mut resp = send_hang_chat(&client, &base_url, &conv_id).await;
    let mut buf: Vec<u8> = Vec::new();

    // Read the U (seq 1) and the started (seq 2): the mock is now in its 3s
    // sleep, so exactly two lines are published — deterministically.
    let u_line = next_line(&mut resp, &mut buf).await.expect("the U line is relayed");
    assert_eq!(u_line["seq"], 1, "the U is seq 1: {u_line}");
    let started_line = next_line(&mut resp, &mut buf).await.expect("the started line is relayed");
    assert_eq!(started_line["seq"], 2, "the started line is seq 2: {started_line}");

    // Attach while the ORIGINAL client is still connected (a pure replay
    // check — no D6 client drop involved).
    let attach_resp = client
        .get(format!("{base_url}/conversations/{conv_id}/stream"))
        .send()
        .await
        .expect("the attach request succeeds");
    assert_eq!(attach_resp.status(), StatusCode::OK, "the attach is 200");

    let mut attach = attach_resp;
    let mut abuf: Vec<u8> = Vec::new();

    // The ring's replay: the U (seq 1), then the status line (seq 2) — the
    // second replayed line is the status, i.e. zero content lines beyond the
    // U were published before the attach.
    let replay_u = next_line(&mut attach, &mut abuf).await.expect("the attach replays the U line");
    assert_eq!(replay_u["type"], "message", "the attach's first line is the replayed U: {replay_u}");
    assert_eq!(replay_u["message"]["role"], "user", "the replayed line is the U: {replay_u}");
    assert_eq!(replay_u["seq"], 1, "the replayed U is seq 1: {replay_u}");

    let replay_started = next_line(&mut attach, &mut abuf).await.expect("the attach replays the status line");
    assert_eq!(replay_started["type"], "status", "the attach's second line is the replayed status: {replay_started}");
    assert_eq!(replay_started["stage"], "started", "the replayed status is the started stage: {replay_started}");
    assert_eq!(replay_started["seq"], 2, "the replayed status line is seq 2: {replay_started}");

    // Zero content lines beyond the U at attach time: the mid-flight watermark
    // is exactly 2 (U + status published; the A round is still in its sleep).
    let (status, gen) = get_parsed(&client, &format!("{base_url}/generations")).await;
    assert_eq!(status, StatusCode::OK, "GET /generations is 200 mid-flight: {gen}");
    assert_eq!(
        gen,
        serde_json::json!({ "generations": [{ "conversation_id": conv_id, "seq": 2 }] }),
        "the watermark is exactly 2 (U + status — zero content lines beyond the U): {gen}"
    );

    // The generation then completes: the attach goes live (A + final).
    let live_a = next_line(&mut attach, &mut abuf).await.expect("the attach receives the live A line");
    assert_eq!(live_a["type"], "message", "the attach's third line is the live A: {live_a}");
    assert_eq!(live_a["message"]["role"], "assistant", "the live line is the A node: {live_a}");
    assert_eq!(live_a["seq"], 3, "the live A is seq 3: {live_a}");
    let final_line = next_line(&mut attach, &mut abuf).await.expect("the attach receives the final line");
    assert!(final_line.get("type").is_none(), "the final line is type-less: {final_line}");
    assert_eq!(final_line["seq"], 4, "the final line is seq 4: {final_line}");
    assert!(next_line(&mut attach, &mut abuf).await.is_none(), "the attach stream ends with the generation");
}

/// (5) Invariant (b): when the provider FAILS after the started ping, the
/// send-side error STILL surfaces — the ping does not swallow or reorder it.
/// The stream terminates with the `error` line (NO final line). Wire:
/// U (seq 1) → status/started (seq 2) → error (seq 3) → end.
#[tokio::test]
async fn provider_error_still_terminates_with_error_after_started() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    let lines = crate::testkit::post_run_stream(
        &client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": "[MOCK_ERROR]",
            "model_id": "mock-chat-v1",
        }),
    )
    .await;

    assert_eq!(lines.len(), 3, "exactly 3 lines (U, status + error — no final): {lines:?}");

    // U (seq 1).
    assert_eq!(lines[0]["type"], "message", "line 0 is a relayed message line: {lines:?}");
    assert_eq!(lines[0]["message"]["role"], "user", "line 0 is the U: {lines:?}");
    assert_eq!(lines[0]["seq"], 1, "the U is seq 1: {lines:?}");

    // The started ping fired before the provider failed (seq 2) — and the
    // error still came after it (seq 3): not swallowed, not reordered.
    assert_eq!(lines[1]["type"], "status", "line 1 is the started ping (it fired before the failure): {lines:?}");
    assert_eq!(lines[1]["stage"], "started", "line 1 is the started stage: {lines:?}");
    assert_eq!(lines[1]["seq"], 2, "the started ping is seq 2: {lines:?}");
    assert_eq!(lines[2]["type"], "error", "line 2 is the terminal error line: {lines:?}");
    assert_eq!(lines[2]["seq"], 3, "the error line is seq 3: {lines:?}");
    let error_text = lines[2]["error"].as_str().expect("the error line carries the raw detail: {lines:?}");
    assert!(
        error_text.contains("mock provider error"),
        "the error names the mock seam (raw detail, never obfuscated): {error_text}"
    );

    // NO final (type-less) line: the stream ended on the error.
    assert!(
        !lines.iter().any(|l| l.get("type").is_none()),
        "no final line after a provider error (the ping did not swallow it): {lines:?}"
    );

    // The failed round committed nothing beyond the U (unit 0).
    assert_eq!(count_nodes(&pool, &conv_id, "user", "text").await, 1, "U (unit 0) is committed");
    assert_eq!(count_nodes(&pool, &conv_id, "assistant", "text").await, 0, "no A committed");
    assert_eq!(count_nodes(&pool, &conv_id, "tool_use", "tool_use").await, 0, "no tool node committed");
}

/// (6) No regression: the status line is a stream-only signal — it creates NO
/// new `conversation_messages` row. A single-round chat that relays its status
/// line leaves exactly two rows (U + A).
#[tokio::test]
async fn status_line_creates_no_db_row() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    let lines = crate::testkit::post_run_stream(
        &client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": "hello",
            "model_id": "mock-chat-v1",
        }),
    )
    .await;

    // The status line IS relayed (this test guards its absence of side
    // effects — it must be present to be guarded).
    assert!(
        lines.iter().any(|l| l["type"] == "status" && l["stage"] == "started"),
        "the status/started line is relayed: {lines:?}"
    );
    assert!(lines.iter().any(|l| l.get("type").is_none()), "the run completed: {lines:?}");

    // Exactly two rows: U + A. The status line created none.
    let total: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE conversation_id = ?", &conv_id)
            .fetch_one(&pool)
            .await
            .expect("count the conversation's rows");
    assert_eq!(total, 2, "exactly two rows (U + A) — the status line created no DB row");
    assert_eq!(count_nodes(&pool, &conv_id, "user", "text").await, 1, "U");
    assert_eq!(count_nodes(&pool, &conv_id, "assistant", "text").await, 1, "A");
    assert_eq!(count_nodes(&pool, &conv_id, "synthetic", "text").await, 0, "no synthetic row");
    assert_eq!(count_nodes(&pool, &conv_id, "tool_use", "tool_use").await, 0, "no tool node");
    assert_eq!(count_nodes(&pool, &conv_id, "tool_result", "tool_result").await, 0, "no result node");
}
