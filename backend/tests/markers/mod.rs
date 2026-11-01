//! Plan 0111 Inc 3 + 0124 Inc 3 — the `conversations` marker columns (D4),
//! re-based onto the NODE-level seen state (plan 0124 Inc 1, migration 0028).
//!
//! The 0111 conversation-level pair (`revision` / `last_seen_revision` on
//! `conversations`) is kept and still exercised; the `unseen` marker is now
//! derived per NODE (`conversation_messages.revision > last_seen_revision`),
//! and the seen-mark happens only in the two view surfaces — the detail GET
//! and `PUT /view` — scoped to the VIEWED PATH's nodes (the revisit fix: an
//! open must not mark unviewed content seen).
//!
//! These tests drive the PUBLIC API exactly as a frontend user would — raw
//! HTTP + DB inspection, the tree DSL, and a live-streaming hang chat — and
//! pin the marker contract:
//!
//! - `content_commit_bumps_revision_view_does_not`: a chat (a content commit)
//!   raises the conversation `revision`, while a view-GET (the seen-mark) does
//!   not.
//! - `seen_mark_flow`: per-node `unseen` is true after a content commit, and a
//!   view-GET marks the viewed path's nodes seen — `just_seen` carries them in
//!   path (root→leaf) order, the path rows report `unseen: false`, and the
//!   list item's `unseen` (any node unseen) clears; a further commit re-raises
//!   it. The view-GET response also carries the conversation-level
//!   `last_seen_revision` and `updated_at`.
//! - `list_shape_and_ordering`: every list item carries the marker fields
//!   (`unseen`, `revision`, `last_seen_revision`, `updated_at`), and the list
//!   is ordered `updated_at DESC`.
//! - `opening_does_not_bump_updated_at`: opening (a view-GET) touches only
//!   `last_seen_revision`, never `updated_at` — the sort key is stable under
//!   viewing.
//! - `edit_and_delete_bump_revision`: an edit and a run-delete (each a content
//!   commit) each bump `revision` by one.
//! - `revisit_generation_unseen_persists_across_reopen`: THE revisit-bug
//!   regression — a generation completes on sibling B while the viewed path is
//!   sibling A; the re-open (detail GET) must NOT mark the conversation seen:
//!   the list dot persists, B's generated nodes stay `unseen: true`, A's
//!   viewed-path nodes stay `unseen: false`; navigating to B via `PUT /view`
//!   clears B's nodes (the dot clears only once actually viewed).
//! - `viewed_branch_generation_stays_seen`: a generation on the sibling being
//!   viewed — the viewed path's nodes end `unseen: false` BY THE END of the
//!   generation (the terminal-sync GET is the last seen-mark; no
//!   mid-generation samples are asserted, where a provisional/promotion
//!   double-bump could legitimately show a transient dot), and the list dot is
//!   carried by the unviewed sibling alone (no false dot from the viewed
//!   generation).
//! - `put_view_marks_new_path_seen`: `PUT /view` marks the newly-viewed path
//!   seen in the SAME transaction — the response's `just_seen` carries the
//!   sibling's nodes, and the subsequent detail GET reports them
//!   `unseen: false`.
//! - `put_view_response_carries_conversation_unseen`: `PUT /view`'s response
//!   carries the conversation-level `unseen` (plan 0124 Inc 4) — the SAME
//!   any-node-unseen derivation as the list projection, computed in the same
//!   tx AFTER the call's seen-mark (the post-mark state the frontend applies
//!   to its sidebar entry without re-fetching): true while unviewed siblings
//!   remain across the clearing navigation sequence, false once every node is
//!   viewed, agreeing with the list projection at every step.
//! - `mid_generation_put_view_reports_live_nodes_raw` (0124 Inc 6): mid-generation,
//!   a view PUT to the GENERATING variant reports the in-progress (unseen) anchor
//!   user node in `just_seen` — the WIRE stays raw DB truth (no suppression; the
//!   frontend's live-run guard is what declines to border a live run).
//! - `terminal_put_view_consumes_just_revealed_signal` (0124 Inc 6): the terminal
//!   cycle (the `onGenerationTerminal` → `persistViewNow` + `syncConversation`
//!   analog) — the terminal view PUT reports the just-committed node in
//!   `just_seen` (the just-revealed signal), and the immediately-following view
//!   GET is a no-op re-sync (`just_seen == []`); the WIRE carries the
//!   just-committed node, and the frontend's guard (the generation bits cleared
//!   only after these awaits) is what suppresses the flash.
//!
//! The fourth case of the plan's test spec — the pagehide flush (the frontend
//! persisting navigation on page exit) — is FRONTEND-SIDE and is covered by
//! plan 0124 Inc 2's manual user review, not by this suite.
//!
//! A plain chat (no tools, no `[MOCK_*]` markers) is a plain-text A node, so
//! the run is U (unit 0) + A (the head): two content commits. A fresh
//! conversation starts at `revision 0`, so a plain chat takes it `0 -> 2`.
//! `updated_at` is the wall clock `datetime('now')` (second precision, stored
//! as "YYYY-MM-DD HH:MM:SS"), so ordering tests bump two conversations
//! ~1.1s apart to guarantee distinct seconds.
//!
//! The `[MOCK_HANG]` seam: the mock scans the marker in the conversation's
//! FIRST user message (mock `first_user`), so a `[MOCK_HANG]` ROOT user node
//! makes every LLM call in the conversation hang 3s — the seam that lets the
//! revisit test act (navigate) inside the generation window: the U message
//! line is committed (and relayed) BEFORE the LLM call, so reading it places
//! the caller deterministically inside the hang.

use reqwest::{Client, Response};
use sqlx::sqlite::SqlitePool;

use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_db_pool, get_parsed, post_run, put_json_status, BranchOp,
    ChatOp, Forest, ForestGrow, TreeSpec,
};

/// Pre-create a conversation with a fresh UUID and the mock chat model.
/// `updated_at` is left at its migration default ('1970-01-01 00:00:00')
/// until the first content commit bumps it.
async fn pre_create_conversation(pool: &SqlitePool, title: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(r#"INSERT INTO conversations (id, title, model_id) VALUES (?, ?, 'mock-chat-v1')"#, &id, title)
        .execute(pool)
        .await
        .expect("pre-create the conversation");
    id
}

/// Read the three marker columns: `(revision, last_seen_revision, updated_at)`.
/// `updated_at` is read as TEXT (its stored "YYYY-MM-DD HH:MM:SS" form) so the
/// tests can compare it lexicographically (= chronologically).
async fn get_markers(pool: &SqlitePool, conv_id: &str) -> (i64, i64, String) {
    let revision: i64 = sqlx::query_scalar!("SELECT revision FROM conversations WHERE id = ?", conv_id)
        .fetch_one(pool)
        .await
        .expect("read the conversation's revision");
    let last_seen_revision: i64 =
        sqlx::query_scalar!("SELECT last_seen_revision FROM conversations WHERE id = ?", conv_id)
            .fetch_one(pool)
            .await
            .expect("read the conversation's last_seen_revision");
    let updated_at: String =
        sqlx::query_scalar!("SELECT CAST(updated_at AS TEXT) FROM conversations WHERE id = ?", conv_id)
            .fetch_one(pool)
            .await
            .expect("read the conversation's updated_at");
    (revision, last_seen_revision, updated_at)
}

/// A plain chat (no tools, no `[MOCK_*]` markers): the mock returns a
/// plain-text A node, so the run is U (unit 0) + A (the head) — two content
/// commits. `bvcv` is the dense `branch_viewed_child_variant` map the frontend
/// sends with every chat request: empty `{}` on a fresh conversation (no
/// branching points yet), and `{U: 1}` after a first chat (the U node is the
/// branching point under which the run head A lives at variant 1). Returns the
/// full `ChatResponse` (the final NDJSON line).
async fn chat(
    client: &Client,
    base_url: &str,
    conv_id: &str,
    message: &str,
    bvcv: &serde_json::Value,
) -> serde_json::Value {
    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": message,
        "model_id": "mock-chat-v1",
        "tools": [],
        "branch_viewed_child_variant": bvcv,
    });
    post_run::<serde_json::Value>(client, &format!("{base_url}/"), &body).await
}

/// The view-GET: `GET /conversations/:id` (the seen-mark). Returns the full
/// `ConversationWithMessages` (which carries `last_seen_revision`,
/// `updated_at`, the per-node `unseen` flags, and `just_seen`).
async fn view_get(client: &Client, base_url: &str, conv_id: &str) -> (reqwest::StatusCode, serde_json::Value) {
    get_parsed(client, &format!("{base_url}/conversations/{conv_id}")).await
}

/// The `unseen` flag for a conversation in the `GET /conversations` list
/// (`None` if the conversation is absent — a bug in its own right). Node-level
/// (plan 0124 Inc 1): true iff ANY node of the conversation is unseen.
async fn unseen_in_list(client: &Client, base_url: &str, conv_id: &str) -> Option<bool> {
    let (_status, list) = get_parsed(client, &format!("{base_url}/conversations")).await;
    list.as_array()
        .expect("the list is an array")
        .iter()
        .find(|item| item["id"] == conv_id)
        .map(|item| item["unseen"].as_bool().expect("the item's unseen field is a bool"))
}

/// The per-node `unseen` flag for a message in a detail-GET body (plan 0124
/// Inc 1). The detail GET returns EVERY node of the conversation, so an absent
/// node is a test bug — panicked on, with the body preserved.
fn unseen_of(body: &serde_json::Value, msg_id: &str) -> bool {
    body["messages"]
        .as_array()
        .expect("the detail GET body carries a messages array")
        .iter()
        .find(|m| m["id"] == msg_id)
        .unwrap_or_else(|| panic!("node {msg_id} is absent from the detail GET body: {body}"))["unseen"]
        .as_bool()
        .expect("the message's unseen field is a bool")
}

/// The top-level `unseen` bool of a view-PUT body (plan 0124 Inc 4): the
/// conversation-level derivation (true iff ANY node is still unseen — the
/// same any-node-unseen rule as the list projection), computed in the PUT's
/// own transaction AFTER its seen-mark — the POST-mark state the frontend
/// applies to its sidebar entry without re-fetching.
fn conversation_unseen_of(body: &serde_json::Value) -> bool {
    body["unseen"].as_bool().unwrap_or_else(|| panic!("the view-PUT body carries a top-level unseen bool: {body}"))
}

/// The top-level `just_seen` array of a detail-GET / view-PUT body (S3): the
/// path nodes that call just marked seen, in path (root→leaf) order. A re-sync
/// on an unchanged path marks nothing new → `[]`.
fn just_seen_of(body: &serde_json::Value) -> Vec<String> {
    body["just_seen"]
        .as_array()
        .expect("the body carries a just_seen array")
        .iter()
        .map(|v| v.as_str().expect("just_seen entries are strings").to_string())
        .collect()
}

/// The public navigation surface: `PUT /conversations/:id/view` with a
/// COMPLETE dense `branch_viewed_child_variant` map (dense in). Returns
/// `(status, parsed body)` — the body echoes the persisted map and carries
/// `just_seen` (the path nodes this call just marked seen, same transaction).
///
/// This endpoint is a FRONTEND-ONLY surface for durable navigation (plan
/// 0033); it is exercised here ONLY when it is the subject under test (the
/// seen-mark of a newly-viewed path), and never as a state-setting shortcut
/// ahead of a DSL edit op — the testkit's navigation state stays authoritative
/// throughout.
async fn put_view(
    client: &Client,
    base_url: &str,
    conv_id: &str,
    bvcv: &serde_json::Value,
) -> (reqwest::StatusCode, serde_json::Value) {
    let url = format!("{base_url}/conversations/{conv_id}/view");
    let (status, text) =
        put_json_status(client, &url, &serde_json::json!({ "branch_viewed_child_variant": bvcv })).await;
    let body: serde_json::Value =
        serde_json::from_str(&text).unwrap_or_else(|_| panic!("PUT /view response body is valid JSON: {text}"));
    (status, body)
}

/// Send a chat against a conversation whose ROOT user node carries
/// `[MOCK_HANG]` (the marker is scanned in the conversation's FIRST user
/// message — mock `first_user` — NOT the new chat's message), blocking the LLM
/// call for 3s. Returns the LIVE streaming response — the caller reads lines
/// one by one to act inside the hang window. The first line is the U node's
/// `{"type":"message",...}` line, committed (and relayed) BEFORE the LLM call,
/// so reading it places the caller deterministically inside the 3s window.
async fn send_hang_chat(client: &Client, base_url: &str, conv_id: &str, bvcv: &serde_json::Value) -> Response {
    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "second turn",
        "model_id": "test-model",
        "tools": [],
        "branch_viewed_child_variant": bvcv,
    });
    let resp = client
        .post(format!("{base_url}/"))
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .expect("the hang chat POST succeeds (transport)");
    assert_eq!(resp.status().as_u16(), 200, "the hang chat POST is accepted (pre-stream validation passed)");
    resp
}

/// Read the next NDJSON line from a live streaming response.
///
/// A local buffered-chunk reader (the pattern from `generations`): `chunk()`
/// yields whatever bytes are available, so the caller can interleave HTTP
/// calls (e.g. a `PUT /view`) between lines — the stream is NOT drained.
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

/// (a) A content commit (a chat) raises `revision`; a view-GET (the seen-mark)
/// does not. A fresh conversation starts at `revision 0`; a plain chat is two
/// content commits (U unit-0, A head) → `revision 0 -> 2`. A subsequent
/// view-GET leaves `revision` at 2.
#[tokio::test]
async fn content_commit_bumps_revision_view_does_not() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool, "markers_a").await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    let (rev0, seen0, upd0) = get_markers(&pool, &conv_id).await;
    assert_eq!((rev0, seen0), (0, 0), "a fresh conversation starts at revision 0, seen 0");
    assert_eq!(upd0, "1970-01-01 00:00:00", "a fresh conversation's updated_at is the migration placeholder");

    // A plain chat is two content commits (U unit-0, A head) → revision 0 -> 2.
    // Fresh conversation → no branching points → empty bvcv.
    chat(&client, &base_url, &conv_id, "hello", &serde_json::json!({})).await;
    let (rev1, seen1, upd1) = get_markers(&pool, &conv_id).await;
    assert_eq!(rev1, 2, "a plain chat (two content commits) raises revision 0 -> 2");
    assert_eq!(seen1, 0, "no view-GET has happened, so last_seen_revision stays 0");
    assert_ne!(upd1, "1970-01-01 00:00:00", "the content commit bumped updated_at off the placeholder: {upd1}");

    // A view-GET is the seen-mark, NOT a content commit — it must not bump
    // `revision` (it does bump `last_seen_revision`, pinned in seen_mark_flow).
    let (status, _body) = view_get(&client, &base_url, &conv_id).await;
    assert_eq!(status.as_u16(), 200, "the view-GET succeeds: {status}");
    let (rev2, _seen2, _upd2) = get_markers(&pool, &conv_id).await;
    assert_eq!(rev2, 2, "a view-GET does NOT bump revision (it is a seen-mark, not a content commit)");
}

/// (b) The seen-mark flow, node-level (plan 0124 Inc 1 re-base): per-node
/// `unseen` is true after a content commit, and a view-GET marks the viewed
/// path's nodes seen — `just_seen` carries exactly the newly-marked path
/// nodes in path (root→leaf) order, the path rows report `unseen: false`, and
/// the list item's `unseen` (any node unseen) clears. A further commit
/// re-raises it, and the second view-GET marks ONLY the new path nodes (the
/// first run's nodes are already seen → no flicker). The view-GET response
/// also carries the conversation-level `last_seen_revision` and `updated_at`.
#[tokio::test]
async fn seen_mark_flow() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool, "markers_b").await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // A content commit (chat) → every node is unseen (revision 0 -> 2 > last_seen 0).
    // Fresh conversation → empty bvcv. Capture the U and A node ids: after this
    // chat the U node is a branching point (its child is the run head A at
    // variant 1), so the NEXT chat must carry `branch_viewed_child_variant:
    // {U: 1}`, exactly as the frontend would.
    let first = chat(&client, &base_url, &conv_id, "hello", &serde_json::json!({})).await;
    let new_messages = first["new_messages"].as_array().expect("new_messages is an array");
    assert_eq!(new_messages.len(), 2, "a plain chat yields U + A: {first}");
    let u1_id = new_messages[0]["id"].as_str().expect("U id is a string").to_string();
    let a1_id = new_messages[1]["id"].as_str().expect("A id is a string").to_string();
    assert_eq!(
        unseen_in_list(&client, &base_url, &conv_id).await,
        Some(true),
        "after a content commit, the conversation is unseen (both new nodes are unseen)"
    );

    // A view-GET is the seen-mark, scoped to the VIEWED PATH's nodes: it sets
    // `last_seen_revision := revision` on exactly [U1, A1]. The response
    // carries `just_seen` (S3), the per-node `unseen` flags, and the
    // conversation-level `last_seen_revision` + `updated_at`.
    let (status, body) = view_get(&client, &base_url, &conv_id).await;
    assert_eq!(status.as_u16(), 200, "the view-GET succeeds: {status}");
    assert_eq!(
        just_seen_of(&body),
        vec![u1_id.clone(), a1_id.clone()],
        "just_seen carries the viewed path's nodes in path (root→leaf) order: {body}"
    );
    assert!(!unseen_of(&body, &u1_id), "U1 is seen after the view-GET: {body}");
    assert!(!unseen_of(&body, &a1_id), "A1 is seen after the view-GET: {body}");
    assert_eq!(
        body["last_seen_revision"].as_i64(),
        Some(2),
        "the view-GET response carries the conversation-level last_seen_revision = revision (2)"
    );
    assert!(body.get("updated_at").is_some(), "the view-GET response carries updated_at: {body}");
    assert_eq!(
        unseen_in_list(&client, &base_url, &conv_id).await,
        Some(false),
        "after the seen-mark (view-GET), every node is seen → the list item is seen"
    );

    // A further content commit → the new nodes are unseen → the list item is
    // unseen again. The tree now has one branching point (U1 → A1 at variant
    // 1), so the request carries `branch_viewed_child_variant: {U1: 1}`.
    let bvcv = serde_json::json!({ u1_id.clone(): 1 });
    let second = chat(&client, &base_url, &conv_id, "world", &bvcv).await;
    let new_messages = second["new_messages"].as_array().expect("new_messages is an array");
    assert_eq!(new_messages.len(), 2, "the second plain chat yields U + A: {second}");
    let u2_id = new_messages[0]["id"].as_str().expect("U id is a string").to_string();
    let a2_id = new_messages[1]["id"].as_str().expect("A id is a string").to_string();
    assert_eq!(
        unseen_in_list(&client, &base_url, &conv_id).await,
        Some(true),
        "after a further content commit, the conversation is unseen again (the new nodes are unseen)"
    );

    // The second view-GET marks the viewed path [U1, A1, U2, A2] — but ONLY
    // the newly-unseen nodes (U2, A2) enter `just_seen`: a re-sync of an
    // already-seen prefix marks nothing (no flicker).
    let (status, body) = view_get(&client, &base_url, &conv_id).await;
    assert_eq!(status.as_u16(), 200, "the second view-GET succeeds: {status}");
    assert_eq!(
        just_seen_of(&body),
        vec![u2_id.clone(), a2_id.clone()],
        "just_seen carries ONLY the newly-marked path nodes (the seen prefix is not re-reported): {body}"
    );
    for id in [&u1_id, &a1_id, &u2_id, &a2_id] {
        assert!(!unseen_of(&body, id), "path node {id} is seen after the second view-GET: {body}");
    }
    assert_eq!(
        unseen_in_list(&client, &base_url, &conv_id).await,
        Some(false),
        "after the second seen-mark, every node is seen → the list item is seen"
    );
}

/// (c) Every list item carries the new marker fields, and the list is ordered
/// `updated_at DESC`. Two conversations are bumped ~1.1s apart (the wall clock
/// is second-precision, so the gap guarantees distinct seconds); the
/// later-bumped one (B) must appear before the earlier one (A), and the whole
/// list must be non-increasing in `updated_at`.
#[tokio::test]
async fn list_shape_and_ordering() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_a = pre_create_conversation(&pool, "markers_list_a").await;
    let conv_b = pre_create_conversation(&pool, "markers_list_b").await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_a);
    guard.track(&conv_b);

    // Bump A, wait past a second boundary, then bump B — so B's `updated_at`
    // is strictly later than A's (the wall clock is second-precision).
    chat(&client, &base_url, &conv_a, "hello a", &serde_json::json!({})).await;
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    chat(&client, &base_url, &conv_b, "hello b", &serde_json::json!({})).await;

    // The DB confirms B is strictly later than A (the ordering premise).
    let (_ra, _sa, upd_a) = get_markers(&pool, &conv_a).await;
    let (_rb, _sb, upd_b) = get_markers(&pool, &conv_b).await;
    assert!(upd_b > upd_a, "B's updated_at is strictly later than A's (the test premise): b={upd_b} a={upd_a}");

    let (_status, list) = get_parsed(&client, &format!("{base_url}/conversations")).await;
    let items = list.as_array().expect("the list is an array");
    assert!(!items.is_empty(), "the list is non-empty");

    // Shape: every item carries the full marker field set.
    for field in ["id", "title", "model_id", "kind", "unseen", "revision", "last_seen_revision", "updated_at"] {
        for item in items {
            assert!(item.get(field).is_some(), "every list item carries the {field} field: {item}");
        }
    }

    // Ordering: the list is non-increasing in updated_at (updated_at DESC).
    for pair in items.iter().zip(items.iter().skip(1)) {
        let a = pair.0["updated_at"].as_str().expect("item updated_at is a string");
        let b = pair.1["updated_at"].as_str().expect("item updated_at is a string");
        assert!(a >= b, "the list is ordered updated_at DESC: {a} should be >= {b}");
    }

    // The later-bumped conversation (B) appears before the earlier one (A).
    let idx_a = items.iter().position(|item| item["id"] == conv_a).expect("A is in the list");
    let idx_b = items.iter().position(|item| item["id"] == conv_b).expect("B is in the list");
    assert!(
        idx_b < idx_a,
        "B (the later content commit) appears before A in the updated_at DESC list: b@{idx_b} a@{idx_a}"
    );
}

/// (d) Opening a conversation (a view-GET) touches only `last_seen_revision`,
/// never `updated_at` — so the sort key is stable under viewing.
#[tokio::test]
async fn opening_does_not_bump_updated_at() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool, "markers_d").await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    chat(&client, &base_url, &conv_id, "hello", &serde_json::json!({})).await;
    let (rev1, _seen1, upd1) = get_markers(&pool, &conv_id).await;
    assert_ne!(upd1, "1970-01-01 00:00:00", "the chat bumped updated_at off the placeholder");

    // A view-GET (opening) marks it seen but must NOT bump `updated_at`.
    let (status, _body) = view_get(&client, &base_url, &conv_id).await;
    assert_eq!(status.as_u16(), 200, "the view-GET succeeds: {status}");

    let (rev2, seen2, upd2) = get_markers(&pool, &conv_id).await;
    assert_eq!(rev2, rev1, "opening does not change revision");
    assert_eq!(seen2, rev1, "opening sets last_seen_revision := revision (the seen-mark)");
    assert_eq!(
        upd2, upd1,
        "opening does NOT bump updated_at (the sort key is stable under viewing): before={upd1} after={upd2}"
    );
}

/// (e) An edit and a run-delete (each a content commit) each bump `revision` by
/// one. A plain chat takes a fresh conversation `0 -> 2` (U + A, with A the run
/// head at variant 1 under U); editing A takes it `2 -> 3`, and deleting A's run
/// takes it `3 -> 4`.
#[tokio::test]
async fn edit_and_delete_bump_revision() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool, "markers_e").await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    let resp = chat(&client, &base_url, &conv_id, "hello", &serde_json::json!({})).await;
    let new_messages = resp["new_messages"].as_array().expect("new_messages is an array");
    assert_eq!(new_messages.len(), 2, "a plain chat yields U + A: {resp}");
    let u_id = new_messages[0]["id"].as_str().expect("U id is a string").to_string();
    let a_id = new_messages[1]["id"].as_str().expect("A id is a string").to_string();

    let (rev_after_chat, _, _) = get_markers(&pool, &conv_id).await;
    assert_eq!(rev_after_chat, 2, "a plain chat raises revision 0 -> 2");

    // The dense bvcv: U has one child (A, variant 1) → {U: 1}; A is a leaf.
    let bvcv = serde_json::json!({ u_id: 1 });

    // Edit A (a content commit) → revision 2 -> 3.
    let edit_url = format!("{base_url}/conversations/{conv_id}/messages/{a_id}");
    let edit_body = serde_json::json!({ "content": "edited", "branch_viewed_child_variant": bvcv });
    let (status, body) = put_json_status(&client, &edit_url, &edit_body).await;
    assert_eq!(status.as_u16(), 200, "the edit succeeds: {body}");
    let (rev_after_edit, _, _) = get_markers(&pool, &conv_id).await;
    assert_eq!(rev_after_edit, 3, "an edit (a content commit) raises revision 2 -> 3");

    // Delete A's run (a content commit) → revision 3 -> 4.
    let delete_url = format!("{base_url}/conversations/{conv_id}/runs/r_{a_id}");
    let delete_body = serde_json::json!({ "branch_viewed_child_variant": bvcv, "delete_sibling_set": false });
    let (status, body) = delete_json_status(&client, &delete_url, &delete_body).await;
    assert_eq!(status.as_u16(), 200, "the run-delete succeeds: {body}");
    let (rev_after_delete, _, _) = get_markers(&pool, &conv_id).await;
    assert_eq!(rev_after_delete, 4, "a run-delete (a content commit) raises revision 3 -> 4");
}

/// (f) THE revisit-bug regression (plan 0124 Inc 3, core fix): a generation
/// completes on sibling B while the viewed path is the older sibling A. The
/// RE-OPEN (detail GET) must NOT mark the conversation seen — pre-0124 the
/// seen-mark was conversation-level, so the re-open would have cleared the dot
/// on content that was never viewed. Now the seen-mark is scoped to the viewed
/// path's nodes: the list dot PERSISTS across the re-open, B's generated nodes
/// stay `unseen: true`, and A's viewed-path nodes stay `unseen: false`.
/// Navigating to B via the public view API (`PUT /view`) clears B's nodes —
/// the dot clears only once B is actually viewed.
///
/// The root user node carries `[MOCK_HANG]` (scanned in the conversation's
/// FIRST user message — mock `first_user`), so every LLM call in this
/// conversation hangs 3s. The test reads the U message line (committed and
/// relayed BEFORE the LLM call) to place itself deterministically inside the
/// hang window, then navigates to A mid-generation — exactly the frontend
/// scenario: the user clicks back to the older sibling while the generation on
/// B is still in flight.
#[tokio::test]
async fn revisit_generation_unseen_persists_across_reopen() {
    // root_user → {A (variant 1), B (variant 2)}; grow's terminal-sync GET
    // viewed the last edit's path [root_user, B] → those nodes are seen; A is
    // unseen. The stored dense map is {root_user: 2}.
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("markers_revisit")
                .root_user("[MOCK_HANG] root question")
                .root_assy("mock A")
                .branch(BranchOp { target: "$root_assistant", assy: "$B", tools: vec![] }),
        )
        .await;
    let conv_id = forest.first_conv_id();
    let ctx = forest.branches.get(&conv_id).expect("the grown conversation has a branch context");
    let root_user_id = ctx.require_id("$root_user");
    let a_id = ctx.require_id("$root_assistant");
    let b_id = ctx.require_id("$B");
    let client = &forest.client;
    let base_url = &forest.base_url;

    // Sanity: after grow, the dot is carried by A alone (root_user and B were
    // marked seen by grow's terminal-sync GET).
    assert_eq!(
        unseen_in_list(client, base_url, &conv_id).await,
        Some(true),
        "after grow, the list dot is carried by the unviewed sibling A"
    );

    // Kick off the hang chat on B (the viewed path): bvcv {root_user: 2} —
    // exactly what the frontend sends from the current view.
    let mut resp = send_hang_chat(client, base_url, &conv_id, &serde_json::json!({ root_user_id.clone(): 2 })).await;
    let mut buf = Vec::new();

    // Line 1: the U node's message line (committed BEFORE the LLM call) —
    // reading it places us deterministically inside the 3s hang window, with
    // U2 committed and A2 not yet committed.
    let first_line = next_line(&mut resp, &mut buf).await.expect("the stream yields the U message line");
    assert_eq!(first_line["type"].as_str(), Some("message"), "line 1 is a message line: {first_line}");
    let u2_id = first_line["message"]["id"].as_str().expect("the U line carries the node id").to_string();
    assert_eq!(first_line["message"]["role"].as_str(), Some("user"), "line 1 is the U node: {first_line}");

    // Mid-generation, the user navigates to the OLDER sibling A (`PUT /view`,
    // the frontend's durable navigation surface — the endpoint is the subject
    // under test here, and no DSL edit op follows it). The tree at this moment
    // has exactly one branching point with children (root_user → {A:1, B:2};
    // U2 is a childless leaf), so the dense map is {root_user: 1}. A is unseen
    // (never viewed), so this call marks it: just_seen == [A].
    let (status, body) = put_view(client, base_url, &conv_id, &serde_json::json!({ root_user_id.clone(): 1 })).await;
    assert_eq!(status.as_u16(), 200, "the mid-generation view PUT succeeds: {body}");
    assert_eq!(
        body["branch_viewed_child_variant"],
        serde_json::json!({ root_user_id.clone(): 1 }),
        "the PUT echoes the persisted dense map: {body}"
    );
    assert_eq!(
        just_seen_of(&body),
        vec![a_id.clone()],
        "the view PUT marks the newly-viewed path's unseen node (A) seen in the same tx: {body}"
    );

    // Drain the stream to the FINAL line (the only type-less line — the
    // completion marker, the full ChatResponse): the generation on B
    // completes, committing A2 under U2 (B's path is now root_user → B → U2 →
    // A2, and U2 is a branching point with a child).
    let final_line = loop {
        let line = next_line(&mut resp, &mut buf).await.expect("the stream continues to the completion line");
        if line.get("type").is_none() {
            break line;
        }
    };
    let a2_id = final_line["assistant_message_id"]
        .as_str()
        .expect("the ChatResponse carries the assistant node id: {final_line}")
        .to_string();

    // RE-OPEN (the detail GET — the bug: pre-0124 this marked the WHOLE
    // conversation seen). The stored view is A (the mid-gen PUT), so the
    // GET's path is [root_user, A] — both already seen → just_seen is empty
    // (a re-sync on an unchanged path marks nothing new), and B's generated
    // nodes stay unseen. THIS is where the pre-0124 code cleared the dot on
    // unviewed content.
    let (status, body) = view_get(client, base_url, &conv_id).await;
    assert_eq!(status.as_u16(), 200, "the re-open detail GET succeeds: {status}");
    assert_eq!(
        unseen_in_list(client, base_url, &conv_id).await,
        Some(true),
        "CORE: the list dot PERSISTS across the re-open — the re-open must not mark unviewed generated content seen"
    );
    assert_eq!(
        just_seen_of(&body),
        Vec::<String>::new(),
        "the re-sync on the unchanged (already seen) path [root_user, A] marks nothing new: {body}"
    );
    assert!(!unseen_of(&body, &root_user_id), "root_user (viewed path) stays seen: {body}");
    assert!(!unseen_of(&body, &a_id), "A (the viewed sibling) stays seen: {body}");
    assert!(unseen_of(&body, &u2_id), "B's generated U node stays unseen across the re-open: {body}");
    assert!(unseen_of(&body, &a2_id), "B's generated A node stays unseen across the re-open: {body}");

    // Navigate to B via the public view API with the COMPLETE dense map (the
    // tree now has two branching points with children: root_user → {A:1, B:2}
    // and U2 → {A2:1}). This marks B's generated path [root_user, B, U2, A2]
    // seen — root_user and B are already seen (no-op), U2 and A2 are marked.
    let bvcv_to_b = serde_json::json!({ root_user_id.clone(): 2, u2_id.clone(): 1 });
    let (status, body) = put_view(client, base_url, &conv_id, &bvcv_to_b).await;
    assert_eq!(status.as_u16(), 200, "the view PUT to B succeeds: {body}");
    assert_eq!(body["branch_viewed_child_variant"], bvcv_to_b, "the PUT echoes the persisted dense map: {body}");
    assert_eq!(
        just_seen_of(&body),
        vec![u2_id.clone(), a2_id.clone()],
        "the view PUT marks B's generated path's unseen nodes (root→leaf order) seen: {body}"
    );

    // The dot clears once B is actually viewed: EVERY node of the
    // conversation is now seen (A by the mid-gen PUT, B's path by this one).
    let (status, body) = view_get(client, base_url, &conv_id).await;
    assert_eq!(status.as_u16(), 200, "the post-navigation detail GET succeeds: {status}");
    assert_eq!(just_seen_of(&body), Vec::<String>::new(), "the re-sync on an unchanged path marks nothing new: {body}");
    for id in [&root_user_id, &a_id, &b_id, &u2_id, &a2_id] {
        assert!(!unseen_of(&body, id), "node {id} is seen after navigating to B: {body}");
    }
    assert_eq!(
        unseen_in_list(client, base_url, &conv_id).await,
        Some(false),
        "every node is seen → the list dot is cleared"
    );
}

/// (g) A generation on the sibling being viewed: the viewed path's nodes end
/// `unseen: false` BY THE END of the generation, and the list dot is carried
/// by the UNVIEWED sibling alone — no false dot from the viewed generation
/// itself.
///
/// grow replays the whole scenario over the public API and finishes with its
/// terminal-sync GET (the last seen-mark) on the last edit's path
/// [root_user, B, U2, A2]. The assertion is deliberately terminal: no
/// mid-generation samples are taken, where a provisional/promotion
/// double-bump (branch flows) could legitimately show a transient dot — the
/// contract is that the dot is cleared by the end, not that it never appears.
#[tokio::test]
async fn viewed_branch_generation_stays_seen() {
    // root_user → {A (variant 1), B (variant 2)}; B → U2 → A2 (the chat on B).
    // grow's terminal-sync GET viewed [root_user, B, U2, A2] → every node of
    // that path is seen; A (the unviewed sibling) is the only unseen node.
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("markers_viewed_gen")
                .root_user("root question")
                .root_assy("mock A")
                .branch(BranchOp { target: "$root_assistant", assy: "$B", tools: vec![] })
                .chat(ChatOp { target: "$B", message: "why", user: "$u2", assy: "$a2", tools: vec![] }),
        )
        .await;
    let conv_id = forest.first_conv_id();
    let ctx = forest.branches.get(&conv_id).expect("the grown conversation has a branch context");
    let root_user_id = ctx.require_id("$root_user");
    let a_id = ctx.require_id("$root_assistant");
    let b_id = ctx.require_id("$B");
    let u2_id = ctx.require_id("$u2");
    let a2_id = ctx.require_id("$a2");
    let client = &forest.client;
    let base_url = &forest.base_url;

    // The detail GET (a re-sync on the unchanged, already-seen path): no new
    // marks → just_seen is empty (no false S3 border), the viewed path's rows
    // report unseen: false, and only A carries the dot.
    let (status, body) = view_get(client, base_url, &conv_id).await;
    assert_eq!(status.as_u16(), 200, "the detail GET succeeds: {status}");
    assert_eq!(
        just_seen_of(&body),
        Vec::<String>::new(),
        "the re-sync on the unchanged (already seen) path marks nothing new: {body}"
    );
    for id in [&root_user_id, &b_id, &u2_id, &a2_id] {
        assert!(
            !unseen_of(&body, id),
            "viewed-path node {id} ends unseen: false by the end of the generation (no false dot from the viewed generation): {body}"
        );
    }
    assert!(unseen_of(&body, &a_id), "the unviewed sibling A alone is still unseen: {body}");
    assert_eq!(
        unseen_in_list(client, base_url, &conv_id).await,
        Some(true),
        "the list dot is true — carried by A alone, not by the viewed generation"
    );
}

/// (h) `PUT /view` marks the newly-viewed path seen in the SAME transaction
/// (plan 0124 Inc 1, axis A1: the bvcv change IS the seen event): navigating
/// to an unviewed sibling via the public view API — the response's
/// `just_seen` carries that sibling's nodes, and the subsequent detail GET
/// reports them `unseen: false`.
#[tokio::test]
async fn put_view_marks_new_path_seen() {
    // root_user → {A (variant 1, unseen), B (variant 2, seen by grow's
    // terminal-sync GET on [root_user, B])}; stored dense map {root_user: 2}.
    let forest = Forest::fresh()
        .await
        .grow(TreeSpec::new("markers_put_view").root_user("root question").root_assy("mock A").branch(BranchOp {
            target: "$root_assistant",
            assy: "$B",
            tools: vec![],
        }))
        .await;
    let conv_id = forest.first_conv_id();
    let ctx = forest.branches.get(&conv_id).expect("the grown conversation has a branch context");
    let root_user_id = ctx.require_id("$root_user");
    let a_id = ctx.require_id("$root_assistant");
    let b_id = ctx.require_id("$B");
    let client = &forest.client;
    let base_url = &forest.base_url;

    assert_eq!(
        unseen_in_list(client, base_url, &conv_id).await,
        Some(true),
        "after grow, the list dot is carried by the unviewed sibling A"
    );

    // Navigate to A via the public view API: the COMPLETE dense map is
    // {root_user: 1} (root_user is the only branching point with children).
    // The mark joins the same transaction: root_user is already seen (no-op),
    // A is unseen → marked → just_seen == [A].
    let (status, body) = put_view(client, base_url, &conv_id, &serde_json::json!({ root_user_id.clone(): 1 })).await;
    assert_eq!(status.as_u16(), 200, "the view PUT succeeds: {body}");
    assert_eq!(
        body["branch_viewed_child_variant"],
        serde_json::json!({ root_user_id.clone(): 1 }),
        "the PUT echoes the persisted dense map: {body}"
    );
    assert_eq!(
        just_seen_of(&body),
        vec![a_id.clone()],
        "the PUT response's just_seen carries the newly-viewed sibling's nodes (same-tx mark): {body}"
    );

    // The subsequent detail GET reports A `unseen: false` — and the re-sync
    // on the unchanged path marks nothing new. Every node is now seen
    // (A by the PUT, B by grow's terminal sync) → the list dot clears.
    let (status, body) = view_get(client, base_url, &conv_id).await;
    assert_eq!(status.as_u16(), 200, "the detail GET succeeds: {status}");
    assert_eq!(
        just_seen_of(&body),
        Vec::<String>::new(),
        "the re-sync on the unchanged path marks nothing new: {body}"
    );
    assert!(!unseen_of(&body, &root_user_id), "root_user is seen: {body}");
    assert!(!unseen_of(&body, &a_id), "A is seen after the view PUT: {body}");
    assert!(!unseen_of(&body, &b_id), "B (seen by grow's terminal sync) stays seen: {body}");
    assert_eq!(
        unseen_in_list(client, base_url, &conv_id).await,
        Some(false),
        "every node is seen → the list dot is cleared"
    );
}

/// (i) `PUT /view`'s response carries the conversation-level `unseen`
/// (plan 0124 Inc 4): the SAME any-node-unseen derivation as the list
/// projection (an `EXISTS` over the nodes), computed in the PUT's own
/// transaction AFTER its seen-mark — the post-mark state the frontend applies
/// to its sidebar entry and compass cache without re-fetching. The clearing
/// navigation sequence (the user's ◀/▶ bug scenario) pins the contract step
/// by step: `unseen` stays `true` while unviewed siblings remain, flips to
/// `false` on the PUT that marks the last unseen node, and agrees with the
/// list projection at every step.
#[tokio::test]
async fn put_view_response_carries_conversation_unseen() {
    // root_user → {A (variant 1, unseen), B (variant 2)}; B → U2 →
    // {A2 (variant 1, unseen), A3 (variant 2)}. grow's terminal-sync GET
    // viewed the last edit's path [root_user, B, U2, A3] → A and A2 are the
    // two unseen nodes; the stored dense map is {root_user: 2, U2: 2}.
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("markers_put_view_unseen")
                .root_user("root question")
                .root_assy("mock A")
                .branch(BranchOp { target: "$root_assistant", assy: "$B", tools: vec![] })
                .chat(ChatOp { target: "$B", message: "why", user: "$u2", assy: "$a2", tools: vec![] })
                .branch(BranchOp { target: "$a2", assy: "$a3", tools: vec![] }),
        )
        .await;
    let conv_id = forest.first_conv_id();
    let ctx = forest.branches.get(&conv_id).expect("the grown conversation has a branch context");
    let root_user_id = ctx.require_id("$root_user");
    let a_id = ctx.require_id("$root_assistant");
    let b_id = ctx.require_id("$B");
    let u2_id = ctx.require_id("$u2");
    let a2_id = ctx.require_id("$a2");
    let a3_id = ctx.require_id("$a3");
    let client = &forest.client;
    let base_url = &forest.base_url;

    // Sanity: after grow, the dot is carried by the two unviewed siblings.
    assert_eq!(
        unseen_in_list(client, base_url, &conv_id).await,
        Some(true),
        "after grow, the list dot is carried by the unviewed siblings A and A2"
    );

    // The initial detail GET (the open): the stored view is [root_user, B,
    // U2, A3] (grow's terminal sync) — an unchanged, already-seen path →
    // nothing new is marked, and the per-node flags confirm the premise.
    let (status, body) = view_get(client, base_url, &conv_id).await;
    assert_eq!(status.as_u16(), 200, "the initial detail GET succeeds: {status}");
    assert_eq!(
        just_seen_of(&body),
        Vec::<String>::new(),
        "the re-sync on the unchanged (already seen) path marks nothing new: {body}"
    );
    assert!(unseen_of(&body, &a_id), "A (unviewed sibling) is unseen: {body}");
    assert!(unseen_of(&body, &a2_id), "A2 (unviewed sibling) is unseen: {body}");
    assert!(!unseen_of(&body, &root_user_id), "root_user (viewed path) is seen: {body}");
    assert!(!unseen_of(&body, &b_id), "B (viewed path) is seen: {body}");
    assert!(!unseen_of(&body, &u2_id), "U2 (viewed path) is seen: {body}");
    assert!(!unseen_of(&body, &a3_id), "A3 (viewed path) is seen: {body}");

    // Step 1 — navigate to the first unviewed sibling A via the public view
    // API: the COMPLETE dense map is {root_user: 1, U2: 2} (U2 keeps its
    // stored variant — navigating to A does not re-point U2). The mark joins
    // the same tx: root_user is already seen (no-op), A is unseen → marked
    // → just_seen == [A]. A2 is STILL unseen → the response's `unseen` must
    // be `true` (the post-mark state), and the list projection agrees.
    let (status, body) =
        put_view(client, base_url, &conv_id, &serde_json::json!({ root_user_id.clone(): 1, u2_id.clone(): 2 })).await;
    assert_eq!(status.as_u16(), 200, "the view PUT to A succeeds: {body}");
    assert_eq!(
        body["branch_viewed_child_variant"],
        serde_json::json!({ root_user_id.clone(): 1, u2_id.clone(): 2 }),
        "the PUT echoes the persisted dense map: {body}"
    );
    assert_eq!(
        just_seen_of(&body),
        vec![a_id.clone()],
        "the PUT response's just_seen carries the newly-viewed sibling A (same-tx mark): {body}"
    );
    assert!(
        conversation_unseen_of(&body),
        "post-mark, A2 is still unseen → the response's conversation-level unseen stays true: {body}"
    );
    assert_eq!(
        unseen_in_list(client, base_url, &conv_id).await,
        Some(true),
        "the list projection agrees: A2 is still unseen"
    );

    // Step 2 — navigate to the second unviewed sibling A2: the COMPLETE dense
    // map is {root_user: 2, U2: 1}. root_user, B, U2 are already seen
    // (no-ops), A2 is unseen → marked → just_seen == [A2]. EVERY node is now
    // seen → the response's `unseen` flips to `false`, and the list
    // projection agrees.
    let (status, body) =
        put_view(client, base_url, &conv_id, &serde_json::json!({ root_user_id.clone(): 2, u2_id.clone(): 1 })).await;
    assert_eq!(status.as_u16(), 200, "the view PUT to A2 succeeds: {body}");
    assert_eq!(
        body["branch_viewed_child_variant"],
        serde_json::json!({ root_user_id.clone(): 2, u2_id.clone(): 1 }),
        "the PUT echoes the persisted dense map: {body}"
    );
    assert_eq!(
        just_seen_of(&body),
        vec![a2_id.clone()],
        "the PUT response's just_seen carries the last unseen node A2 (same-tx mark): {body}"
    );
    assert!(
        !conversation_unseen_of(&body),
        "post-mark, every node is seen → the response's conversation-level unseen is false: {body}"
    );
    assert_eq!(
        unseen_in_list(client, base_url, &conv_id).await,
        Some(false),
        "the list projection agrees: every node is seen → the dot is cleared"
    );

    // A re-sync on the unchanged (fully seen) path marks nothing new — the
    // response's `unseen` stays false and `just_seen` stays empty (no
    // false-positive re-marking).
    let (status, body) =
        put_view(client, base_url, &conv_id, &serde_json::json!({ root_user_id.clone(): 2, u2_id.clone(): 1 })).await;
    assert_eq!(status.as_u16(), 200, "the re-sync view PUT succeeds: {body}");
    assert_eq!(just_seen_of(&body), Vec::<String>::new(), "the re-sync on an unchanged path marks nothing new: {body}");
    assert!(!conversation_unseen_of(&body), "the re-sync's conversation-level unseen stays false: {body}");
}

/// (j) 0124 Inc 6 — mid-generation, a view PUT to the GENERATING variant
/// reports the in-progress nodes in `just_seen`: the WIRE stays raw DB truth
/// (no suppression). The frontend's live-run guard (`justSeenCardIds` in
/// tree.js) is what declines to border a live run; the backend's `just_seen`
/// is the unseen→seen transition set, computed from the DB with no knowledge
/// of whether a generation is in flight. Mid-generation, the generating
/// variant's anchor user node (U2) has just been committed (unit 0) and is
/// still unseen — a view PUT on the generating path marks it, and `just_seen`
/// carries it. (The chat flow has NO provisional node mid-flight — provisional
/// is a branch-flow artifact — so the in-progress node is the anchor U node.)
#[tokio::test]
async fn mid_generation_put_view_reports_live_nodes_raw() {
    // root_user → {A (variant 1, unseen), B (variant 2)}; grow's terminal-sync
    // GET viewed [root_user, B] → root_user and B are seen; A is unseen. The
    // stored dense map is {root_user: 2}.
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("markers_mid_gen_put")
                .root_user("[MOCK_HANG] root question")
                .root_assy("mock A")
                .branch(BranchOp { target: "$root_assistant", assy: "$B", tools: vec![] }),
        )
        .await;
    let conv_id = forest.first_conv_id();
    let ctx = forest.branches.get(&conv_id).expect("the grown conversation has a branch context");
    let root_user_id = ctx.require_id("$root_user");
    let client = &forest.client;
    let base_url = &forest.base_url;

    // Kick off the hang chat on B (the generating variant): bvcv {root_user: 2}
    // — exactly what the frontend sends from the current view.
    let mut resp = send_hang_chat(client, base_url, &conv_id, &serde_json::json!({ root_user_id.clone(): 2 })).await;
    let mut buf = Vec::new();

    // Line 1: the U node's message line (committed BEFORE the LLM call) —
    // reading it places us deterministically inside the 3s hang window, with
    // U2 committed (unseen) and A2 not yet committed.
    let first_line = next_line(&mut resp, &mut buf).await.expect("the stream yields the U message line");
    assert_eq!(first_line["type"].as_str(), Some("message"), "line 1 is a message line: {first_line}");
    let u2_id = first_line["message"]["id"].as_str().expect("the U line carries the node id").to_string();
    assert_eq!(first_line["message"]["role"].as_str(), Some("user"), "line 1 is the U node: {first_line}");

    // Mid-generation, a view PUT to the GENERATING variant's path. The tree at
    // this moment has exactly one branching point with children (root_user →
    // {A:1, B:2}; U2 is a childless leaf), so the dense map is {root_user: 2}.
    // root_user and B are already seen (no-op); U2 is unseen (just committed in
    // unit 0) → marked → just_seen == [U2]. THIS is the wire's raw DB truth:
    // the backend reports the live anchor node in just_seen (no suppression —
    // the frontend's live-run guard is what declines to border it).
    let (status, body) = put_view(client, base_url, &conv_id, &serde_json::json!({ root_user_id.clone(): 2 })).await;
    assert_eq!(status.as_u16(), 200, "the mid-generation view PUT to the generating variant succeeds: {body}");
    assert_eq!(
        body["branch_viewed_child_variant"],
        serde_json::json!({ root_user_id.clone(): 2 }),
        "the PUT echoes the persisted dense map: {body}"
    );
    assert_eq!(
        just_seen_of(&body),
        vec![u2_id.clone()],
        "the WIRE reports the live anchor user node (U2) in just_seen — raw DB truth, no suppression: {body}"
    );

    // Drain the stream to the FINAL line (the generation completes) so no live
    // generation is left dangling; the Forest teardown drops the conversation.
    loop {
        let line = next_line(&mut resp, &mut buf).await.expect("the stream continues to the completion line");
        if line.get("type").is_none() {
            break;
        }
    }
}

/// (k) 0124 Inc 6 — the terminal cycle (the frontend's `onGenerationTerminal`
/// → `persistViewNow` + `syncConversation` analog): when the generation
/// finishes, the terminal view PUT reports the JUST-COMMITTED node in
/// `just_seen` (the "just-revealed signal"), and the immediately-following
/// view GET is a no-op re-sync (`just_seen == []`). The WIRE carries the
/// just-committed node — the frontend's live-run guard (the generation bits
/// are cleared only AFTER these two awaits) is what suppresses the flash, not
/// the backend.
#[tokio::test]
async fn terminal_put_view_consumes_just_revealed_signal() {
    // root_user → {A (variant 1, unseen), B (variant 2)}; grow's terminal-sync
    // GET viewed [root_user, B] → root_user and B are seen; A is unseen. The
    // stored dense map is {root_user: 2}.
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("markers_term_put")
                .root_user("[MOCK_HANG] root question")
                .root_assy("mock A")
                .branch(BranchOp { target: "$root_assistant", assy: "$B", tools: vec![] }),
        )
        .await;
    let conv_id = forest.first_conv_id();
    let ctx = forest.branches.get(&conv_id).expect("the grown conversation has a branch context");
    let root_user_id = ctx.require_id("$root_user");
    let b_id = ctx.require_id("$B");
    let client = &forest.client;
    let base_url = &forest.base_url;

    // Kick off the hang chat on B (the generating variant).
    let mut resp = send_hang_chat(client, base_url, &conv_id, &serde_json::json!({ root_user_id.clone(): 2 })).await;
    let mut buf = Vec::new();

    // Line 1: the U node's message line — reading it places us inside the hang
    // window (U2 committed, unseen; A2 not yet committed).
    let first_line = next_line(&mut resp, &mut buf).await.expect("the stream yields the U message line");
    let u2_id = first_line["message"]["id"].as_str().expect("the U line carries the node id").to_string();

    // Mid-generation, a view PUT to the generating variant marks U2 seen
    // (just_seen == [U2]) — so the terminal PUT below reports ONLY the
    // just-committed A2, isolating the "just-revealed signal".
    let (status, body) = put_view(client, base_url, &conv_id, &serde_json::json!({ root_user_id.clone(): 2 })).await;
    assert_eq!(status.as_u16(), 200, "the mid-generation view PUT succeeds: {body}");
    assert_eq!(just_seen_of(&body), vec![u2_id.clone()], "U2 (unseen, just committed) is marked: {body}");

    // Let the generation finish: drain to the FINAL line (the completion
    // marker, the full ChatResponse). A2 is now committed under U2 — the tree
    // is root_user → B → U2 → A2, and U2 is a branching point with a child
    // (A2, variant 1). A2 is unseen (just committed, never viewed).
    let final_line = loop {
        let line = next_line(&mut resp, &mut buf).await.expect("the stream continues to the completion line");
        if line.get("type").is_none() {
            break line;
        }
    };
    let a2_id = final_line["assistant_message_id"]
        .as_str()
        .expect("the ChatResponse carries the assistant node id: {final_line}")
        .to_string();

    // The TERMINAL cycle's view PUT (the frontend's persistViewNow on
    // onGenerationTerminal): the COMPLETE dense map is {root_user: 2, U2: 1}
    // (U2 is now a branching point with child A2:1). root_user, B, and U2 are
    // already seen (no-ops); A2 is unseen (just committed) → marked →
    // just_seen == [A2]. THE WIRE carries the just-committed node — the
    // just-revealed signal (the frontend's live-run guard suppresses the flash
    // because the generation bits are cleared only AFTER this await).
    let (status, body) =
        put_view(client, base_url, &conv_id, &serde_json::json!({ root_user_id.clone(): 2, u2_id.clone(): 1 })).await;
    assert_eq!(status.as_u16(), 200, "the terminal view PUT succeeds: {body}");
    assert_eq!(
        body["branch_viewed_child_variant"],
        serde_json::json!({ root_user_id.clone(): 2, u2_id.clone(): 1 }),
        "the PUT echoes the persisted dense map: {body}"
    );
    assert_eq!(
        just_seen_of(&body),
        vec![a2_id.clone()],
        "the WIRE reports the just-committed node (A2) in just_seen — the just-revealed signal: {body}"
    );

    // The immediately-following view GET (the frontend's syncConversation): a
    // re-sync on the unchanged, now-fully-seen path marks nothing new →
    // just_seen is EMPTY (the signal is consumed). Every path node is seen.
    let (status, body) = view_get(client, base_url, &conv_id).await;
    assert_eq!(status.as_u16(), 200, "the post-terminal detail GET succeeds: {status}");
    assert_eq!(
        just_seen_of(&body),
        Vec::<String>::new(),
        "the follow-up GET is a no-op re-sync — the just-revealed signal is consumed: {body}"
    );
    assert!(!unseen_of(&body, &root_user_id), "root_user is seen: {body}");
    assert!(!unseen_of(&body, &b_id), "B (viewed path) is seen: {body}");
    assert!(!unseen_of(&body, &u2_id), "U2 is seen (mid-gen PUT): {body}");
    assert!(!unseen_of(&body, &a2_id), "A2 is seen (terminal PUT): {body}");
}
