//! Application staleness, end to end, through the public API. The model
//! stamps a read marker when it fetches an application
//! (`@@jd-app <id> read observed:<n>`); when the application's revision
//! later advances past what the model observed, a synthetic staleness notice
//! (`@@jd-app <id> notice observed:<n> notified:<m>`) is persisted —
//! driving the mock to re-fetch in the chat flow and opening the new run in
//! the branch flow.
//!
//! Plan provenance: 0043 Inc 7a (the chat-flow staleness round trip), 0043
//! Inc 7c (branch-parent transparency through a notice), 0078 B (the
//! branch-flow staleness notice), 0078 Inc 4 (the `update_application` write
//! guard), 0078 F4 (deleting noticed runs), 0081 (notice placement: the
//! notice hangs off the U node, above the run head).
//!
//! Driven entirely through the **public HTTP API** — exactly what a frontend
//! user would do, no DSL, no shortcuts. Layout: `refetch` (the chat-flow
//! staleness round trip), `chat_notice_ops` (branch-parent transparency +
//! the write guard), `branch_flow` (the branch-flow staleness notice),
//! `fork_and_delete` (forking a noticed path, deleting noticed runs). The
//! shared helpers live here, in the module.

mod branch_flow;
mod chat_notice_ops;
mod fork_and_delete;
mod refetch;

use std::str::FromStr;

// Re-exports so child modules' `use super::*` reliably sees these:
pub(crate) use reqwest::{Client, StatusCode};
pub(crate) use serde_json::{json, Value};
pub(crate) use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_parsed, post_json_status,
    put_json_status, validate,
};

/// The first node in a `new_messages` array whose `content_type` equals
/// `kind` — panics with the full payload when absent (no silent default).
fn node_by_content_type(new_messages: &Value, kind: &str, where_msg: &str) -> Value {
    let arr = new_messages.as_array().unwrap_or_else(|| {
        panic!("{where_msg}: new_messages is not an array: {new_messages}")
    });
    arr.iter()
        .find(|n| n["content_type"] == json!(kind))
        .cloned()
        .unwrap_or_else(|| {
            panic!("{where_msg}: no node with content_type {kind}: {new_messages}")
        })
}

/// The first content block of `block_type` inside a node's decoded `content`
/// array — panics with the full node when absent (no silent default).
fn block_of_type(node: &Value, block_type: &str, where_msg: &str) -> Value {
    let content = node["content"]
        .as_array()
        .unwrap_or_else(|| panic!("{where_msg}: node content is not an array: {node}"));
    content
        .iter()
        .find(|b| b["type"] == json!(block_type))
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "{where_msg}: no {block_type} block in the node's content: {node}"
            )
        })
}

/// The `text` of the node's Text block (panics on shape drift).
fn text_block_text(node: &Value, where_msg: &str) -> String {
    block_of_type(node, "text", where_msg)["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{where_msg}: the text block carries no text string: {node}"))
        .to_string()
}

/// Create the test application through the public POST (a freshly created row
/// starts at revision 1) and return its id. The POST returns a lean body (the
/// id only).
async fn create_app(client: &Client, base_url: &str) -> String {
    let (status, create_text) = post_json_status(
        client,
        &format!("{base_url}/applications"),
        &json!({ "company": "Acme", "job_title": "Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {create_text}");
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    created["id"]
        .as_str()
        .expect("the create response carries an id")
        .to_string()
}

/// Chat turn 1 of a fresh conversation driven by the `[MOCK_APP_REFETCH:
/// <app_id>]` marker: the mock fetches the application (stamping the read
/// marker at revision 1). Returns `(conv_id, a1_id, the full turn-1 response
/// body)` — the dense `branch_viewed_child_variant` map for turn 2 lives in
/// it, so the caller syncs it verbatim.
async fn turn1_refetch(client: &Client, base_url: &str, app_id: &str) -> (String, String, Value) {
    let (status, turn1_text) = post_json_status(
        client,
        &format!("{base_url}/"),
        &json!({
            "message": format!("[MOCK_APP_REFETCH: {app_id}] show me this application"),
            "tools": ["get_application"],
            "model_id": "test-model",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {turn1_text}");
    let turn1: Value = serde_json::from_str(&turn1_text).expect("turn 1 body is JSON");
    let conv_id = turn1["conversation_id"]
        .as_str()
        .expect("turn 1 carries a conversation_id")
        .to_string();
    let a1_id = turn1["assistant_message_id"]
        .as_str()
        .expect("turn 1 carries an assistant_message_id")
        .to_string();
    (conv_id, a1_id, turn1)
}

/// Assert the turn-1 fetch stamped the read marker at revision 1 (the
/// `@@jd-app <id> read observed:1` line in the turn-1 tool_result content).
fn assert_turn1_read_marker(turn1: &Value, app_id: &str) {
    let new_messages1 = &turn1["new_messages"];
    let tool_result1 = node_by_content_type(new_messages1, "tool_result", "turn 1");
    let tr1_block = block_of_type(&tool_result1, "tool_result", "turn 1 tool_result node");
    let tr1_content = tr1_block["content"]
        .as_str()
        .expect("the turn-1 tool_result carries its content string");
    assert!(
        tr1_content.contains(&format!("@@jd-app {app_id} read observed:1")),
        "the turn-1 fetch stamps the read marker at revision 1: {tr1_content}"
    );
}

/// Bump the application to revision 2 through the public PUT (job_title →
/// "Senior Backend Engineer"), then read the row back and assert the revision
/// advanced.
async fn put_bump_rev2(client: &Client, base_url: &str, app_id: &str) {
    let (status, put_text) = put_json_status(
        client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({ "job_title": "Senior Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {put_text}");
    let (status, row) = get_parsed(client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(
        row["revision"],
        json!(2),
        "the PUT must bump the revision to 2: {row}"
    );
}

/// A drop guard that deletes every conversation a test created (including
/// forked copies — they are separate `conversations` rows) when the test ends,
/// whether it succeeded or failed.
///
/// The suite runs against the production DB (`./data`), and the chat / branch /
/// fork requests these tests make leave behind `conversations` rows (and their
/// `conversation_messages` rows). Each test registers the conversation ids it
/// brings into existence through [`ConversationCleanup::track`], and this
/// guard deletes them directly from the database at drop time — the same
/// house pattern as `Forest::drop` in `testkit/forest.rs`.
///
/// `Drop` is synchronous, but the deletes are async. A fresh runtime cannot be
/// `block_on`-ed on the test's own thread — the test already runs inside a
/// `#[tokio::test]` runtime, and starting a runtime from within one panics —
/// so the deletes run on a fresh `std::thread` (which has no active runtime)
/// and `Drop` waits for it, so the deletes complete before the test is
/// considered done. A failure is reported to stderr but never panics: a
/// cleanup failure must not mask the test's own result.
///
/// The pool is built FRESH on the fresh runtime for the same family of reasons
/// the runtime is fresh: tokio I/O resources are bound to the runtime that
/// created them, so a pool from the test's runtime driven from the second
/// runtime would hang. A fresh pool builds its connections on the fresh
/// runtime, where they register with that runtime's I/O driver.
struct ConversationCleanup {
    conversation_ids: Vec<String>,
}

impl ConversationCleanup {
    fn new() -> Self {
        Self {
            conversation_ids: Vec::new(),
        }
    }

    /// Register a conversation for deletion at drop time. Call this for every
    /// conversation the test creates — the original (from a chat turn) and any
    /// forked copies (separate rows).
    fn track(&mut self, conversation_id: &str) {
        self.conversation_ids.push(conversation_id.to_string());
    }
}

impl Drop for ConversationCleanup {
    fn drop(&mut self) {
        if self.conversation_ids.is_empty() {
            return;
        }
        let ids = std::mem::take(&mut self.conversation_ids);
        let database_url = crate::testkit::load_db_url();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
            {
                rt.block_on(async {
                    // Drop cannot panic (it may run mid-unwind), so a failed
                    // cleanup is surfaced, not swallowed: the raw sqlx error
                    // text goes to stderr, where the test output shows it.
                    let options =
                        match sqlx::sqlite::SqliteConnectOptions::from_str(&database_url) {
                            Ok(options) => options.foreign_keys(true),
                            Err(err) => {
                                eprintln!(
                                    "ConversationCleanup::drop: invalid database \
                                     URL: {err}"
                                );
                                return;
                            }
                        };
                    match sqlx::SqlitePool::connect_with(options).await {
                        Ok(pool) => {
                            for id in &ids {
                                if let Err(err) = sqlx::query!(
                                    "DELETE FROM conversation_messages WHERE conversation_id = ?",
                                    id
                                )
                                .execute(&pool)
                                .await {
                                    eprintln!(
                                        "ConversationCleanup::drop: failed to delete \
                                         messages for {id}: {err}"
                                    );
                                }
                                if let Err(err) = sqlx::query!(
                                    "DELETE FROM conversations WHERE id = ?",
                                    id
                                )
                                .execute(&pool)
                                .await {
                                    eprintln!(
                                        "ConversationCleanup::drop: failed to delete \
                                         conversation {id}: {err}"
                                    );
                                }
                            }
                        }
                        Err(err) => {
                            eprintln!(
                                "ConversationCleanup::drop: failed to connect for \
                                 cleanup: {err}"
                            );
                        }
                    }
                });
            } else {
                eprintln!(
                    "ConversationCleanup::drop: failed to build a tokio runtime — \
                     conversations not deleted: {ids:?}"
                );
            }
            let _ = tx.send(());
        });
        // Block until the cleanup thread finishes.
        let _ = rx.recv();
    }
}

/// The shared branch-flow setup (plan 0078 B tests): create an application,
/// run a turn-1 fetch (stamping the read marker at revision 1 on the shared
/// path root→U2), and a quiet turn 2 (U2 + run2, a single text node). Returns
/// the ids and the post-turn-2 bvcv map needed to drive a branch.
///
/// The read marker MUST sit on the shared path root→U2 (hence two turns): a
/// fetch in the branched run's own subtree is correctly invisible to the
/// branch's re-scan, so a single turn would never notice. The caller tracks
/// `conv_id` for cleanup and then bumps the app / branches / forks from here.
struct BranchBase {
    app_id: String,
    conv_id: String,
    u1_id: String,
    u2_id: String,
    head2_id: String,
    turn2_bvcv: Value,
}

async fn setup_branch_base(client: &Client, base_url: &str) -> BranchBase {
    // (1) Create the application (revision 1).
    let app_id = create_app(client, base_url).await;

    // (2) Chat turn 1 (a new conversation): the marker message drives the
    //     mock to fetch the application, stamping the read marker at
    //     revision 1 on the shared path.
    let (conv_id, a1_id, turn1) = turn1_refetch(client, base_url, &app_id).await;
    let u1_id = turn1["user_message_id"]
        .as_str()
        .expect("turn 1 carries a user_message_id (the U node)")
        .to_string();

    // The turn-1 fetch stamped the read marker at revision 1.
    assert_turn1_read_marker(&turn1, &app_id);

    // (3) Chat turn 2 (continue from the turn-1 assistant leaf): quiet (no
    //     bump yet), so no notice and no re-fetch. run2 is a single text node
    //     — head2 = assistant_message_id. The dense pre-op bvcv map is synced
    //     verbatim from turn 1's response.
    let mut turn2_body = json!({
        "conversation_id": conv_id,
        "message": "is it still the same?",
        "parent_id": a1_id,
        "tools": ["get_application"],
        "model_id": "test-model",
    });
    turn2_body["branch_viewed_child_variant"] = turn1["branch_viewed_child_variant"].clone();
    let (status, turn2_text) = post_json_status(client, &format!("{base_url}/"), &turn2_body).await;
    assert_eq!(status, StatusCode::OK, "body: {turn2_text}");
    let turn2: Value = serde_json::from_str(&turn2_text).expect("turn 2 body is JSON");

    // Turn 2 is quiet (nothing stale), so it opens with the U node — no notice.
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2
        .as_array()
        .expect("turn 2 new_messages is an array");
    let first2 = arr2.first().expect("turn 2 new_messages is non-empty");
    assert_eq!(
        first2["role"],
        json!("user"),
        "turn 2 must open with the U node (quiet, nothing stale yet): {first2}"
    );
    let u2_id = turn2["user_message_id"]
        .as_str()
        .expect("turn 2 carries a user_message_id (the U node)")
        .to_string();
    // run2 is a single text node (the mock's empty-fetch-set terminal text),
    // so the run head is the assistant_message_id and run2's run_id is
    // 'r_' || it.
    let head2_id = turn2["assistant_message_id"]
        .as_str()
        .expect("turn 2 carries an assistant_message_id (the single-text run2 head)")
        .to_string();
    let turn2_bvcv = turn2["branch_viewed_child_variant"].clone();

    BranchBase {
        app_id,
        conv_id,
        u1_id,
        u2_id,
        head2_id,
        turn2_bvcv,
    }
}

/// The branch-notice state (plan 0078 B): the base setup plus an external PUT
/// (rev→2, making the app stale vs the turn-1 read marker) plus a branch from
/// run2's head. The stale re-scan (root→U2 inclusive) fires the notice N under
/// U2 (variant 2) and the mock re-fetches (v2_head under N). Returns the ids
/// and the full branch response for detailed assertions.
struct NoticedBranch {
    app_id: String,
    conv_id: String,
    u1_id: String,
    u2_id: String,
    head2_id: String,
    notice_id: String,
    v2_head_id: String,
    branch: Value,
}

async fn establish_noticed_branch(client: &Client, base_url: &str, base: BranchBase) -> NoticedBranch {
    // (4) Bump the application to revision 2 — now stale relative to the
    //     turn-1 read marker at revision 1.
    put_bump_rev2(client, base_url, &base.app_id).await;

    // (5) Branch from run2's head: the branch re-scans the viewed path
    //     (root→U2 inclusive), which sees the read marker (observed 1) but NO
    //     notice (notified 0) — the app is stale — so a synthetic notice N is
    //     persisted under U2 and the new run head hangs off N. The dense
    //     pre-op bvcv map is synced verbatim from turn 2's response.
    let mut branch_body = json!({
        "run_id": format!("r_{}", base.head2_id),
        "tools": ["get_application"],
    });
    branch_body["branch_viewed_child_variant"] = base.turn2_bvcv.clone();
    let (status, branch_text) = post_json_status(
        client,
        &format!("{base_url}/conversations/{}/branch", base.conv_id),
        &branch_body,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {branch_text}");
    let branch: Value = serde_json::from_str(&branch_text).expect("branch body is JSON");

    // A stale branch OPENS with the synthetic notice (N → v2_head → …).
    let new_messages = &branch["new_messages"];
    let arr = new_messages
        .as_array()
        .expect("branch new_messages is an array");
    let notice = arr.first().expect("a stale branch's new_messages is non-empty");
    assert_eq!(
        notice["role"],
        json!("synthetic"),
        "a stale branch must open with the synthetic staleness notice: {notice}"
    );
    let notice_id = notice["id"]
        .as_str()
        .expect("the notice node carries an id")
        .to_string();
    let v2_head = arr
        .get(1)
        .expect("the notice is followed by the new run head");
    let v2_head_id = v2_head["id"]
        .as_str()
        .expect("the new run head carries an id")
        .to_string();

    NoticedBranch {
        app_id: base.app_id,
        conv_id: base.conv_id,
        u1_id: base.u1_id,
        u2_id: base.u2_id,
        head2_id: base.head2_id,
        notice_id,
        v2_head_id,
        branch,
    }
}

/// Delete the test's application (the conversation is removed by the
/// [`ConversationCleanup`] guard, but the application row is a separate table
/// and is not cascaded — the existing tests follow the same convention).
async fn delete_app(client: &Client, base_url: &str, app_id: &str) {
    let (status, del_text) =
        delete_json_status(client, &format!("{base_url}/applications/{app_id}"), &json!({})).await;
    assert_eq!(status, StatusCode::OK, "body: {del_text}");
    let del_val: Value = serde_json::from_str(&del_text).expect("DELETE body is JSON");
    assert_eq!(del_val["status"], json!("deleted"), "the app is deleted: {del_val}");
}
