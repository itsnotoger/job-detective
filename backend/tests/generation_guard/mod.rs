//! Plan 0123 Inc 1 — read-only hardening: edit-message, delete-message, and
//! delete-run against a conversation with an ACTIVE generation are rejected
//! with a 409 Conflict; fork is EXCLUDED (allowed — the incomplete-clone race
//! is accepted, plan 0123 item 7).
//!
//! The mid-flight window is the pre-existing `[MOCK_HANG]` seam (a bounded
//! 3s LLM sleep): a chat's U node is committed + relayed (unit 0) BEFORE the
//! LLM call, and the generation's registry entry is inserted synchronously in
//! the handler (before the spawn), so once the first line is read the
//! generation is guaranteed to be in flight. The seam is scanned in the
//! conversation's FIRST user message (`first_user`, `llm/mock.rs`), so the
//! SETUP chat carries it and EVERY later chat in the conversation hangs its
//! LLM call as well. Public API only, no DSL hacks, no fallbacks; the
//! `ConvGuard` stops + deletes every conversation the test brings into
//! existence (including the forked clone) on every path.
//!
//! `edit_delete_409_while_generation_active_then_ok_after`: a completed chat
//! (U1 → A1) gives the tree a real run; a second chat (U2 under A1) is held
//! mid-flight by the `[MOCK_HANG]` seam, during which (a) edit-message (U2) is 409,
//! (b) delete-message (U2) is 409, (c) delete-run (`r_<A1>`) is 409, and
//! (d) fork (at A1) is 200 (allowed — the incomplete clone). After the
//! generation completes, (e) edit-message (U2), (f) delete-run (`r_<A2>`),
//! and (g) delete-message (U2) all succeed.

use reqwest::{Client, Response, StatusCode};
use sqlx::sqlite::SqlitePool;

use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_db_pool, post_json_status, post_run_stream, put_json_status,
};

/// Pre-create a conversation (Mode A) with a fresh UUID and the mock chat
/// model, returning its id. Same convention as `generations/mod.rs`: every
/// test pre-creates its own conversation so the id is known for cleanup even
/// when a generation is in flight.
async fn pre_create_conversation(pool: &SqlitePool) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        r#"INSERT INTO conversations (id, title, model_id) VALUES (?, ?, 'mock-chat-v1')"#,
        &id,
        "generation-guard"
    )
    .execute(pool)
    .await
    .expect("pre-create the conversation");
    id
}

/// Read the next complete NDJSON line from a streaming response, buffering
/// partial chunks. Returns `None` at end of stream (the channel closed — the
/// generation's task exited, which also implies its registry entry is
/// removed).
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

/// The U node id from a chat's relayed lines: the first `message` line is the
/// U (unit 0 — committed + relayed before the LLM call; any `status` line
/// follows it).
fn u_id_from_lines(lines: &[serde_json::Value]) -> String {
    lines
        .iter()
        .find(|line| line.get("type").is_some_and(|t| t == "message"))
        .and_then(|line| line["message"]["id"].as_str())
        .expect("the chat stream relays the U node (unit 0)")
        .to_string()
}

/// The head A id + the authoritative post-chat dense bvcv from a chat's
/// final (type-less) line (it carries `assistant_message_id` and the
/// complete post-op dense map — the same source `second_branch_while_
/// generation_active_is_409` branches from).
fn head_and_bvcv(lines: &[serde_json::Value]) -> (String, serde_json::Value) {
    let final_line =
        lines.iter().find(|line| line.get("type").is_none()).expect("the chat completes with a final line");
    let head_id =
        final_line["assistant_message_id"].as_str().expect("the final line carries the head A id").to_string();
    (head_id, final_line["branch_viewed_child_variant"].clone())
}

/// Plan 0123 Inc 1: while a generation is active in the conversation,
/// edit-message / delete-message / delete-run are 409 (the conflict names the
/// active generation); fork is allowed (200, the accepted incomplete clone);
/// and once the generation completes, the same operations succeed.
#[tokio::test]
async fn edit_delete_409_while_generation_active_then_ok_after() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // ── Setup: a completed chat — the tree is U1 → A1 (a real run `r_<A1>`).
    // The first user message carries the `[MOCK_HANG]` seam: the mock scans
    // it in the conversation's FIRST user message, so it applies to every
    // later chat in this conversation as well (the mid-flight window below).
    // The final line carries the authoritative post-chat dense bvcv: exactly
    // `{ U1: 1 }` (U1 the sole branching point).
    let chat1 = post_run_stream(
        &client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": "[MOCK_HANG] first question",
            "model_id": "mock-chat-v1",
        }),
    )
    .await;
    let u1_id = u_id_from_lines(&chat1);
    let (a1_id, bvcv1) = head_and_bvcv(&chat1);
    assert_eq!(bvcv1, serde_json::json!({ u1_id.clone(): 1 }), "the post-chat dense bvcv is {{ U1: 1 }}: {bvcv1}");

    // ── Mid-flight window: a second chat (U2 under A1). It hangs in the
    // mock's 3s LLM sleep because the `[MOCK_HANG]` seam is scanned in the
    // conversation's FIRST user message (the setup chat above). The U node is
    // committed + relayed (unit 0) BEFORE the LLM call, so once the first
    // line is read the generation is in flight (the registry entry is
    // inserted synchronously in the handler, before the spawn).
    let mut resp = client
        .post(format!("{base_url}/"))
        .header("content-type", "application/json")
        .body(
            serde_json::json!({
                "conversation_id": conv_id,
                "message": "second question",
                "model_id": "mock-chat-v1",
                "branch_viewed_child_variant": bvcv1,
            })
            .to_string(),
        )
        .send()
        .await
        .expect("the hang chat request succeeds (transport error — is the backend running?)");
    assert_eq!(resp.status(), StatusCode::OK, "the hang chat is a 200");
    let mut buf: Vec<u8> = Vec::new();
    let first = next_line(&mut resp, &mut buf).await.expect("the U node is relayed first (unit 0)");
    assert_eq!(first["type"].as_str(), Some("message"), "the chat's first line is the U node: {first}");
    let u2_id = first["message"]["id"].as_str().expect("the U node line carries its id").to_string();
    assert_eq!(first["message"]["role"].as_str(), Some("user"), "the first relayed node is the U: {first}");

    // The mid-flight dense map: U1 → A1 → U2. A1 is an assistant node — NEVER
    // a branching point (only U nodes and user-run-member N nodes are keyed),
    // so even with child U2 it carries no entry; U2 is a leaf. The map is
    // `{ U1: 1 }`. Every request below carries it, so each would SUCCEED were
    // it not for the active generation (no other error path produces the
    // asserted 409).
    let bvcv_mid = serde_json::json!({ u1_id.clone(): 1 });

    // (a) edit-message (U2) → 409.
    let (status, text) = put_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/messages/{u2_id}"),
        &serde_json::json!({ "content": "edited", "branch_viewed_child_variant": bvcv_mid }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "edit-message during an active generation is a 409: {text}");
    assert!(text.contains("a generation is already active"), "the 409 names the active generation: {text}");

    // (b) delete-message (U2, a leaf child of A1) → 409.
    let (status, text) = delete_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/messages/{u2_id}"),
        &serde_json::json!({ "branch_viewed_child_variant": bvcv_mid }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "delete-message during an active generation is a 409: {text}");
    assert!(text.contains("a generation is already active"), "the 409 names the active generation: {text}");

    // (c) delete-run (the completed run `r_<A1>` — topmost A1, anchor U1) →
    // 409.
    let (status, text) = delete_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/runs/r_{a1_id}"),
        &serde_json::json!({ "branch_viewed_child_variant": bvcv_mid }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "delete-run during an active generation is a 409: {text}");
    assert!(text.contains("a generation is already active"), "the 409 names the active generation: {text}");

    // (d) fork (at A1, on the selected path) → 200: EXCLUDED from the ban —
    // the incomplete clone (ending at A1, mid-generation) is the accepted
    // race.
    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/fork"),
        &serde_json::json!({ "forking_point_id": a1_id.clone(), "branch_viewed_child_variant": bvcv_mid }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "fork during an active generation is allowed (a 200, not a 409): {text}");
    let forked: serde_json::Value = serde_json::from_str(&text).expect("the fork response is JSON");
    let forked_id = forked["id"].as_str().expect("the fork response carries the new conversation id").to_string();
    guard.track(&forked_id);

    // ── Drain the generation to completion (the registry entry is removed on
    // the task's exit, which the end of stream implies).
    let mut lines: Vec<serde_json::Value> = vec![first];
    while let Some(line) = next_line(&mut resp, &mut buf).await {
        lines.push(line);
    }
    // The whole tree is now U1 → A1 → U2 → A2. The final line's authoritative
    // post-chat dense bvcv keys ONLY the branching points with children — the
    // two U nodes (U1 → A1, U2 → A2); the assistant nodes A1/A2 are never
    // keyed. So it is `{ U1: 1, U2: 1 }`.
    let (a2_id, bvcv_done) = head_and_bvcv(&lines);
    assert_eq!(
        bvcv_done,
        serde_json::json!({ u1_id.clone(): 1, u2_id.clone(): 1 }),
        "the post-chat dense bvcv is {{ U1: 1, U2: 1 }}: {bvcv_done}"
    );

    // (e) edit-message (U2) now succeeds.
    let (status, text) = put_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/messages/{u2_id}"),
        &serde_json::json!({ "content": "edited after completion", "branch_viewed_child_variant": bvcv_done }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "edit-message after completion is a 200: {text}");

    // (f) delete-run (`r_<A2>` — topmost A2, anchor U2) now succeeds: A2 is
    // removed and U2 becomes a leaf (its dense-map entry drops).
    let (status, text) = delete_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/runs/r_{a2_id}"),
        &serde_json::json!({ "branch_viewed_child_variant": bvcv_done }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "delete-run after completion is a 200: {text}");
    let after_run_delete: serde_json::Value = serde_json::from_str(&text).expect("the delete response is JSON");
    let bvcv_after_run_delete = after_run_delete["branch_viewed_child_variant"].clone();
    assert_eq!(
        bvcv_after_run_delete,
        serde_json::json!({ u1_id: 1 }),
        "the post-delete dense map drops the now-leaf U2 (A1 is an assistant node, never keyed): {bvcv_after_run_delete}"
    );

    // (g) delete-message (U2, now a leaf child of A1) now succeeds.
    let (status, text) = delete_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/messages/{u2_id}"),
        &serde_json::json!({ "branch_viewed_child_variant": bvcv_after_run_delete }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "delete-message after completion is a 200: {text}");
}
