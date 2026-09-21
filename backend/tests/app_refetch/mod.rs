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

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};

use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_json_status, post_json_status,
    put_json_status,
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

/// The full staleness round trip: fetch → revision bump → notice → re-fetch,
/// observed only through the public API surface.
#[tokio::test]
async fn round_trip_get_update_notice_refetch() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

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

    // (a) The synthetic staleness notice OPENS the turn (it is the new parent
    //     of the U node, so it is the first new node in tree order).
    let notice = arr2
        .first()
        .expect("turn 2 new_messages is non-empty");
    assert_eq!(
        notice["role"],
        json!("synthetic"),
        "turn 2 must open with the synthetic staleness notice: {notice}"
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
    //     is a standalone non-run node (variant 0, run_id NULL) hanging off
    //     the turn-1 assistant leaf.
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
        json!(0),
        "the notice node persists variant 0 (a non-run standalone node): {notice_row}"
    );
    assert_eq!(
        notice_row["run_id"],
        Value::Null,
        "the notice node persists run_id NULL (it belongs to no run): {notice_row}"
    );
    assert_eq!(
        notice_row["parent_message_id"],
        json!(a1_id),
        "the notice hangs off the turn-1 assistant leaf: {notice_row}"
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
