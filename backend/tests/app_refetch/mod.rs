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

    // (a) The synthetic notice OPENS the turn and carries BOTH marker lines.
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

    // (a) The synthetic notice OPENS the turn and carries the REMOVED marker
    //     (a `removed` line, NOT a `notice ... notified:` line).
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

/// Branch-parent transparency (0043 Inc 7c): when a synthetic staleness
/// notice sits in a conversation's ancestor chain, a branch operation on the
/// run whose ancestor path contains the notice still resolves its
/// branch-parent to the actual **user (U) message** — the synthetic node is
/// transparent to the branch-parent location logic.
///
/// What this pins, end-to-end through the public API:
/// - Placement (chat.rs:357-406): the notice hangs off the prior assistant
///   leaf (`parent_id`), and the new U node hangs off the notice
///   (`u_parent = notice_id`); the run head hangs off the U node. So the
///   notice sits ABOVE the U node, on the run's ancestor path, and is never
///   the head's parent.
/// - Branch-parent location (branching.rs:70-92, 273): the branch handler
///   takes `head.parent_message_id` directly as the branch-parent and requires
///   it to be `role = 'user'` — it does NOT explicitly skip synthetics. The
///   transparency is STRUCTURAL: because the notice is placed above the U
///   node, the head's parent is always the U node; if the notice were ever the
///   head's parent, this handler would 500 (role 'synthetic' != 'user').
///   This test locks that invariant: after a turn that inserted the notice,
///   branching the resulting run returns `parent_message_id == <U node id>`
///   (NOT the notice id), even though the notice is genuinely on the ancestor
///   path between the prior assistant leaf and the U node.
///
/// The branch is driven with NO tools: that keeps the new run a single text
/// node (the mock's default echo) so the test isolates branch-parent
/// resolution from the mock's tool-fetching logic.
#[tokio::test]
async fn branch_parent_resolves_to_user_message_with_notice() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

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

    // (4) Chat turn 2 (continue from the turn-1 assistant leaf): the
    //     staleness scan inserts the synthetic notice ABOVE the new U node
    //     (the notice hangs off the turn-1 leaf; the U node hangs off the
    //     notice). The dense pre-op bvcv map is synced verbatim from turn 1's
    //     response — the backend never derives it (an incomplete map is 400).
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

    // (a) The synthetic notice OPENS turn 2.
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

    // (b) The U node is the second new node (right after the notice) and is
    //     the run's parent.
    let u2_id = turn2["user_message_id"]
        .as_str()
        .expect("turn 2 carries a user_message_id (the U node)")
        .to_string();
    let u_node = arr2
        .get(1)
        .expect("turn 2 new_messages has at least 2 nodes (notice + U node)");
    assert_eq!(
        u_node["id"],
        json!(u2_id),
        "the U node is the second new node (right after the notice): {u_node}"
    );
    assert_eq!(
        u_node["role"],
        json!("user"),
        "the U node has role user: {u_node}"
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

    // (5) Confirm the synthetic is GENUINELY on the ancestor path: read the
    //     persisted tree through the public conversation GET and verify the
    //     parent links — the notice hangs off the turn-1 assistant leaf, the
    //     U node hangs off the notice (so the notice sits between the leaf and
    //     the U node, i.e. on the run's ancestor path), and the run head hangs
    //     off the U node (NOT the notice).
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

    let notice_row = row(&notice_id);
    assert_eq!(
        notice_row["parent_message_id"],
        json!(a1_id),
        "the notice hangs off the turn-1 assistant leaf: {notice_row}"
    );
    assert_eq!(
        notice_row["variant"],
        json!(0),
        "the notice persists variant 0 (a non-run standalone node): {notice_row}"
    );
    assert_eq!(
        notice_row["run_id"],
        Value::Null,
        "the notice persists run_id NULL (it belongs to no run): {notice_row}"
    );

    let u_row = row(&u2_id);
    assert_eq!(
        u_row["parent_message_id"],
        json!(notice_id),
        "the U node hangs off the notice — the notice is on the run's ancestor path: {u_row}"
    );

    let head_row = row(&head_id);
    assert_eq!(
        head_row["parent_message_id"],
        json!(u2_id),
        "the run head hangs off the U node, NOT the notice: {head_row}"
    );
    assert_eq!(
        head_row["run_id"],
        json!(format!("r_{head_id}")),
        "the run head's run_id is 'r_' || its own id: {head_row}"
    );

    // (6) Branch the run under the U node. The branch-parent must resolve to
    //     the U node — NOT the synthetic notice — even though the notice is
    //     on the run's ancestor path. The dense pre-op bvcv map is synced
    //     verbatim from turn 2's response (the post-turn-2 view, exactly what
    //     a frontend would hold). No tools are offered: the new run is a
    //     single text node, isolating branch-parent resolution from the mock's
    //     tool-fetching logic.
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

    // The branch-parent is the run's U node (the head's parent), NOT the
    // synthetic notice, and it is present (a branched run always has a U
    // parent).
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

    // (a) The synthetic staleness notice OPENS the turn.
    let notice = arr2
        .first()
        .expect("turn 2 new_messages is non-empty")
        .clone();
    assert_eq!(
        notice["role"],
        json!("synthetic"),
        "turn 2 must open with the synthetic staleness notice: {notice}"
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

    // (a) The synthetic staleness notice OPENS the turn.
    let notice = arr2
        .first()
        .expect("turn 2 new_messages is non-empty")
        .clone();
    assert_eq!(
        notice["role"],
        json!("synthetic"),
        "turn 2 must open with the synthetic staleness notice: {notice}"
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
