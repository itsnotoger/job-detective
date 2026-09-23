//! Plan 0043 Inc 7a — the staleness round trip: the model stamps a read
//! marker when it fetches an application (`@@jd-app <id> read observed:<n>`),
//! the application's revision later advances past what the model observed,
//! and the next chat turn inserts a synthetic staleness notice
//! (`@@jd-app <id> notice observed:<n> notified:<m>`) that drives the mock to
//! re-fetch the application in the same turn.
//!
//! Driven entirely through the **public HTTP API** — exactly what a frontend
//! user would do, no DSL, no shortcuts:
//! `POST /applications` (create, revision 1) → chat turn 1 (fetch at
//! revision 1) → `PUT` + `GET /applications/:id` (revision 2) → chat turn 2
//! (notice + re-fetch at revision 2) → `GET /conversations/:id` (the notice
//! node's persisted tree invariants). The turn-2 chat request carries the
//! dense `branch_viewed_child_variant` map synced verbatim from turn 1's
//! response, as the frontend does after every edit op (the backend never
//! derives it — an incomplete map is a 400).

use std::str::FromStr;

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};

use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_json_status, post_json_status,
    put_json_status, validate,
};

/// GET a URL and parse the body; returns (status, parsed).
async fn get_parsed(client: &Client, url: &str) -> (StatusCode, Value) {
    let (status, text) = get_json_status(client, url).await;
    let value: Value =
        serde_json::from_str(&text).expect(&format!("response body is valid JSON: {text}"));
    (status, value)
}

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
    let (status, create_text) = post_json_status(
        client,
        &format!("{base_url}/applications"),
        &json!({ "company": "Acme", "job_title": "Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {create_text}");
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let app_id = created["id"]
        .as_str()
        .expect("the create response carries an id")
        .to_string();

    // (2) Chat turn 1 (a new conversation): the marker message drives the
    //     mock to fetch the application, stamping the read marker at
    //     revision 1 on the shared path.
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
    let u1_id = turn1["user_message_id"]
        .as_str()
        .expect("turn 1 carries a user_message_id (the U node)")
        .to_string();
    let a1_id = turn1["assistant_message_id"]
        .as_str()
        .expect("turn 1 carries an assistant_message_id")
        .to_string();

    // The turn-1 fetch stamped the read marker at revision 1.
    let new_messages1 = &turn1["new_messages"];
    let tool_result1 = node_by_content_type(new_messages1, "tool_result", "turn 1");
    let tr1_block = block_of_type(&tool_result1, "tool_result", "turn 1 tool_result node");
    let tr1_content = tr1_block["content"]
        .as_str()
        .expect("the turn-1 tool_result carries its content string")
        .to_string();
    assert!(
        tr1_content.contains(&format!("@@jd-app {app_id} read observed:1")),
        "the turn-1 fetch stamps the read marker at revision 1: {tr1_content}"
    );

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
    let (status, put_text) = put_json_status(
        client,
        &format!("{base_url}/applications/{}", base.app_id),
        &json!({ "job_title": "Senior Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {put_text}");
    let (status, row) = get_parsed(client, &format!("{base_url}/applications/{}", base.app_id)).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(
        row["revision"],
        json!(2),
        "the PUT must bump the revision to 2: {row}"
    );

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

/// The full staleness round trip: fetch → revision bump → notice → re-fetch,
/// observed only through the public API surface.
#[tokio::test]
async fn round_trip_get_update_notice_refetch() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    // (1) Create the application through the public POST. The POST returns a
    //     lean body (the id only); the full row — including `revision` — is
    //     read back via GET, matching the convention of
    //     applications_revision_bumps_on_write. A freshly created row starts
    //     at revision 1 (the INSERT binds `1`).
    let (status, create_text) = post_json_status(
        &client,
        &format!("{base_url}/applications"),
        &json!({ "company": "Acme", "job_title": "Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {create_text}");
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let app_id = created["id"]
        .as_str()
        .expect("the create response carries an id")
        .to_string();
    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(
        row["revision"],
        json!(1),
        "a created row must start at revision 1: {row}"
    );

    // (2) Chat turn 1 (a new conversation): the marker message drives the
    //     mock to fetch the application, stamping the read marker at
    //     revision 1. No `conversation_id`, no `parent_id` — creation path.
    let (status, turn1_text) = post_json_status(
        &client,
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
    cleanup.track(&conv_id);
    let a1_id = turn1["assistant_message_id"]
        .as_str()
        .expect("turn 1 carries an assistant_message_id")
        .to_string();

    let new_messages = &turn1["new_messages"];
    let arr1 = new_messages
        .as_array()
        .expect("turn 1 new_messages is an array");
    // The turn opens with the user's own node: nothing has been observed yet,
    // so nothing can be stale — no notice on turn 1.
    let first = arr1
        .first()
        .expect("turn 1 new_messages is non-empty");
    assert_eq!(
        first["role"],
        json!("user"),
        "turn 1 must open with the user node (no notice on the first turn): {first}"
    );

    // The mock emitted the get_application fetch for exactly this app.
    let tool_use = node_by_content_type(new_messages, "tool_use", "turn 1");
    let tu_block = tool_use["content"]
        .as_array()
        .expect("turn 1 tool_use node has a content array")
        .first()
        .expect("turn 1 tool_use node has a first content block");
    assert_eq!(
        tu_block["type"],
        json!("tool_use"),
        "the tool_use node's first block is the ToolUse (no reasoning gate in the marker message): {tu_block}"
    );
    assert_eq!(
        tu_block["name"],
        json!("get_application"),
        "the mock fetched through get_application: {tu_block}"
    );
    assert_eq!(
        tu_block["input"],
        json!({ "id": app_id }),
        "the fetch targets the created application: {tu_block}"
    );
    let tu_id = tu_block["id"]
        .as_str()
        .expect("the ToolUse block carries an id")
        .to_string();

    // The tool result stamps the read marker at revision 1.
    let tool_result = node_by_content_type(new_messages, "tool_result", "turn 1");
    let tr_block = block_of_type(&tool_result, "tool_result", "turn 1 tool_result node");
    assert_eq!(
        tr_block["tool_use_id"],
        json!(tu_id),
        "the tool_result references the turn's ToolUse: {tr_block}"
    );
    let tr_content = tr_block["content"]
        .as_str()
        .expect("the tool_result carries its content string");
    assert!(
        tr_content.contains(&format!("@@jd-app {app_id} read observed:1")),
        "the fetch stamps the read marker at revision 1: {tr_content}"
    );

    // (3) Bump the application's revision through the public PUT, then verify
    //     it advanced to 2.
    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({ "job_title": "Senior Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {put_text}");
    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(
        row["revision"],
        json!(2),
        "the PUT must bump the revision to 2: {row}"
    );

    // (4) Chat turn 2 (continue the conversation from the turn-1 assistant
    //     leaf): the staleness scan sees observed 1 < live 2 and inserts the
    //     synthetic notice, which drives the mock to re-fetch in this same
    //     turn. The dense pre-op bvcv map is synced verbatim from turn 1's
    //     response — exactly what the frontend sends.
    let mut turn2_body = json!({
        "conversation_id": conv_id,
        "message": "is it still the same?",
        "parent_id": a1_id,
        "tools": ["get_application"],
        "model_id": "test-model",
    });
    turn2_body["branch_viewed_child_variant"] = turn1["branch_viewed_child_variant"].clone();

    let (status, turn2_text) = post_json_status(&client, &format!("{base_url}/"), &turn2_body).await;
    assert_eq!(status, StatusCode::OK, "body: {turn2_text}");
    let turn2: Value = serde_json::from_str(&turn2_text).expect("turn 2 body is JSON");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2
        .as_array()
        .expect("turn 2 new_messages is an array");

    // (a) The turn OPENS with the user's own node — the new U node hangs off
    //     the turn-1 assistant leaf — and the synthetic staleness notice is
    //     the SECOND node, the U node's child above the run head (the 0081
    //     follow-up shape A_leaf → U → N → head). The response's
    //     user_message_id names the U node, not the notice.
    let u_node = arr2
        .first()
        .expect("turn 2 new_messages is non-empty");
    assert_eq!(
        u_node["role"],
        json!("user"),
        "turn 2 must open with the user node: {u_node}"
    );
    let u2_id = u_node["id"]
        .as_str()
        .expect("the user node carries an id")
        .to_string();
    assert_eq!(
        turn2["user_message_id"],
        json!(u2_id),
        "the response's user_message_id is the U node (not the notice): {turn2}"
    );
    let notice = arr2
        .get(1)
        .expect("turn 2 new_messages has a notice as its second node");
    assert_eq!(
        notice["role"],
        json!("synthetic"),
        "the notice is the second new node (the U node's child): {notice}"
    );
    assert_eq!(
        notice["content_type"],
        json!("text"),
        "the notice is a text node: {notice}"
    );
    let notice_id = notice["id"]
        .as_str()
        .expect("the notice node carries an id")
        .to_string();
    let notice_text = text_block_text(notice, "turn 2 notice node");
    assert!(
        notice_text.contains(&format!("@@jd-app {app_id} notice observed:1 notified:2")),
        "the notice stamps observed 1 -> notified 2: {notice_text}"
    );

    // (b) The mock re-fetched: a get_application ToolUse for this app...
    let tool_use2 = node_by_content_type(new_messages2, "tool_use", "turn 2");
    let tu2_block = tool_use2["content"]
        .as_array()
        .expect("turn 2 tool_use node has a content array")
        .first()
        .expect("turn 2 tool_use node has a first content block");
    assert_eq!(
        tu2_block["type"],
        json!("tool_use"),
        "the re-fetch ToolUse is the node's first block: {tu2_block}"
    );
    assert_eq!(
        tu2_block["name"],
        json!("get_application"),
        "the re-fetch goes through get_application: {tu2_block}"
    );
    assert_eq!(
        tu2_block["input"],
        json!({ "id": app_id }),
        "the re-fetch targets the same application: {tu2_block}"
    );

    // ...and a ToolResult stamping the read marker at revision 2, carrying
    // the UPDATED row (the model saw the new data).
    let tool_result2 = node_by_content_type(new_messages2, "tool_result", "turn 2");
    let tr2_block = block_of_type(&tool_result2, "tool_result", "turn 2 tool_result node");
    let tr2_content = tr2_block["content"]
        .as_str()
        .expect("the re-fetch tool_result carries its content string")
        .to_string();
    assert!(
        tr2_content.contains(&format!("@@jd-app {app_id} read observed:2")),
        "the re-fetch stamps the read marker at revision 2: {tr2_content}"
    );
    assert!(
        tr2_content.contains("\"job_title\":\"Senior Backend Engineer\""),
        "the re-fetch result carries the updated row the PUT wrote: {tr2_content}"
    );

    // (c) The turn still completes with the model's final text.
    let last = arr2
        .last()
        .expect("turn 2 new_messages is non-empty");
    assert_eq!(
        last["role"],
        json!("assistant"),
        "turn 2 must end with the assistant text node: {last}"
    );
    assert_eq!(
        last["content_type"],
        json!("text"),
        "the turn's final node is a text node: {last}"
    );

    // (5) Tree invariants of the persisted notice node (read through the
    //     public conversation GET — the frontend's own read path): the notice
    //     is a standalone non-run node (run_id NULL) at variant 1 — the U
    //     node's child, above the run head (the 0081 follow-up shape
    //     A_leaf → U → N → head).
    let (status, conv) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {conv}");
    let messages = conv["messages"]
        .as_array()
        .expect("the conversation carries its messages");
    let notice_row = messages
        .iter()
        .find(|m| m["id"] == json!(notice_id))
        .unwrap_or_else(|| {
            panic!("the persisted notice node {notice_id} must be in the conversation tree: {conv}")
        })
        .clone();
    assert_eq!(
        notice_row["variant"],
        json!(1),
        "the notice node persists variant 1 (the U node's child, above the head): {notice_row}"
    );
    assert_eq!(
        notice_row["run_id"],
        Value::Null,
        "the notice node persists run_id NULL (it belongs to no run): {notice_row}"
    );
    assert_eq!(
        notice_row["parent_message_id"],
        json!(u2_id),
        "the notice hangs off the U node (not the assistant leaf): {notice_row}"
    );

    // Cleanup: the chat requests never set `application_id`, so the
    // conversation is not job-linked — the DELETE removes only the
    // application row (links_removed 0).
    let (status, del_text) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {del_text}");
    let del_val: Value = serde_json::from_str(&del_text).expect("DELETE body is JSON");
    assert_eq!(del_val["status"], json!("deleted"));
    assert_eq!(
        del_val["links_removed"],
        json!(0),
        "the conversation was created without an application_id, so no job link exists: {del_val}"
    );
}

/// Not stale → no notice, no re-fetch. The model fetched the application at
/// revision 1, the application is never bumped (stays at 1), so the next
/// turn's staleness scan finds `db_rev == observed` and injects NO notice.
/// The mock's fetch set is empty (`notified=0, read=1` → neither `notified >
/// read` nor `read == 0`), so the turn ends with the terminal text
/// "app data is up to date".
#[tokio::test]
async fn not_stale_no_notice_no_refetch() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    // (1) Create the application (revision 1).
    let (status, create_text) = post_json_status(
        &client,
        &format!("{base_url}/applications"),
        &json!({ "company": "Acme", "job_title": "Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {create_text}");
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let app_id = created["id"]
        .as_str()
        .expect("the create response carries an id")
        .to_string();

    // (2) Chat turn 1 (a new conversation): the mock fetches the app at
    //     revision 1, stamping the read marker at revision 1.
    let (status, turn1_text) = post_json_status(
        &client,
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
    cleanup.track(&conv_id);
    let a1_id = turn1["assistant_message_id"]
        .as_str()
        .expect("turn 1 carries an assistant_message_id")
        .to_string();

    // The turn-1 fetch stamped the read marker at revision 1.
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

    // (3) Do NOT update the app — confirm it still sits at revision 1.
    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(
        row["revision"],
        json!(1),
        "the app was not updated, so it stays at revision 1: {row}"
    );

    // (4) Chat turn 2 (continue from the turn-1 assistant leaf). Nothing is
    //     stale, so there is NO synthetic notice and NO re-fetch.
    let mut turn2_body = json!({
        "conversation_id": conv_id,
        "message": "is it still the same?",
        "parent_id": a1_id,
        "tools": ["get_application"],
        "model_id": "test-model",
    });
    turn2_body["branch_viewed_child_variant"] = turn1["branch_viewed_child_variant"].clone();

    let (status, turn2_text) = post_json_status(&client, &format!("{base_url}/"), &turn2_body).await;
    assert_eq!(status, StatusCode::OK, "body: {turn2_text}");
    let turn2: Value = serde_json::from_str(&turn2_text).expect("turn 2 body is JSON");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2
        .as_array()
        .expect("turn 2 new_messages is an array");

    // (a) The turn opens with the USER node — nothing is stale, so there is
    //     no synthetic notice.
    let first = arr2
        .first()
        .expect("turn 2 new_messages is non-empty");
    assert_eq!(
        first["role"],
        json!("user"),
        "turn 2 must open with the user node (nothing is stale, no notice): {first}"
    );

    // (b) No re-fetch: the fetch set is empty (`notified=0, read=1` → neither
    //     `notified > read` nor `read == 0`), so there is NO tool_use node.
    assert!(
        arr2.iter().all(|n| n["content_type"] != json!("tool_use")),
        "turn 2 must not re-fetch (fetch set empty — notified=0, read=1): {new_messages2}"
    );

    // (c) Terminal-text pinning: the final node is the assistant's terminal
    //     text (the mock's empty-fetch-set branch).
    let last = arr2
        .last()
        .expect("turn 2 new_messages is non-empty");
    assert_eq!(
        last["role"],
        json!("assistant"),
        "turn 2 must end with the assistant text node: {last}"
    );
    assert_eq!(
        last["content_type"],
        json!("text"),
        "turn 2's final node is a text node: {last}"
    );
    assert_eq!(
        text_block_text(last, "turn 2 final node"),
        "app data is up to date",
        "the empty-fetch-set turn ends with the terminal text: {last}"
    );

    // Cleanup: no job link exists (the chat requests set no application_id).
    let (status, del_text) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {del_text}");
}

/// Multi-app: two stale applications produce a SINGLE synthetic notice
/// carrying BOTH marker lines, and the mock re-fetches BOTH in one tool_use
/// node (two `ToolUse` blocks, marker order A then B). Confirms the
/// multi-app persistence shape: one tool_use node holding two ToolUse blocks,
/// followed by one tool_result node holding two ToolResult blocks.
#[tokio::test]
async fn multi_app_multi_notice_multi_refetch() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    // (1) Create two applications (both revision 1).
    let (status, create_a) = post_json_status(
        &client,
        &format!("{base_url}/applications"),
        &json!({ "company": "Acme", "job_title": "Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {create_a}");
    let app_a = serde_json::from_str::<Value>(&create_a)
        .expect("create A body is JSON")["id"]
        .as_str()
        .expect("create A carries an id")
        .to_string();
    let (status, create_b) = post_json_status(
        &client,
        &format!("{base_url}/applications"),
        &json!({ "company": "Globex", "job_title": "Frontend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {create_b}");
    let app_b = serde_json::from_str::<Value>(&create_b)
        .expect("create B body is JSON")["id"]
        .as_str()
        .expect("create B carries an id")
        .to_string();

    // (2) Chat turn 1: the mock fetches BOTH apps (read markers at revision
    //     1). The turn-1 fetch is already a multi-block tool_use: BOTH apps in
    //     marker order (A then B) inside ONE tool_use node.
    let (status, turn1_text) = post_json_status(
        &client,
        &format!("{base_url}/"),
        &json!({
            "message": format!("[MOCK_APP_REFETCH: {app_a}, {app_b}] show me these applications"),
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
    cleanup.track(&conv_id);
    let a1_id = turn1["assistant_message_id"]
        .as_str()
        .expect("turn 1 carries an assistant_message_id")
        .to_string();

    let new_messages1 = &turn1["new_messages"];
    let tool_use1 = node_by_content_type(new_messages1, "tool_use", "turn 1");
    let tu1_blocks = tool_use1["content"]
        .as_array()
        .expect("turn 1 tool_use node has a content array");
    assert_eq!(
        tu1_blocks.len(),
        2,
        "the turn-1 fetch targets both apps: one tool_use node with two ToolUse blocks: {tool_use1}"
    );
    assert_eq!(
        tu1_blocks[0]["input"],
        json!({ "id": app_a }),
        "the first turn-1 fetch targets app A: {}",
        tu1_blocks[0]
    );
    assert_eq!(
        tu1_blocks[1]["input"],
        json!({ "id": app_b }),
        "the second turn-1 fetch targets app B: {}",
        tu1_blocks[1]
    );

    // (3) Bump BOTH applications to revision 2 (each PUT updates one field, so
    //     each bumps its own row to revision 2).
    let (status, put_a) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_a}"),
        &json!({ "job_title": "Senior Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {put_a}");
    let (status, row_a) = get_parsed(&client, &format!("{base_url}/applications/{app_a}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row_a}");
    assert_eq!(
        row_a["revision"],
        json!(2),
        "the PUT must bump app A to revision 2: {row_a}"
    );
    let (status, put_b) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_b}"),
        &json!({ "job_title": "Senior Frontend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {put_b}");
    let (status, row_b) = get_parsed(&client, &format!("{base_url}/applications/{app_b}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row_b}");
    assert_eq!(
        row_b["revision"],
        json!(2),
        "the PUT must bump app B to revision 2: {row_b}"
    );

    // (4) Chat turn 2: the notice carries BOTH apps, and the mock re-fetches
    //     BOTH in one tool_use node (two ToolUse blocks, marker order A then B).
    let mut turn2_body = json!({
        "conversation_id": conv_id,
        "message": "is anything different?",
        "parent_id": a1_id,
        "tools": ["get_application"],
        "model_id": "test-model",
    });
    turn2_body["branch_viewed_child_variant"] = turn1["branch_viewed_child_variant"].clone();

    let (status, turn2_text) = post_json_status(&client, &format!("{base_url}/"), &turn2_body).await;
    assert_eq!(status, StatusCode::OK, "body: {turn2_text}");
    let turn2: Value = serde_json::from_str(&turn2_text).expect("turn 2 body is JSON");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2
        .as_array()
        .expect("turn 2 new_messages is an array");

    // (a) The turn OPENS with the user node, and the synthetic notice is the
    //     SECOND node (the U node's child, above the head — the 0081 follow-up
    //     shape A_leaf → U → N → head), carrying BOTH marker lines.
    let u_node = arr2
        .first()
        .expect("turn 2 new_messages is non-empty");
    assert_eq!(
        u_node["role"],
        json!("user"),
        "turn 2 must open with the user node: {u_node}"
    );
    let notice = arr2
        .get(1)
        .expect("turn 2 new_messages has a notice as its second node");
    assert_eq!(
        notice["role"],
        json!("synthetic"),
        "the notice is the second new node (the U node's child): {notice}"
    );
    assert_eq!(
        notice["content_type"],
        json!("text"),
        "the notice is a text node: {notice}"
    );
    let notice_text = text_block_text(notice, "turn 2 notice node");
    assert!(
        notice_text.contains(&format!("@@jd-app {app_a} notice observed:1 notified:2")),
        "the notice stamps app A (observed 1 -> notified 2): {notice_text}"
    );
    assert!(
        notice_text.contains(&format!("@@jd-app {app_b} notice observed:1 notified:2")),
        "the notice stamps app B (observed 1 -> notified 2): {notice_text}"
    );

    // (b) The mock re-fetched BOTH: one tool_use node holding two ToolUse
    //     blocks, in marker order (A then B).
    let tool_use2 = node_by_content_type(new_messages2, "tool_use", "turn 2");
    let tu2_blocks = tool_use2["content"]
        .as_array()
        .expect("turn 2 tool_use node has a content array");
    assert_eq!(
        tu2_blocks.len(),
        2,
        "the re-fetch targets both apps: one tool_use node with two ToolUse blocks: {tool_use2}"
    );
    let tu2_0 = &tu2_blocks[0];
    let tu2_1 = &tu2_blocks[1];
    assert_eq!(
        tu2_0["type"],
        json!("tool_use"),
        "the first re-fetch block is a ToolUse: {tu2_0}"
    );
    assert_eq!(
        tu2_0["name"],
        json!("get_application"),
        "the first re-fetch goes through get_application: {tu2_0}"
    );
    assert_eq!(
        tu2_0["input"],
        json!({ "id": app_a }),
        "the first re-fetch targets app A: {tu2_0}"
    );
    assert_eq!(
        tu2_1["type"],
        json!("tool_use"),
        "the second re-fetch block is a ToolUse: {tu2_1}"
    );
    assert_eq!(
        tu2_1["name"],
        json!("get_application"),
        "the second re-fetch goes through get_application: {tu2_1}"
    );
    assert_eq!(
        tu2_1["input"],
        json!({ "id": app_b }),
        "the second re-fetch targets app B: {tu2_1}"
    );

    // (c) The re-fetch results: one tool_result node holding two ToolResult
    //     blocks, each stamping its app's read marker at revision 2.
    let tool_result2 = node_by_content_type(new_messages2, "tool_result", "turn 2");
    let tr2_blocks = tool_result2["content"]
        .as_array()
        .expect("turn 2 tool_result node has a content array");
    assert_eq!(
        tr2_blocks.len(),
        2,
        "the re-fetch results carry both apps: one tool_result node with two ToolResult blocks: {tool_result2}"
    );
    let tr2_0_content = tr2_blocks[0]["content"]
        .as_str()
        .expect("the first re-fetch tool_result carries its content string");
    let tr2_1_content = tr2_blocks[1]["content"]
        .as_str()
        .expect("the second re-fetch tool_result carries its content string");
    assert!(
        tr2_0_content.contains(&format!("@@jd-app {app_a} read observed:2")),
        "the first re-fetch stamps app A's read marker at revision 2: {tr2_0_content}"
    );
    assert!(
        tr2_1_content.contains(&format!("@@jd-app {app_b} read observed:2")),
        "the second re-fetch stamps app B's read marker at revision 2: {tr2_1_content}"
    );

    // Cleanup: delete both applications (no job link exists).
    let (status, del_a) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_a}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {del_a}");
    let (status, del_b) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_b}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {del_b}");
}

/// Quiet after re-fetch: after the turn-2 notice + re-fetch (which raised
/// `observed` to 2, matching the live rev 2), the app is no longer stale on
/// turn 3 — no notice, no re-fetch, terminal text "app data is up to date".
#[tokio::test]
async fn quiet_after_refetch_third_turn_no_notice() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    // (1) Create the application (revision 1).
    let (status, create_text) = post_json_status(
        &client,
        &format!("{base_url}/applications"),
        &json!({ "company": "Acme", "job_title": "Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {create_text}");
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let app_id = created["id"]
        .as_str()
        .expect("the create response carries an id")
        .to_string();

    // (2) Chat turn 1: fetch the app at revision 1.
    let (status, turn1_text) = post_json_status(
        &client,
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
    cleanup.track(&conv_id);
    let a1_id = turn1["assistant_message_id"]
        .as_str()
        .expect("turn 1 carries an assistant_message_id")
        .to_string();

    // (3) Bump to revision 2.
    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({ "job_title": "Senior Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {put_text}");
    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(
        row["revision"],
        json!(2),
        "the PUT must bump the revision to 2: {row}"
    );

    // (4) Chat turn 2: the notice (observed 1 -> notified 2) + re-fetch @2.
    //     The re-fetch stamps the read marker at revision 2, so `observed`
    //     now matches the live revision.
    let mut turn2_body = json!({
        "conversation_id": conv_id,
        "message": "is it still the same?",
        "parent_id": a1_id,
        "tools": ["get_application"],
        "model_id": "test-model",
    });
    turn2_body["branch_viewed_child_variant"] = turn1["branch_viewed_child_variant"].clone();

    let (status, turn2_text) = post_json_status(&client, &format!("{base_url}/"), &turn2_body).await;
    assert_eq!(status, StatusCode::OK, "body: {turn2_text}");
    let turn2: Value = serde_json::from_str(&turn2_text).expect("turn 2 body is JSON");
    let a2_id = turn2["assistant_message_id"]
        .as_str()
        .expect("turn 2 carries an assistant_message_id")
        .to_string();

    let new_messages2 = &turn2["new_messages"];
    let tool_result2 = node_by_content_type(new_messages2, "tool_result", "turn 2");
    let tr2_block = block_of_type(&tool_result2, "tool_result", "turn 2 tool_result node");
    let tr2_content = tr2_block["content"]
        .as_str()
        .expect("the turn-2 tool_result carries its content string");
    assert!(
        tr2_content.contains(&format!("@@jd-app {app_id} read observed:2")),
        "the turn-2 re-fetch stamps the read marker at revision 2: {tr2_content}"
    );

    // (5) Do NOT update again (stays rev 2). Confirm, then chat turn 3.
    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(
        row["revision"],
        json!(2),
        "the app was not updated again, so it stays at revision 2: {row}"
    );

    let mut turn3_body = json!({
        "conversation_id": conv_id,
        "message": "any changes?",
        "parent_id": a2_id,
        "tools": ["get_application"],
        "model_id": "test-model",
    });
    turn3_body["branch_viewed_child_variant"] = turn2["branch_viewed_child_variant"].clone();

    let (status, turn3_text) = post_json_status(&client, &format!("{base_url}/"), &turn3_body).await;
    assert_eq!(status, StatusCode::OK, "body: {turn3_text}");
    let turn3: Value = serde_json::from_str(&turn3_text).expect("turn 3 body is JSON");
    let new_messages3 = &turn3["new_messages"];
    let arr3 = new_messages3
        .as_array()
        .expect("turn 3 new_messages is an array");

    // (a) The turn opens with the USER node — nothing is stale (observed 2 ==
    //     live 2), so there is no synthetic notice.
    let first = arr3
        .first()
        .expect("turn 3 new_messages is non-empty");
    assert_eq!(
        first["role"],
        json!("user"),
        "turn 3 must open with the user node (observed 2 == live 2, nothing stale): {first}"
    );

    // (b) No re-fetch: the fetch set is empty (`notified=2, read=2` → neither
    //     `notified > read` nor `read == 0`), so there is NO tool_use node.
    assert!(
        arr3.iter().all(|n| n["content_type"] != json!("tool_use")),
        "turn 3 must not re-fetch (fetch set empty — notified=2, read=2): {new_messages3}"
    );

    // (c) Terminal-text pinning: the empty-fetch-set branch ends the turn.
    let last = arr3
        .last()
        .expect("turn 3 new_messages is non-empty");
    assert_eq!(
        last["role"],
        json!("assistant"),
        "turn 3 must end with the assistant text node: {last}"
    );
    assert_eq!(
        last["content_type"],
        json!("text"),
        "turn 3's final node is a text node: {last}"
    );
    assert_eq!(
        text_block_text(last, "turn 3 final node"),
        "app data is up to date",
        "the empty-fetch-set turn ends with the terminal text: {last}"
    );

    // Cleanup: no job link exists.
    let (status, del_text) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {del_text}");
}

/// Removed id: the application is deleted after the turn-1 fetch, so the
/// turn-2 staleness scan emits the REMOVED marker (`@@jd-app <id> removed
/// observed:1`, NO `notified:` field) instead of a `notice` line. The mock
/// never re-fetches a removed app (the removed marker has no `notified:`
/// field → `notified=0, read=1` → fetch set empty), so the turn ends with the
/// terminal text "app data is up to date".
#[tokio::test]
async fn removed_id_notice_no_refetch() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    // (1) Create the application (revision 1).
    let (status, create_text) = post_json_status(
        &client,
        &format!("{base_url}/applications"),
        &json!({ "company": "Acme", "job_title": "Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {create_text}");
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let app_id = created["id"]
        .as_str()
        .expect("the create response carries an id")
        .to_string();

    // (2) Chat turn 1: fetch the app at revision 1 (stamping the read marker).
    let (status, turn1_text) = post_json_status(
        &client,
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
    cleanup.track(&conv_id);
    let a1_id = turn1["assistant_message_id"]
        .as_str()
        .expect("turn 1 carries an assistant_message_id")
        .to_string();

    // The turn-1 fetch stamped the read marker at revision 1.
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

    // (3) DELETE the application (it is gone from the DB).
    let (status, del_text) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {del_text}");

    // (4) Chat turn 2: the removed marker is emitted (NOT a `notice ...
    //     notified:` line), and the app is NOT re-fetched.
    let mut turn2_body = json!({
        "conversation_id": conv_id,
        "message": "is it still there?",
        "parent_id": a1_id,
        "tools": ["get_application"],
        "model_id": "test-model",
    });
    turn2_body["branch_viewed_child_variant"] = turn1["branch_viewed_child_variant"].clone();

    let (status, turn2_text) = post_json_status(&client, &format!("{base_url}/"), &turn2_body).await;
    assert_eq!(status, StatusCode::OK, "body: {turn2_text}");
    let turn2: Value = serde_json::from_str(&turn2_text).expect("turn 2 body is JSON");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2
        .as_array()
        .expect("turn 2 new_messages is an array");

    // (a) The turn OPENS with the user node, and the synthetic notice is the
    //     SECOND node (the U node's child, above the head — the 0081 follow-up
    //     shape A_leaf → U → N → head), carrying the REMOVED marker (a
    //     `removed` line, NOT a `notice ... notified:` line).
    let u_node = arr2
        .first()
        .expect("turn 2 new_messages is non-empty");
    assert_eq!(
        u_node["role"],
        json!("user"),
        "turn 2 must open with the user node: {u_node}"
    );
    let notice = arr2
        .get(1)
        .expect("turn 2 new_messages has a notice as its second node");
    assert_eq!(
        notice["role"],
        json!("synthetic"),
        "the notice is the second new node (the U node's child): {notice}"
    );
    assert_eq!(
        notice["content_type"],
        json!("text"),
        "the notice is a text node: {notice}"
    );
    let notice_text = text_block_text(notice, "turn 2 notice node");
    assert!(
        notice_text.contains(&format!("@@jd-app {app_id} removed observed:1")),
        "the notice stamps the removed marker (observed 1): {notice_text}"
    );
    assert!(
        !notice_text.contains(&format!("@@jd-app {app_id} notice")),
        "the removed marker is not a `notice ... notified:` line: {notice_text}"
    );

    // (b) No re-fetch: the removed marker has no `notified:` field
    //     (`notified=0, read=1` → fetch set empty), so there is NO tool_use node.
    assert!(
        arr2.iter().all(|n| n["content_type"] != json!("tool_use")),
        "the removed app is not re-fetched (removed marker has no notified field): {new_messages2}"
    );

    // (c) Terminal-text pinning (secondary): the empty-fetch-set branch ends
    //     the turn with the terminal text.
    let last = arr2
        .last()
        .expect("turn 2 new_messages is non-empty");
    assert_eq!(
        last["role"],
        json!("assistant"),
        "turn 2 must end with the assistant text node: {last}"
    );
    assert_eq!(
        last["content_type"],
        json!("text"),
        "turn 2's final node is a text node: {last}"
    );
    assert_eq!(
        text_block_text(last, "turn 2 final node"),
        "app data is up to date",
        "the removed app is never re-fetched, so the turn ends with the terminal text: {last}"
    );
    // (No application cleanup needed — the app was already deleted in (3).)
}

/// Branch-parent transparency (0043 Inc 7c / 0081 follow-up): when a synthetic
/// staleness notice sits in a conversation's run span, a branch operation on
/// the run still resolves its branch-parent to the actual **user (U) message**
/// — the synthetic node is transparent to the branch-parent location logic.
///
/// What this pins, end-to-end through the public API:
/// - Placement (chat.rs): the new U node hangs off the prior assistant leaf
///   (`parent_id`), the notice hangs off the U node (variant 1, run_id NULL —
///   a separate run-boundary node), and the run head hangs off the notice
///   (0081 follow-up shape A_leaf → U → N → head). So the notice sits BELOW
///   the U node, between the U node and the head, and IS the head's direct
///   parent.
/// - Branch-parent location (branching.rs step 4, ~73-129): the handler
///   resolves the branch point as the head's nearest user ancestor within
///   distance 1. A head's direct parent is either a U node (role='user') or a
///   synthetic staleness notice (the 0078 B branch-flow shape U → N → head);
///   in the latter case the notice's parent MUST be a U node, else 500. In
///   THIS test the chat-flow notice sits between the U node and the head
///   (U → N → head), so the head's direct parent IS the notice and the
///   branch-parent resolves THROUGH the notice to the U node above it. This
///   test locks that invariant: after a turn that inserted the notice,
///   branching the resulting run returns `parent_message_id == <U node id>`
///   (NOT the notice id), even though the notice is the head's direct parent.
///
/// The branch is driven with NO tools: that keeps the new run a single text
/// node (the mock's default echo) so the test isolates branch-parent
/// resolution from the mock's tool-fetching logic.
#[tokio::test]
async fn branch_parent_resolves_to_user_message_with_notice() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    // (1) Create the application through the public POST (revision 1).
    let (status, create_text) = post_json_status(
        &client,
        &format!("{base_url}/applications"),
        &json!({ "company": "Acme", "job_title": "Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {create_text}");
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let app_id = created["id"]
        .as_str()
        .expect("the create response carries an id")
        .to_string();

    // (2) Chat turn 1 (a new conversation): the marker message drives the
    //     mock to fetch the application, stamping the read marker at
    //     revision 1. No `conversation_id`, no `parent_id` — creation path.
    let (status, turn1_text) = post_json_status(
        &client,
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
    cleanup.track(&conv_id);
    let a1_id = turn1["assistant_message_id"]
        .as_str()
        .expect("turn 1 carries an assistant_message_id")
        .to_string();

    // (3) Bump the application to revision 2 — now stale relative to the
    //     turn-1 read marker at revision 1.
    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({ "job_title": "Senior Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {put_text}");
    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(
        row["revision"],
        json!(2),
        "the PUT must bump the revision to 2: {row}"
    );

    // (4) Chat turn 2 (continue from the turn-1 assistant leaf): the staleness
    //     scan fires, so the turn inserts the new U node under the turn-1 leaf,
    //     with the synthetic notice hanging off the U node (the 0081 follow-up
    //     shape A_leaf → U → N → head). The dense pre-op bvcv map is synced
    //     verbatim from turn 1's response — the backend never derives it (an
    //     incomplete map is 400).
    let mut turn2_body = json!({
        "conversation_id": conv_id,
        "message": "is it still the same?",
        "parent_id": a1_id,
        "tools": ["get_application"],
        "model_id": "test-model",
    });
    turn2_body["branch_viewed_child_variant"] = turn1["branch_viewed_child_variant"].clone();

    let (status, turn2_text) =
        post_json_status(&client, &format!("{base_url}/"), &turn2_body).await;
    assert_eq!(status, StatusCode::OK, "body: {turn2_text}");
    let turn2: Value = serde_json::from_str(&turn2_text).expect("turn 2 body is JSON");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2
        .as_array()
        .expect("turn 2 new_messages is an array");

    // (a) The U node OPENS turn 2 — it hangs off the turn-1 assistant leaf
    //     and is the run's parent (the 0081 follow-up shape A_leaf → U → N →
    //     head).
    let u2_id = turn2["user_message_id"]
        .as_str()
        .expect("turn 2 carries a user_message_id (the U node)")
        .to_string();
    let u_node = arr2
        .first()
        .expect("turn 2 new_messages is non-empty");
    assert_eq!(
        u_node["id"],
        json!(u2_id),
        "the U node is the first new node (it hangs off the assistant leaf): {u_node}"
    );
    assert_eq!(
        u_node["role"],
        json!("user"),
        "the U node has role user: {u_node}"
    );

    // (b) The synthetic notice is the SECOND node — the U node's child, above
    //     the run head.
    let notice = arr2
        .get(1)
        .expect("turn 2 new_messages has at least 2 nodes (U node + notice)");
    assert_eq!(
        notice["role"],
        json!("synthetic"),
        "the notice is the second new node (the U node's child): {notice}"
    );
    assert_eq!(
        notice["content_type"],
        json!("text"),
        "the notice node is a text node: {notice}"
    );
    let notice_id = notice["id"]
        .as_str()
        .expect("the notice node carries an id")
        .to_string();
    let notice_text = text_block_text(notice, "turn 2 notice node");
    assert!(
        notice_text.contains(&format!("@@jd-app {app_id} notice observed:1 notified:2")),
        "the notice stamps observed 1 -> notified 2: {notice_text}"
    );

    // (c) The run head is the third node — the first non-U, non-synthetic
    //     node (the head of the run under the U node).
    let head = arr2
        .get(2)
        .expect("turn 2 new_messages has at least 3 nodes (notice + U + head)");
    assert_ne!(
        head["role"],
        json!("user"),
        "the run head is not a U node: {head}"
    );
    assert_ne!(
        head["role"],
        json!("synthetic"),
        "the run head is not the synthetic notice: {head}"
    );
    let head_id = head["id"]
        .as_str()
        .expect("the run head carries an id")
        .to_string();

    // (5) Confirm the synthetic is GENUINELY between the U node and the head:
    //     read the persisted tree through the public conversation GET and
    //     verify the parent links — the U node hangs off the turn-1 assistant
    //     leaf, the notice hangs off the U node (so the notice sits between the
    //     U node and the head, i.e. on the run's descent path), and the run
    //     head hangs off the notice (NOT the U node).
    let (status, conv) =
        get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {conv}");
    let messages = conv["messages"]
        .as_array()
        .expect("the conversation carries its messages");
    let row = |id: &str| -> Value {
        messages
            .iter()
            .find(|m| m["id"] == json!(id))
            .unwrap_or_else(|| panic!("node {id} must be in the conversation tree: {conv}"))
            .clone()
    };

    let u_row = row(&u2_id);
    assert_eq!(
        u_row["parent_message_id"],
        json!(a1_id),
        "the U node hangs off the turn-1 assistant leaf: {u_row}"
    );

    let notice_row = row(&notice_id);
    assert_eq!(
        notice_row["parent_message_id"],
        json!(u2_id),
        "the notice hangs off the U node — the notice is on the run's descent path: {notice_row}"
    );
    assert_eq!(
        notice_row["variant"],
        json!(1),
        "the notice persists variant 1 (the U node's child, above the head): {notice_row}"
    );
    assert_eq!(
        notice_row["run_id"],
        Value::Null,
        "the notice persists run_id NULL (chat flow: a separate run-boundary node): {notice_row}"
    );

    let head_row = row(&head_id);
    assert_eq!(
        head_row["parent_message_id"],
        json!(notice_id),
        "the run head hangs off the notice (0081 follow-up shape U → N → head): {head_row}"
    );
    assert_eq!(
        head_row["run_id"],
        json!(format!("r_{head_id}")),
        "the run head's run_id is 'r_' || its own id: {head_row}"
    );

    // (6) Branch the run under the U node. The branch-parent must resolve to
    //     the U node — NOT the synthetic notice — even though the notice is
    //     the head's direct parent (the run's descent path U → N → head). The
    //     dense pre-op bvcv map is synced verbatim from turn 2's response
    //     (the post-turn-2 view, exactly what a frontend would hold). No tools
    //     are offered: the new run is a single text node, isolating
    //     branch-parent resolution from the mock's tool-fetching logic.
    let mut branch_body = json!({
        "run_id": format!("r_{head_id}"),
    });
    branch_body["branch_viewed_child_variant"] = turn2["branch_viewed_child_variant"].clone();

    let (status, branch_text) = post_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/branch"),
        &branch_body,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {branch_text}");
    let branch: Value = serde_json::from_str(&branch_text).expect("branch body is JSON");

    // The branch-parent is the run's U node (the head's nearest user ancestor
    // — reached through the synthetic notice), NOT the notice itself, and it
    // is present (a branched run always has a U parent).
    let parent = &branch["parent_message_id"];
    assert!(
        parent.is_string(),
        "a branched run's parent_message_id must be present (a U node id), not null: {branch}"
    );
    assert_eq!(
        parent,
        &json!(u2_id),
        "the branch-parent must be the U node (the head's parent): {branch}"
    );
    assert_ne!(
        parent,
        &json!(notice_id),
        "the branch-parent must NOT be the synthetic notice: {branch}"
    );
    // The new run is a sibling under the same U node — its head is a new
    // variant, and the response's own new_messages head hangs off the U node.
    assert_eq!(
        branch["conversation_id"],
        json!(conv_id),
        "the branch stays in the same conversation: {branch}"
    );
    assert_ne!(
        branch["run_id"],
        json!(format!("r_{head_id}")),
        "the branch produces a NEW run id (a sibling), not the branched one: {branch}"
    );

    // Cleanup: the chat requests never set `application_id`, so the
    // conversation is not job-linked — the DELETE removes only the
    // application row (links_removed 0).
    let (status, del_text) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {del_text}");
    let del_val: Value = serde_json::from_str(&del_text).expect("DELETE body is JSON");
    assert_eq!(
        del_val["status"],
        json!("deleted"),
        "the app is deleted: {del_val}"
    );
    assert_eq!(
        del_val["links_removed"],
        json!(0),
        "the conversation was created without an application_id, so no job link exists: {del_val}"
    );
}

/// Plan 0078 Inc 4 — the `update_application` write guard BLOCKS a blind
/// write. The model fetched the application at revision 1 (the read marker
/// lands on the path), an external `PUT` bumps the live revision to 2, and
/// the next turn's model — the mock, driven by `[MOCK_APP_UPDATE:]` WITHOUT
/// a `[MOCK_APP_REFETCH:]` marker — issues `update_application` straight off
/// the stale observation. The guard must reject it with a FAILED tool_result
/// (`is_error: true`) whose content names both revisions ("you observed
/// revision 1, live is 2"), and the row must be unchanged.
#[tokio::test]
async fn update_guard_blocks_blind_write() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    // (1) Create the application through the public POST (revision 1).
    let (status, create_text) = post_json_status(
        &client,
        &format!("{base_url}/applications"),
        &json!({ "company": "Acme", "job_title": "Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {create_text}");
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let app_id = created["id"]
        .as_str()
        .expect("the create response carries an id")
        .to_string();
    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(
        row["revision"],
        json!(1),
        "a created row must start at revision 1: {row}"
    );

    // (2) Chat turn 1 (a new conversation): `[MOCK_APP_UPDATE:]` alone — the
    //     mock has never observed the app, so it fetches first (the guard's
    //     own re-fetch-first contract), stamping the read marker at revision
    //     1, then ends the turn (fresh, no notice → the plain echo). Both
    //     tools are offered so the mock MAY write — it simply hasn't been
    //     told the data changed yet.
    let (status, turn1_text) = post_json_status(
        &client,
        &format!("{base_url}/"),
        &json!({
            "message": format!("[MOCK_APP_UPDATE: {app_id}] keep this application fresh"),
            "tools": ["get_application", "update_application"],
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
    cleanup.track(&conv_id);
    let a1_id = turn1["assistant_message_id"]
        .as_str()
        .expect("turn 1 carries an assistant_message_id")
        .to_string();

    let new_messages1 = &turn1["new_messages"];
    // The mock emitted the get_application fetch for exactly this app.
    let tool_use1 = node_by_content_type(new_messages1, "tool_use", "turn 1");
    let tu1_block = tool_use1["content"]
        .as_array()
        .expect("turn 1 tool_use node has a content array")
        .first()
        .expect("turn 1 tool_use node has a first content block")
        .clone();
    assert_eq!(
        tu1_block["name"],
        json!("get_application"),
        "the mock fetches first when it has never observed the app: {tu1_block}"
    );
    assert_eq!(
        tu1_block["input"],
        json!({ "id": app_id }),
        "the fetch targets the created application: {tu1_block}"
    );
    // The fetch stamps the read marker at revision 1 (the observation the
    // guard will later compare against).
    let tool_result1 = node_by_content_type(new_messages1, "tool_result", "turn 1");
    let tr1_block = block_of_type(&tool_result1, "tool_result", "turn 1 tool_result node");
    let tr1_content = tr1_block["content"]
        .as_str()
        .expect("the tool_result carries its content string")
        .to_string();
    assert!(
        tr1_content.contains(&format!("@@jd-app {app_id} read observed:1")),
        "the fetch stamps the read marker at revision 1: {tr1_content}"
    );
    // The turn still completes with the model's final text.
    let last1 = new_messages1
        .as_array()
        .expect("turn 1 new_messages is an array")
        .last()
        .expect("turn 1 new_messages is non-empty")
        .clone();
    assert_eq!(
        last1["role"],
        json!("assistant"),
        "turn 1 must end with the assistant text node: {last1}"
    );

    // (3) Bump the application's revision through the public PUT → revision 2.
    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({ "job_title": "Senior Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {put_text}");
    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(
        row["revision"],
        json!(2),
        "the PUT must bump the revision to 2: {row}"
    );

    // (4) Chat turn 2: the staleness scan sees observed 1 < live 2 and
    //     inserts the synthetic notice — but WITHOUT a `[MOCK_APP_REFETCH:]`
    //     marker the mock does NOT re-fetch: it writes BLIND, straight off
    //     the stale observation. The guard must reject the write. The dense
    //     pre-op bvcv map is synced verbatim from turn 1's response.
    let mut turn2_body = json!({
        "conversation_id": conv_id,
        "message": "now bump its score",
        "parent_id": a1_id,
        "tools": ["get_application", "update_application"],
        "model_id": "test-model",
    });
    turn2_body["branch_viewed_child_variant"] = turn1["branch_viewed_child_variant"].clone();

    let (status, turn2_text) = post_json_status(&client, &format!("{base_url}/"), &turn2_body).await;
    assert_eq!(status, StatusCode::OK, "body: {turn2_text}");
    let turn2: Value = serde_json::from_str(&turn2_text).expect("turn 2 body is JSON");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2
        .as_array()
        .expect("turn 2 new_messages is an array");

    // (a) The turn OPENS with the user node, and the synthetic notice is the
    //     SECOND node (the U node's child, above the head — the 0081 follow-up
    //     shape A_leaf → U → N → head).
    let u_node = arr2
        .first()
        .expect("turn 2 new_messages is non-empty")
        .clone();
    assert_eq!(
        u_node["role"],
        json!("user"),
        "turn 2 must open with the user node: {u_node}"
    );
    let notice = arr2
        .get(1)
        .expect("turn 2 new_messages has a notice as its second node")
        .clone();
    assert_eq!(
        notice["role"],
        json!("synthetic"),
        "the notice is the second new node (the U node's child): {notice}"
    );
    let notice_text = text_block_text(&notice, "turn 2 notice node");
    assert!(
        notice_text.contains(&format!("@@jd-app {app_id} notice observed:1 notified:2")),
        "the notice stamps observed 1 -> notified 2: {notice_text}"
    );

    // (b) The mock issued the BLIND write (no re-fetch in this turn).
    let tool_use2 = node_by_content_type(new_messages2, "tool_use", "turn 2");
    let tu2_block = tool_use2["content"]
        .as_array()
        .expect("turn 2 tool_use node has a content array")
        .first()
        .expect("turn 2 tool_use node has a first content block")
        .clone();
    assert_eq!(
        tu2_block["name"],
        json!("update_application"),
        "the stale model writes without re-fetching: {tu2_block}"
    );
    assert_eq!(
        tu2_block["input"],
        json!({ "id": app_id, "fields": { "score": 12 } }),
        "the blind write targets the stale application: {tu2_block}"
    );
    let tu2_id = tu2_block["id"]
        .as_str()
        .expect("the ToolUse block carries an id")
        .to_string();

    // (c) The guard rejected it: a FAILED tool_result (`is_error: true`)
    //     whose content carries the raw error detail with BOTH revisions.
    let tool_result2 = node_by_content_type(new_messages2, "tool_result", "turn 2");
    let tr2_block = block_of_type(&tool_result2, "tool_result", "turn 2 tool_result node");
    assert_eq!(
        tr2_block["tool_use_id"],
        json!(tu2_id),
        "the failed tool_result references the blind write's ToolUse: {tr2_block}"
    );
    assert_eq!(
        tr2_block["is_error"],
        json!(true),
        "the blocked write surfaces as a failed tool_result: {tr2_block}"
    );
    let tr2_content = tr2_block["content"]
        .as_str()
        .expect("the failed tool_result carries its content string")
        .to_string();
    assert!(
        tr2_content.contains("changed since you last saw it"),
        "the guard's error names the staleness: {tr2_content}"
    );
    assert!(
        tr2_content.contains("you observed revision 1, live is 2"),
        "the guard's error carries both revisions: {tr2_content}"
    );

    // (d) The run still completes (the model sees the failure and ends).
    let last = arr2
        .last()
        .expect("turn 2 new_messages is non-empty")
        .clone();
    assert_eq!(
        last["role"],
        json!("assistant"),
        "turn 2 must end with the assistant text node: {last}"
    );
    assert_eq!(
        last["content_type"],
        json!("text"),
        "the turn's final node is a text node: {last}"
    );

    // (e) The row is UNCHANGED: the blocked write never landed.
    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(
        row["revision"],
        json!(2),
        "the blocked write must not bump the revision: {row}"
    );
    assert_eq!(
        row["score"],
        Value::Null,
        "the blocked write must not change the score: {row}"
    );

    // Cleanup: the chat requests never set `application_id`, so the
    // conversation is not job-linked — the DELETE removes only the
    // application row (links_removed 0).
    let (status, del_text) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {del_text}");
    let del_val: Value = serde_json::from_str(&del_text).expect("DELETE body is JSON");
    assert_eq!(del_val["status"], json!("deleted"));
    assert_eq!(
        del_val["links_removed"],
        json!(0),
        "the conversation was created without an application_id, so no job link exists: {del_val}"
    );
}

/// Plan 0078 Inc 4 — the `update_application` write guard PASSES after a
/// re-fetch. Same setup as `update_guard_blocks_blind_write` (fetch at
/// revision 1, external `PUT` to revision 2), but the mock is driven by
/// BOTH `[MOCK_APP_REFETCH:]` and `[MOCK_APP_UPDATE:]`: the notice makes it
/// re-fetch FIRST (the read marker advances to 2, with the updated row),
/// and only then does it write. The guard sees observed 2 == live 2 and
/// lets the write through — the revision bumps to 3 and the tool_result
/// stamps `@@jd-app <id> write observed:3`.
#[tokio::test]
async fn update_guard_passes_after_refetch() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    // (1) Create the application through the public POST (revision 1).
    let (status, create_text) = post_json_status(
        &client,
        &format!("{base_url}/applications"),
        &json!({ "company": "Acme", "job_title": "Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {create_text}");
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let app_id = created["id"]
        .as_str()
        .expect("the create response carries an id")
        .to_string();
    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(
        row["revision"],
        json!(1),
        "a created row must start at revision 1: {row}"
    );

    // (2) Chat turn 1 (a new conversation): both markers — the mock fetches
    //     first (never observed), stamping the read marker at revision 1,
    //     then ends with the REFETCH gate's fresh reply (noted, up to date).
    let (status, turn1_text) = post_json_status(
        &client,
        &format!("{base_url}/"),
        &json!({
            "message": format!("[MOCK_APP_REFETCH: {app_id}] [MOCK_APP_UPDATE: {app_id}] keep this application fresh"),
            "tools": ["get_application", "update_application"],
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
    cleanup.track(&conv_id);
    let a1_id = turn1["assistant_message_id"]
        .as_str()
        .expect("turn 1 carries an assistant_message_id")
        .to_string();

    let new_messages1 = &turn1["new_messages"];
    // The mock emitted the get_application fetch for exactly this app.
    let tool_use1 = node_by_content_type(new_messages1, "tool_use", "turn 1");
    let tu1_block = tool_use1["content"]
        .as_array()
        .expect("turn 1 tool_use node has a content array")
        .first()
        .expect("turn 1 tool_use node has a first content block")
        .clone();
    assert_eq!(
        tu1_block["name"],
        json!("get_application"),
        "the mock fetches first when it has never observed the app: {tu1_block}"
    );
    assert_eq!(
        tu1_block["input"],
        json!({ "id": app_id }),
        "the fetch targets the created application: {tu1_block}"
    );
    // The fetch stamps the read marker at revision 1.
    let tool_result1 = node_by_content_type(new_messages1, "tool_result", "turn 1");
    let tr1_block = block_of_type(&tool_result1, "tool_result", "turn 1 tool_result node");
    let tr1_content = tr1_block["content"]
        .as_str()
        .expect("the tool_result carries its content string")
        .to_string();
    assert!(
        tr1_content.contains(&format!("@@jd-app {app_id} read observed:1")),
        "the fetch stamps the read marker at revision 1: {tr1_content}"
    );
    // The turn ends with the REFETCH gate's fresh reply (the app is observed
    // and no notice exists yet) — no write on turn 1.
    let last1 = new_messages1
        .as_array()
        .expect("turn 1 new_messages is an array")
        .last()
        .expect("turn 1 new_messages is non-empty")
        .clone();
    assert_eq!(
        last1["role"],
        json!("assistant"),
        "turn 1 must end with the assistant text node: {last1}"
    );
    assert_eq!(
        text_block_text(&last1, "turn 1 final node"),
        "app data is up to date",
        "turn 1 is fresh — the REFETCH gate reports up-to-date data and the mock does not write: {last1}"
    );

    // (3) Bump the application's revision through the public PUT → revision 2.
    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({ "job_title": "Senior Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {put_text}");
    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(
        row["revision"],
        json!(2),
        "the PUT must bump the revision to 2: {row}"
    );

    // (4) Chat turn 2: the notice fires (observed 1 < live 2). The mock
    //     RE-FETCHES FIRST (advancing the read marker to 2), and only then
    //     writes — the guard sees observed 2 == live 2 and lets it through.
    //     The dense pre-op bvcv map is synced verbatim from turn 1's response.
    let mut turn2_body = json!({
        "conversation_id": conv_id,
        "message": "update the score to match the new title",
        "parent_id": a1_id,
        "tools": ["get_application", "update_application"],
        "model_id": "test-model",
    });
    turn2_body["branch_viewed_child_variant"] = turn1["branch_viewed_child_variant"].clone();

    let (status, turn2_text) = post_json_status(&client, &format!("{base_url}/"), &turn2_body).await;
    assert_eq!(status, StatusCode::OK, "body: {turn2_text}");
    let turn2: Value = serde_json::from_str(&turn2_text).expect("turn 2 body is JSON");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2
        .as_array()
        .expect("turn 2 new_messages is an array");

    // (a) The turn OPENS with the user node, and the synthetic notice is the
    //     SECOND node (the U node's child, above the head — the 0081 follow-up
    //     shape A_leaf → U → N → head).
    let u_node = arr2
        .first()
        .expect("turn 2 new_messages is non-empty")
        .clone();
    assert_eq!(
        u_node["role"],
        json!("user"),
        "turn 2 must open with the user node: {u_node}"
    );
    let notice = arr2
        .get(1)
        .expect("turn 2 new_messages has a notice as its second node")
        .clone();
    assert_eq!(
        notice["role"],
        json!("synthetic"),
        "the notice is the second new node (the U node's child): {notice}"
    );
    let notice_text = text_block_text(&notice, "turn 2 notice node");
    assert!(
        notice_text.contains(&format!("@@jd-app {app_id} notice observed:1 notified:2")),
        "the notice stamps observed 1 -> notified 2: {notice_text}"
    );

    // (b) The run carries exactly two tool calls, in chain order: the
    //     RE-FETCH first (the run head), then the WRITE.
    let tu_nodes: Vec<Value> = arr2
        .iter()
        .filter(|n| n["content_type"] == json!("tool_use"))
        .cloned()
        .collect();
    assert_eq!(
        tu_nodes.len(),
        2,
        "turn 2 carries exactly two tool calls (re-fetch + write): {tu_nodes:?}"
    );
    let fetch_tu = tu_nodes[0]["content"]
        .as_array()
        .expect("the re-fetch tool_use node has a content array")
        .first()
        .expect("the re-fetch tool_use node has a first content block")
        .clone();
    assert_eq!(
        fetch_tu["name"],
        json!("get_application"),
        "the run head is the re-fetch: {fetch_tu}"
    );
    assert_eq!(
        fetch_tu["input"],
        json!({ "id": app_id }),
        "the re-fetch targets the same application: {fetch_tu}"
    );
    let write_tu = tu_nodes[1]["content"]
        .as_array()
        .expect("the write tool_use node has a content array")
        .first()
        .expect("the write tool_use node has a first content block")
        .clone();
    assert_eq!(
        write_tu["name"],
        json!("update_application"),
        "the second tool call is the write: {write_tu}"
    );
    assert_eq!(
        write_tu["input"],
        json!({ "id": app_id, "fields": { "score": 12 } }),
        "the write targets the application with the intended field: {write_tu}"
    );

    // (c) The re-fetch tool_result stamps the read marker at revision 2 and
    //     carries the UPDATED row (the model saw the PUT's data).
    let tr_nodes: Vec<Value> = arr2
        .iter()
        .filter(|n| n["content_type"] == json!("tool_result"))
        .cloned()
        .collect();
    assert_eq!(
        tr_nodes.len(),
        2,
        "turn 2 carries exactly two tool results (re-fetch + write): {tr_nodes:?}"
    );
    let mut refetch_tr: Option<Value> = None;
    let mut write_tr: Option<Value> = None;
    for node in &tr_nodes {
        let block = block_of_type(node, "tool_result", "turn 2 tool_result node");
        let content = block["content"].as_str().unwrap_or_default();
        if content.contains(&format!("@@jd-app {app_id} read observed:2")) {
            refetch_tr = Some(block.clone());
        }
        if content.contains(&format!("@@jd-app {app_id} write observed:3")) {
            write_tr = Some(block.clone());
        }
    }
    let refetch_tr = refetch_tr.unwrap_or_else(|| {
        panic!("turn 2 must carry the re-fetch tool_result stamping read observed:2: {tr_nodes:?}")
    });
    let refetch_content = refetch_tr["content"]
        .as_str()
        .expect("the re-fetch tool_result carries its content string")
        .to_string();
    assert!(
        refetch_content.contains("\"job_title\":\"Senior Backend Engineer\""),
        "the re-fetch result carries the updated row the PUT wrote: {refetch_content}"
    );

    // (d) The write PASSED the guard: a successful tool_result (is_error
    //     false) stamping the write marker at the NEW revision, carrying
    //     the written field.
    let write_tr = write_tr
        .unwrap_or_else(|| panic!("turn 2 must carry the write tool_result stamping write observed:3: {tr_nodes:?}"));
    assert_eq!(
        write_tr["is_error"],
        json!(false),
        "the guard let the post-refetch write through: {write_tr}"
    );
    let write_content = write_tr["content"]
        .as_str()
        .expect("the write tool_result carries its content string")
        .to_string();
    assert!(
        write_content.starts_with(&format!("@@jd-app {app_id} write observed:3\n")),
        "the write stamps the marker at the new revision: {write_content}"
    );
    assert!(
        write_content.contains("\"score\":12"),
        "the write result carries the written field: {write_content}"
    );

    // (e) The turn still completes with the model's final text.
    let last = arr2
        .last()
        .expect("turn 2 new_messages is non-empty")
        .clone();
    assert_eq!(
        last["role"],
        json!("assistant"),
        "turn 2 must end with the assistant text node: {last}"
    );
    assert_eq!(
        last["content_type"],
        json!("text"),
        "the turn's final node is a text node: {last}"
    );

    // (f) The row reflects the write: revision bumped to 3, score set.
    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(
        row["revision"],
        json!(3),
        "the guard-passing write must bump the revision to 3: {row}"
    );
    assert_eq!(
        row["score"],
        json!(12),
        "the guard-passing write must set the score: {row}"
    );

    // Cleanup: the chat requests never set `application_id`, so the
    // conversation is not job-linked — the DELETE removes only the
    // application row (links_removed 0).
    let (status, del_text) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {del_text}");
    let del_val: Value = serde_json::from_str(&del_text).expect("DELETE body is JSON");
    assert_eq!(del_val["status"], json!("deleted"));
    assert_eq!(
        del_val["links_removed"],
        json!(0),
        "the conversation was created without an application_id, so no job link exists: {del_val}"
    );
}

/// Plan 0078 B — the branch-flow staleness notice. When a branch re-scans a
/// viewed path that is stale, the synthetic notice is persisted UNDER the U
/// node (not above it, as in the chat flow) and the new run head hangs off the
/// notice: `U → [v1 (variant 1, untouched), N (variant 2) → v2_head (variant
/// 1)]`. v1's path stays byte-identical (cache-invariant). Asserts the full
/// persisted shape through the public conversation GET (the frontend's own
/// read path) and the response contract.
#[tokio::test]
async fn branch_notice_under_user_node() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    let base = setup_branch_base(&client, &base_url).await;
    cleanup.track(&base.conv_id);
    let state = establish_noticed_branch(&client, &base_url, base).await;

    // (a) Response contract: the branch-parent is the U node (resolved through
    //     N), the new branch's topmost child is the notice (variant 2), and
    //     new_messages opens with N then the run head.
    let branch = &state.branch;
    assert_eq!(
        branch["parent_message_id"],
        json!(state.u2_id),
        "the branch-parent is the U node (the head's parent, resolved through N): {branch}"
    );
    assert_eq!(
        branch["variant"],
        json!(2),
        "the new branch's topmost child is the notice at variant 2 (v1 is variant 1): {branch}"
    );
    assert_eq!(
        branch["conversation_id"],
        json!(state.conv_id),
        "the branch stays in the same conversation: {branch}"
    );
    assert_ne!(
        branch["run_id"],
        json!(format!("r_{}", state.head2_id)),
        "the branch produces a NEW run id (a sibling), not the branched one: {branch}"
    );
    let new_messages = &branch["new_messages"];
    let arr = new_messages
        .as_array()
        .expect("branch new_messages is an array");
    let notice = arr.first().expect("the stale branch opens with the notice");
    assert_eq!(
        notice["role"],
        json!("synthetic"),
        "the branch opens with the notice: {notice}"
    );
    assert_eq!(
        notice["id"],
        json!(state.notice_id),
        "the response's first node is the notice: {notice}"
    );
    assert_eq!(
        notice["content_type"],
        json!("text"),
        "the notice is a text node: {notice}"
    );

    // (b) The notice body: the [System notice] preamble plus the marker line
    //     stamping observed 1 → notified 2.
    let notice_text = text_block_text(notice, "branch notice node");
    assert!(
        notice_text.contains("[System notice]"),
        "the notice carries the [System notice] preamble: {notice_text}"
    );
    assert!(
        notice_text.contains(&format!(
            "@@jd-app {} notice observed:1 notified:2",
            state.app_id
        )),
        "the notice stamps observed 1 -> notified 2: {notice_text}"
    );

    // (c) The mock re-fetched: the new run's first tool call is a
    //     get_application for this app (notified 2 > read 1).
    let tool_use = node_by_content_type(new_messages, "tool_use", "branch");
    let tu_block = block_of_type(&tool_use, "tool_use", "branch tool_use node");
    assert_eq!(
        tu_block["name"],
        json!("get_application"),
        "the re-fetch goes through get_application: {tu_block}"
    );
    assert_eq!(
        tu_block["input"],
        json!({ "id": state.app_id }),
        "the re-fetch targets the same application: {tu_block}"
    );

    // (d) Persisted shape (through the public conversation GET): N under U2 at
    //     variant 2, v1 (head2) untouched at variant 1, the new head under N at
    //     variant 1, and U2's bvcv repointed to N's variant (2).
    let (status, conv) =
        get_parsed(&client, &format!("{base_url}/conversations/{}", state.conv_id)).await;
    assert_eq!(status, StatusCode::OK, "body: {conv}");
    let messages = conv["messages"]
        .as_array()
        .expect("the conversation carries its messages");
    let row = |id: &str| -> Value {
        messages
            .iter()
            .find(|m| m["id"] == json!(id))
            .unwrap_or_else(|| panic!("node {id} must be in the conversation tree: {conv}"))
            .clone()
    };

    let u_row = row(&state.u2_id);
    assert_eq!(u_row["role"], json!("user"), "the branch parent is the U node: {u_row}");
    assert_eq!(
        u_row["branch_viewed_child_variant"],
        json!(2),
        "U2's bvcv is repointed to the notice's variant (2): {u_row}"
    );

    let n_row = row(&state.notice_id);
    assert_eq!(n_row["role"], json!("synthetic"), "the notice is synthetic: {n_row}");
    assert_eq!(
        n_row["content_type"],
        json!("text"),
        "the notice is a text node: {n_row}"
    );
    assert_eq!(
        n_row["parent_message_id"],
        json!(state.u2_id),
        "the notice hangs UNDER the U node (the 0078 B shape): {n_row}"
    );
    assert_eq!(
        n_row["variant"],
        json!(2),
        "the notice sits at variant 2 (one past v1's variant 1): {n_row}"
    );
    assert_eq!(
        n_row["run_id"],
        json!(format!("r_{}", state.v2_head_id)),
        "the branch-flow notice is a member of the new run: its run_id is the run's id ('r_' || the new head's id): {n_row}"
    );
    assert_eq!(
        n_row["branch_viewed_child_variant"],
        json!(0),
        "the notice is a non-U node (bvcv 0, never keyed): {n_row}"
    );

    // v1 (the original run2 head) is untouched: still under U2 at variant 1,
    // its own run_id intact — the below-U placement keeps v1's path
    // byte-identical.
    let head2_row = row(&state.head2_id);
    assert_eq!(
        head2_row["parent_message_id"],
        json!(state.u2_id),
        "v1 (the original run head) is untouched under U2: {head2_row}"
    );
    assert_eq!(head2_row["variant"], json!(1), "v1 keeps variant 1: {head2_row}");
    assert_eq!(
        head2_row["run_id"],
        json!(format!("r_{}", state.head2_id)),
        "v1's run_id is unchanged: {head2_row}"
    );

    // The new run head hangs off the notice at variant 1 (U → N → head).
    let v2_row = row(&state.v2_head_id);
    assert_eq!(
        v2_row["parent_message_id"],
        json!(state.notice_id),
        "the new run head hangs off the notice (U → N → head): {v2_row}"
    );
    assert_eq!(
        v2_row["variant"],
        json!(1),
        "the new run head is variant 1 under the notice: {v2_row}"
    );
    assert_eq!(
        v2_row["run_id"],
        json!(format!("r_{}", state.v2_head_id)),
        "the new run head's run_id is 'r_' || its own id: {v2_row}"
    );

    // Run internals: the node below the new head (the re-fetch tool_result)
    // is a member of the same run — its run_id is the run's id too.
    let v2_internal = messages
        .iter()
        .find(|m| m["parent_message_id"] == json!(state.v2_head_id))
        .unwrap_or_else(|| panic!("the new run head must have a run-internal child: {conv}"))
        .clone();
    assert_eq!(
        v2_internal["run_id"],
        json!(format!("r_{}", state.v2_head_id)),
        "the run-internal member carries the new run's run_id: {v2_internal}"
    );

    delete_app(&client, &base_url, &state.app_id).await;
}

/// Plan 0078 B — the quiet branch: when a branch re-scans a viewed path that is
/// NOT stale (no revision bump), there is no notice — the new run head hangs
/// directly under the U node at the next variant, exactly today's behavior.
/// Asserts the response and the persisted shape.
#[tokio::test]
async fn branch_quiet_head_directly_under_user_node() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    let base = setup_branch_base(&client, &base_url).await;
    cleanup.track(&base.conv_id);
    let app_id = base.app_id.clone();

    // Branch from run2's head with NO external PUT: the re-scan sees
    // observed 1 == live 1 → not stale → no notice.
    let mut branch_body = json!({
        "run_id": format!("r_{}", base.head2_id),
        "tools": ["get_application"],
    });
    branch_body["branch_viewed_child_variant"] = base.turn2_bvcv.clone();
    let (status, branch_text) = post_json_status(
        &client,
        &format!("{base_url}/conversations/{}/branch", base.conv_id),
        &branch_body,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {branch_text}");
    let branch: Value = serde_json::from_str(&branch_text).expect("branch body is JSON");

    // (a) No notice: new_messages opens with the run head (not synthetic), and
    //     the branch-parent is the U node at variant 2 (head directly under U).
    let new_messages = &branch["new_messages"];
    let arr = new_messages
        .as_array()
        .expect("branch new_messages is an array");
    let first = arr.first().expect("a quiet branch's new_messages is non-empty");
    assert_ne!(
        first["role"],
        json!("synthetic"),
        "a quiet branch must NOT open with a synthetic notice: {first}"
    );
    assert_eq!(
        branch["parent_message_id"],
        json!(base.u2_id),
        "the branch-parent is the U node: {branch}"
    );
    assert_eq!(
        branch["variant"],
        json!(2),
        "the new run head is variant 2 directly under U (v1 is variant 1): {branch}"
    );
    let v2_head_id = first["id"]
        .as_str()
        .expect("the new run head carries an id")
        .to_string();
    assert_eq!(
        branch["run_id"],
        json!(format!("r_{v2_head_id}")),
        "the new run head's run_id is 'r_' || its own id: {branch}"
    );

    // (b) The mock did NOT re-fetch: the quiet run is a single text node
    //     ("app data is up to date"), so new_messages has exactly one node.
    assert_eq!(
        arr.len(),
        1,
        "the quiet run (no re-fetch) is a single text node: {new_messages}"
    );
    assert_eq!(
        first["content_type"],
        json!("text"),
        "the quiet run head is a text node: {first}"
    );

    // (c) Persisted shape: the new head hangs directly under U2 at variant 2
    //     (NOT under a notice), and U2's bvcv is repointed to 2.
    let (status, conv) =
        get_parsed(&client, &format!("{base_url}/conversations/{}", base.conv_id)).await;
    assert_eq!(status, StatusCode::OK, "body: {conv}");
    let messages = conv["messages"]
        .as_array()
        .expect("the conversation carries its messages");
    let row = |id: &str| -> Value {
        messages
            .iter()
            .find(|m| m["id"] == json!(id))
            .unwrap_or_else(|| panic!("node {id} must be in the conversation tree: {conv}"))
            .clone()
    };

    // No synthetic node exists anywhere in the conversation.
    let any_synthetic = messages
        .iter()
        .any(|m| m["role"] == json!("synthetic"));
    assert!(!any_synthetic, "a quiet branch must not persist a synthetic notice: {conv}");

    let u_row = row(&base.u2_id);
    assert_eq!(
        u_row["branch_viewed_child_variant"],
        json!(2),
        "U2's bvcv is repointed to the new head's variant (2): {u_row}"
    );

    let v2_row = row(&v2_head_id);
    assert_eq!(
        v2_row["parent_message_id"],
        json!(base.u2_id),
        "the new run head hangs directly under U2 (no notice): {v2_row}"
    );
    assert_eq!(
        v2_row["variant"],
        json!(2),
        "the new run head is variant 2 directly under U: {v2_row}"
    );
    assert_eq!(
        v2_row["run_id"],
        json!(format!("r_{v2_head_id}")),
        "the new run head's run_id is 'r_' || its own id: {v2_row}"
    );
    // v1 (the original run2 head) is untouched at variant 1.
    let head2_row = row(&base.head2_id);
    assert_eq!(head2_row["variant"], json!(1), "v1 keeps variant 1: {head2_row}");

    delete_app(&client, &base_url, &app_id).await;
}

/// Plan 0078 B — a repeated branch from a noticed head. From the branch-notice
/// state (U → [v1, N → v2_head]), branch AGAIN from v2_head (whose parent is N).
/// The branch point must resolve THROUGH N back to U (not become a sibling
/// under N, which would give N two children and 500 the walker). The re-scan
/// sees the read marker (observed 1) but the notice N sits BELOW U and is
/// excluded, so it is still stale → a second notice N2 (variant 3) fires under
/// U, with the new head beneath it. No 500, walker intact.
#[tokio::test]
async fn branch_from_noticed_head_resolves_through_notice() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    let base = setup_branch_base(&client, &base_url).await;
    cleanup.track(&base.conv_id);
    let first = establish_noticed_branch(&client, &base_url, base).await;

    // Branch AGAIN from v2_head (the head under the first notice). The dense
    // pre-op bvcv map is synced verbatim from the first branch's response.
    let mut branch2_body = json!({
        "run_id": format!("r_{}", first.v2_head_id),
        "tools": ["get_application"],
    });
    branch2_body["branch_viewed_child_variant"] =
        first.branch["branch_viewed_child_variant"].clone();
    let (status, branch2_text) = post_json_status(
        &client,
        &format!("{base_url}/conversations/{}/branch", first.conv_id),
        &branch2_body,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a branch from a noticed head must not 500 (walker intact): {branch2_text}"
    );
    let branch2: Value = serde_json::from_str(&branch2_text).expect("branch 2 body is JSON");

    // (a) The branch point resolved THROUGH N back to U (NOT a sibling under
    //     N): parent is U2, and the topmost child is a NEW notice N2 at
    //     variant 3 (one past the first notice's variant 2).
    assert_eq!(
        branch2["parent_message_id"],
        json!(first.u2_id),
        "the branch point resolves through N back to U: {branch2}"
    );
    assert_eq!(
        branch2["variant"],
        json!(3),
        "N2 sits at variant 3 (one past N1's variant 2): {branch2}"
    );
    let new_messages2 = &branch2["new_messages"];
    let arr2 = new_messages2
        .as_array()
        .expect("branch 2 new_messages is an array");
    let n2 = arr2.first().expect("the second branch opens with its notice");
    assert_eq!(
        n2["role"],
        json!("synthetic"),
        "the second branch opens with a new notice N2 (still stale): {n2}"
    );
    let n2_id = n2["id"].as_str().expect("N2 carries an id").to_string();
    let v3_head = arr2.get(1).expect("N2 is followed by the new run head");
    let v3_head_id = v3_head["id"].as_str().expect("v3 head carries an id").to_string();

    // (b) N2's body is the same stale marker (observed 1 → notified 2 — the
    //     re-scan still sees only the turn-1 read marker; N1 is below U).
    let n2_text = text_block_text(n2, "N2 node");
    assert!(
        n2_text.contains(&format!(
            "@@jd-app {} notice observed:1 notified:2",
            first.app_id
        )),
        "N2 re-notifies the same stale observation: {n2_text}"
    );

    // (c) Persisted shape: N2 under U2 at variant 3, the new head under N2 at
    //     variant 1, U2's bvcv repointed to 3, and v1 (variant 1) + N1
    //     (variant 2) untouched.
    let (status, conv) =
        get_parsed(&client, &format!("{base_url}/conversations/{}", first.conv_id)).await;
    assert_eq!(status, StatusCode::OK, "body: {conv}");
    let messages = conv["messages"]
        .as_array()
        .expect("the conversation carries its messages");
    let row = |id: &str| -> Value {
        messages
            .iter()
            .find(|m| m["id"] == json!(id))
            .unwrap_or_else(|| panic!("node {id} must be in the conversation tree: {conv}"))
            .clone()
    };

    let u_row = row(&first.u2_id);
    assert_eq!(
        u_row["branch_viewed_child_variant"],
        json!(3),
        "U2's bvcv is repointed to N2's variant (3): {u_row}"
    );

    let n2_row = row(&n2_id);
    assert_eq!(
        n2_row["parent_message_id"],
        json!(first.u2_id),
        "N2 hangs under U2 (NOT under N1 — that would give N1 two children): {n2_row}"
    );
    assert_eq!(
        n2_row["variant"],
        json!(3),
        "N2 sits at variant 3: {n2_row}"
    );
    assert_eq!(n2_row["role"], json!("synthetic"), "N2 is synthetic: {n2_row}");

    let v3_row = row(&v3_head_id);
    assert_eq!(
        v3_row["parent_message_id"],
        json!(n2_id),
        "the new head hangs under N2: {v3_row}"
    );
    assert_eq!(
        v3_row["variant"],
        json!(1),
        "the new head is variant 1 under N2: {v3_row}"
    );
    assert_eq!(
        v3_row["run_id"],
        json!(format!("r_{v3_head_id}")),
        "the new head's run_id is 'r_' || its own id: {v3_row}"
    );

    // N1 and v1 are untouched: N1 still under U2 at variant 2, v1 at variant 1.
    let n1_row = row(&first.notice_id);
    assert_eq!(n1_row["variant"], json!(2), "N1 keeps variant 2: {n1_row}");
    assert_eq!(
        n1_row["parent_message_id"],
        json!(first.u2_id),
        "N1 is still under U2: {n1_row}"
    );
    let head2_row = row(&first.head2_id);
    assert_eq!(head2_row["variant"], json!(1), "v1 keeps variant 1: {head2_row}");

    delete_app(&client, &base_url, &first.app_id).await;
}

/// Plan 0078 B — forking a noticed path pins the fork renumbering fix. From
/// the branch-notice state (U2 → [v1, N → v2_head → …]), fork the viewed path.
/// The cloned U' must carry bvcv 1, its cloned notice N' must sit at variant 1
/// (under a cloned U, the previous copy is a user node), and the cloned head'
/// must hang off N' at variant 1 with a fresh run id — so the clone's walked
/// path is intact.
#[tokio::test]
async fn fork_of_noticed_path_keeps_walked_path_intact() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    let base = setup_branch_base(&client, &base_url).await;
    cleanup.track(&base.conv_id);
    let state = establish_noticed_branch(&client, &base_url, base).await;

    // Fork the viewed path, truncated at the branch's final text node (on the
    // selected path: U2 → N → v2_head → … → final text). The dense pre-op bvcv
    // map is synced verbatim from the branch's response.
    let fork_point = state.branch["assistant_message_id"]
        .as_str()
        .expect("the branch carries an assistant_message_id (its final text node)")
        .to_string();
    let mut fork_body = json!({
        "forking_point_id": fork_point,
    });
    fork_body["branch_viewed_child_variant"] =
        state.branch["branch_viewed_child_variant"].clone();
    let (status, fork_text) = post_json_status(
        &client,
        &format!("{base_url}/conversations/{}/fork", state.conv_id),
        &fork_body,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "forking a noticed path must not fail: {fork_text}");
    let fork: Value = serde_json::from_str(&fork_text).expect("fork body is JSON");
    let fork_id = fork["id"]
        .as_str()
        .expect("the fork response carries a new conversation id")
        .to_string();
    assert_ne!(
        fork_id, state.conv_id,
        "the fork is a NEW conversation: {fork}"
    );
    cleanup.track(&fork_id);

    // The clone's walked path is the linearized root→forking-point prefix. Find
    // the cloned notice (the only synthetic in the fork) and assert its shape.
    let (status, conv) = get_parsed(&client, &format!("{base_url}/conversations/{fork_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {conv}");
    let messages = conv["messages"]
        .as_array()
        .expect("the forked conversation carries its messages");
    let synthetics: Vec<Value> = messages
        .iter()
        .filter(|m| m["role"] == json!("synthetic"))
        .cloned()
        .collect();
    assert_eq!(
        synthetics.len(),
        1,
        "the clone carries exactly one cloned notice: {conv}"
    );
    let n_clone = &synthetics[0];
    let n_clone_id = n_clone["id"].as_str().expect("the cloned notice carries an id").to_string();

    // The cloned notice sits at variant 1 (its only child in the linearized
    // clone), and its parent is a cloned U node.
    assert_eq!(
        n_clone["variant"],
        json!(1),
        "the cloned notice is at variant 1 (the forking.rs renumbering fix): {n_clone}"
    );
    let n_parent_id = n_clone["parent_message_id"]
        .as_str()
        .expect("the cloned notice has a parent (the cloned U node)")
        .to_string();
    let u_clone = messages
        .iter()
        .find(|m| m["id"] == json!(n_parent_id))
        .unwrap_or_else(|| panic!("the cloned notice's parent must be in the fork: {conv}"))
        .clone();
    assert_eq!(
        u_clone["role"],
        json!("user"),
        "the cloned notice hangs under a cloned U node: {u_clone}"
    );
    assert_eq!(
        u_clone["branch_viewed_child_variant"],
        json!(1),
        "the cloned U's bvcv is 1 (its viewed child is the cloned notice): {u_clone}"
    );

    // The cloned head hangs off the cloned notice at variant 1 with a fresh
    // run id ('r_' || the cloned head's own id).
    let head_clone: Vec<Value> = messages
        .iter()
        .filter(|m| m["parent_message_id"] == json!(n_clone_id))
        .cloned()
        .collect();
    assert_eq!(
        head_clone.len(),
        1,
        "the cloned notice has exactly one child (the cloned head): {conv}"
    );
    let head_clone = &head_clone[0];
    let head_clone_id = head_clone["id"].as_str().expect("the cloned head carries an id").to_string();
    assert_eq!(
        head_clone["variant"],
        json!(1),
        "the cloned head is variant 1 under the cloned notice: {head_clone}"
    );
    assert_eq!(
        head_clone["run_id"],
        json!(format!("r_{head_clone_id}")),
        "the cloned head's run_id is 'r_' || its own id: {head_clone}"
    );

    // The cloned notice is a member of the cloned run (the branch-flow shape
    // is preserved by the clone): its run_id is the cloned run's id
    // ('r_' || the cloned head's id) — not NULL.
    assert_eq!(
        n_clone["run_id"],
        json!(format!("r_{head_clone_id}")),
        "the cloned notice carries the cloned run's run_id (the branch-flow N is a run member): {n_clone}"
    );

    // The forked conversation is structurally clean: the clone is a
    // consistent linearization (no dangling variants, no childless U — the
    // cloned U' has the cloned notice as its child — no truncated run).
    let (status, val) = validate(&client, &base_url, &fork_id).await;
    assert_eq!(status, StatusCode::OK, "the forked conversation validates: {val}");
    assert_eq!(
        val["violations"],
        json!([]),
        "the forked conversation carries no structural violations: {val}"
    );

    delete_app(&client, &base_url, &state.app_id).await;
}

/// Plan 0078 F4 — deleting a branch-noticed run (single mode): the run's
/// topmost node is the staleness notice N (a run member after fix 1), so the
/// subtree delete removes N and the whole new run, repacks the surviving
/// sibling (v1) dense, and clamps U2's bvcv to the last survivor. Driven
/// through the public DELETE run endpoint with the dense pre-op map synced
/// verbatim from the branch's response.
#[tokio::test]
async fn delete_noticed_run_single_mode_removes_notice_and_repacks() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    let base = setup_branch_base(&client, &base_url).await;
    cleanup.track(&base.conv_id);
    let state = establish_noticed_branch(&client, &base_url, base).await;

    // Single-mode run delete of the branch-noticed run. The dense pre-op map
    // is synced verbatim from the branch's response ({u1: 1, u2: 2}).
    let mut delete_body = json!({ "delete_sibling_set": false });
    delete_body["branch_viewed_child_variant"] =
        state.branch["branch_viewed_child_variant"].clone();
    let (status, delete_text) = delete_json_status(
        &client,
        &format!(
            "{base_url}/conversations/{}/runs/r_{}",
            state.conv_id, state.v2_head_id
        ),
        &delete_body,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "deleting a branch-noticed run (single mode) must succeed: {delete_text}"
    );
    let delete_val: Value = serde_json::from_str(&delete_text).expect("delete body is JSON");
    assert_eq!(
        delete_val["status"],
        json!("deleted"),
        "the run is deleted: {delete_val}"
    );

    // Post-op dense map: U2's bvcv clamps from 2 (the deleted notice's
    // variant) to 1 (the only survivor, v1 at repacked variant 1); U1 is
    // untouched.
    let resp_bvcv = &delete_val["branch_viewed_child_variant"];
    assert_eq!(
        resp_bvcv[&state.u2_id],
        json!(1),
        "U2's bvcv clamps to v1 (the only surviving child): {delete_val}"
    );
    assert_eq!(
        resp_bvcv[&state.u1_id],
        json!(1),
        "U1's entry is untouched: {delete_val}"
    );
    assert_eq!(
        resp_bvcv.as_object().expect("the post-op bvcv map is an object").len(),
        2,
        "the post-op map carries exactly U1 + U2 (both still have children): {delete_val}"
    );

    // Persisted shape (through the public conversation GET): the notice and
    // the whole new run are gone; v1 survives repacked at variant 1 with its
    // run_id intact; U2's stored bvcv is 1.
    let (status, conv) =
        get_parsed(&client, &format!("{base_url}/conversations/{}", state.conv_id)).await;
    assert_eq!(status, StatusCode::OK, "body: {conv}");
    let messages = conv["messages"]
        .as_array()
        .expect("the conversation carries its messages");
    let has_row = |id: &str| messages.iter().any(|m| m["id"] == json!(id));
    assert!(
        !has_row(&state.notice_id),
        "the staleness notice is deleted (it is the run's topmost node): {conv}"
    );
    assert!(
        !has_row(&state.v2_head_id),
        "the new run head is deleted: {conv}"
    );
    let synthetics: Vec<Value> = messages
        .iter()
        .filter(|m| m["role"] == json!("synthetic"))
        .cloned()
        .collect();
    assert!(
        synthetics.is_empty(),
        "no synthetic nodes remain in the conversation: {synthetics:?}"
    );
    let head2_row = messages
        .iter()
        .find(|m| m["id"] == json!(state.head2_id))
        .unwrap_or_else(|| panic!("v1 (the surviving sibling run) must survive: {conv}"))
        .clone();
    assert_eq!(
        head2_row["variant"],
        json!(1),
        "v1 is repacked dense to variant 1: {head2_row}"
    );
    assert_eq!(
        head2_row["parent_message_id"],
        json!(state.u2_id),
        "v1 still hangs under U2: {head2_row}"
    );
    assert_eq!(
        head2_row["run_id"],
        json!(format!("r_{}", state.head2_id)),
        "v1's run_id is intact: {head2_row}"
    );
    let u2_row = messages
        .iter()
        .find(|m| m["id"] == json!(state.u2_id))
        .unwrap_or_else(|| panic!("U2 must survive: {conv}"))
        .clone();
    assert_eq!(
        u2_row["branch_viewed_child_variant"],
        json!(1),
        "U2's stored bvcv is clamped to 1: {u2_row}"
    );
    let mut expected_map = json!({});
    expected_map[state.u1_id.clone()] = json!(1);
    expected_map[state.u2_id.clone()] = json!(1);
    assert_eq!(
        conv["branch_viewed_child_variant"],
        expected_map,
        "the GET's derived dense map is U1 + U2, both at 1: {conv}"
    );

    delete_app(&client, &base_url, &state.app_id).await;
}

/// Plan 0078 F4 — deleting a branch-noticed run (sibling-set mode): the
/// whole sibling set under the U node is removed — the surviving run v1 AND
/// the noticed run (including its staleness notice N), so the U node becomes
/// a leaf and its key drops from the dense map.
#[tokio::test]
async fn delete_noticed_run_sibling_set_mode_removes_all_runs() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    let base = setup_branch_base(&client, &base_url).await;
    cleanup.track(&base.conv_id);
    let state = establish_noticed_branch(&client, &base_url, base).await;

    let mut delete_body = json!({ "delete_sibling_set": true });
    delete_body["branch_viewed_child_variant"] =
        state.branch["branch_viewed_child_variant"].clone();
    let (status, delete_text) = delete_json_status(
        &client,
        &format!(
            "{base_url}/conversations/{}/runs/r_{}",
            state.conv_id, state.v2_head_id
        ),
        &delete_body,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "deleting a branch-noticed run (sibling-set mode) must succeed: {delete_text}"
    );
    let delete_val: Value = serde_json::from_str(&delete_text).expect("delete body is JSON");
    assert_eq!(
        delete_val["status"],
        json!("deleted"),
        "the sibling set is deleted: {delete_val}"
    );

    // Post-op dense map: U2 became a leaf (every child deleted) → its key is
    // dropped; U1 is untouched.
    let resp_bvcv = &delete_val["branch_viewed_child_variant"];
    assert!(
        !resp_bvcv.get(&state.u2_id).is_some(),
        "U2 became a leaf, so its key is dropped: {delete_val}"
    );
    assert_eq!(
        resp_bvcv[&state.u1_id],
        json!(1),
        "U1's entry is untouched: {delete_val}"
    );
    assert_eq!(
        resp_bvcv.as_object().expect("the post-op bvcv map is an object").len(),
        1,
        "the post-op map carries only U1: {delete_val}"
    );

    // Persisted shape: the whole sibling set (v1 AND the noticed run,
    // including N) is gone; U2 itself survives as a leaf. (The U node now
    // has zero children — a childless_u the /validate endpoint would
    // report; that is the expected residual state of a sibling-set delete,
    // so this test asserts the shape, not a clean validation.)
    let (status, conv) =
        get_parsed(&client, &format!("{base_url}/conversations/{}", state.conv_id)).await;
    assert_eq!(status, StatusCode::OK, "body: {conv}");
    let messages = conv["messages"]
        .as_array()
        .expect("the conversation carries its messages");
    let has_row = |id: &str| messages.iter().any(|m| m["id"] == json!(id));
    assert!(
        !has_row(&state.notice_id),
        "the staleness notice is deleted: {conv}"
    );
    assert!(
        !has_row(&state.v2_head_id),
        "the noticed run head is deleted: {conv}"
    );
    assert!(
        !has_row(&state.head2_id),
        "the surviving sibling run v1 is deleted (sibling-set mode): {conv}"
    );
    let synthetics: Vec<Value> = messages
        .iter()
        .filter(|m| m["role"] == json!("synthetic"))
        .cloned()
        .collect();
    assert!(
        synthetics.is_empty(),
        "no synthetic nodes remain: {synthetics:?}"
    );
    let u2_row = messages
        .iter()
        .find(|m| m["id"] == json!(state.u2_id))
        .unwrap_or_else(|| panic!("U2 must survive (the anchor is not deleted): {conv}"))
        .clone();
    assert_eq!(
        u2_row["role"],
        json!("user"),
        "U2 survives as a leaf: {u2_row}"
    );
    let mut expected_map = json!({});
    expected_map[state.u1_id.clone()] = json!(1);
    assert_eq!(
        conv["branch_viewed_child_variant"],
        expected_map,
        "the GET's derived dense map carries only U1 (U2 is now a leaf): {conv}"
    );

    delete_app(&client, &base_url, &state.app_id).await;
}
