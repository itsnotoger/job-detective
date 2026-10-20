//! Plan 0111 Inc 3 — the `conversations` marker columns (D4): the `revision`
//! content counter, the `last_seen_revision` seen-mark, and the `updated_at`
//! sort key.
//!
//! These tests drive the PUBLIC API exactly as a frontend user would — raw
//! HTTP + DB inspection, mirroring `run_continuation` — and pin the marker
//! contract:
//!
//! - `content_commit_bumps_revision_view_does_not`: a chat (a content commit)
//!   raises `revision`, while a view-GET (the seen-mark) does not.
//! - `seen_mark_flow`: `unseen` is true after a content commit, false after a
//!   view-GET (which sets `last_seen_revision := revision`), and true again
//!   after a further commit. The view-GET response carries `last_seen_revision`
//!   and `updated_at`.
//! - `list_shape_and_ordering`: every list item carries the new fields
//!   (`unseen`, `revision`, `last_seen_revision`, `updated_at`), and the list
//!   is ordered `updated_at DESC`.
//! - `opening_does_not_bump_updated_at`: opening (a view-GET) touches only
//!   `last_seen_revision`, never `updated_at` — so the sort key is stable
//!   under viewing.
//! - `edit_and_delete_bump_revision`: an edit and a run-delete (each a content
//!   commit) each bump `revision` by one.
//!
//! A plain chat (no tools, no `[MOCK_*]` markers) is a plain-text A node, so
//! the run is U (unit 0) + A (the head): two content commits. A fresh
//! conversation starts at `revision 0`, so a plain chat takes it `0 -> 2`.
//! `updated_at` is the wall clock `datetime('now')` (second precision, stored
//! as "YYYY-MM-DD HH:MM:SS"), so ordering tests bump two conversations
//! ~1.1s apart to guarantee distinct seconds.

use reqwest::Client;
use sqlx::sqlite::SqlitePool;

use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_db_pool, get_parsed, post_run, put_json_status,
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

/// Delete the conversation, its messages, and any linked applications (via the
/// `conversation_applications` m2m). Robust to a partial run — it deletes
/// whatever exists, leaving no orphans.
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
/// `ConversationWithMessages` (which carries `last_seen_revision` +
/// `updated_at`).
async fn view_get(client: &Client, base_url: &str, conv_id: &str) -> (reqwest::StatusCode, serde_json::Value) {
    get_parsed(client, &format!("{base_url}/conversations/{conv_id}")).await
}

/// The `unseen` flag for a conversation in the `GET /conversations` list
/// (`None` if the conversation is absent — a bug in its own right).
async fn unseen_in_list(client: &Client, base_url: &str, conv_id: &str) -> Option<bool> {
    let (_status, list) = get_parsed(client, &format!("{base_url}/conversations")).await;
    list.as_array()
        .expect("the list is an array")
        .iter()
        .find(|item| item["id"] == conv_id)
        .map(|item| item["unseen"].as_bool().expect("the item's unseen field is a bool"))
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

    cleanup_conversation_and_apps(&pool, &conv_id).await;
}

/// (b) The seen-mark flow: `unseen` is true after a content commit, false
/// after a view-GET (which sets `last_seen_revision := revision`), and true
/// again after a further commit. The view-GET response carries
/// `last_seen_revision` and `updated_at`.
#[tokio::test]
async fn seen_mark_flow() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool, "markers_b").await;

    // A content commit (chat) → unseen becomes true (revision 0 -> 2 > last_seen 0).
    // Fresh conversation → empty bvcv. Capture the U node id: after this chat
    // the U node is a branching point (its child is the run head A at variant
    // 1), so the NEXT chat must carry `branch_viewed_child_variant: {U: 1}`,
    // exactly as the frontend would.
    let first = chat(&client, &base_url, &conv_id, "hello", &serde_json::json!({})).await;
    let u1_id = first["new_messages"][0]["id"].as_str().expect("U id is a string").to_string();
    assert_eq!(
        unseen_in_list(&client, &base_url, &conv_id).await,
        Some(true),
        "after a content commit, the conversation is unseen"
    );

    // A view-GET is the seen-mark: it sets `last_seen_revision := revision`, so
    // unseen becomes false. The response carries `last_seen_revision` + `updated_at`.
    let (status, body) = view_get(&client, &base_url, &conv_id).await;
    assert_eq!(status.as_u16(), 200, "the view-GET succeeds: {status}");
    assert_eq!(
        body["last_seen_revision"].as_i64(),
        Some(2),
        "the view-GET response carries last_seen_revision = revision (2)"
    );
    assert!(body.get("updated_at").is_some(), "the view-GET response carries updated_at: {body}");
    assert_eq!(
        unseen_in_list(&client, &base_url, &conv_id).await,
        Some(false),
        "after the seen-mark (view-GET), the conversation is seen"
    );

    // A further content commit → unseen becomes true again (revision 2 -> 4 > last_seen 2).
    // The tree now has one branching point (U1 → A1 at variant 1), so the
    // request carries `branch_viewed_child_variant: {U1: 1}`.
    let bvcv = serde_json::json!({ u1_id: 1 });
    chat(&client, &base_url, &conv_id, "world", &bvcv).await;
    assert_eq!(
        unseen_in_list(&client, &base_url, &conv_id).await,
        Some(true),
        "after a further content commit, the conversation is unseen again"
    );

    cleanup_conversation_and_apps(&pool, &conv_id).await;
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

    cleanup_conversation_and_apps(&pool, &conv_a).await;
    cleanup_conversation_and_apps(&pool, &conv_b).await;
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

    cleanup_conversation_and_apps(&pool, &conv_id).await;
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

    cleanup_conversation_and_apps(&pool, &conv_id).await;
}
