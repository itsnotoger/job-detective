//! Plan 0043 Inc 7a — the chat-flow staleness round trip: fetch →
//! revision bump → synthetic notice → re-fetch, plus the quiet / multi-app /
//! removed variants (the 0081 follow-up notice shape: the notice hangs off
//! the U node, above the run head).
//!
//! Tree DSL (plan 0135 I1): the tree is the declarative spec — the marker
//! root chat (the fetch that stamps the read marker), the mid-tree
//! `bump_app` / `delete_app` steps (the staleness divergence, replayed as
//! public `PUT` / `DELETE /applications` between the chat ops), and the
//! follow-up chats (the notice + re-fetch turns). The wire facts are
//! asserted on the recorded op responses (`root_chat` /
//! `{target}_chat_{n}` / `app_bump_{k}` / `app_del_{k}`); the persisted
//! notice row is read through the public conversation GET (the frontend's
//! own read path).
use crate::testkit::asserts;
use crate::testkit::mock;
use crate::testkit::{ChatOp, Forest, ForestGrow, TreeSpec};

use super::*;

/// The full staleness round trip: fetch → revision bump → notice → re-fetch,
/// observed only through the public API surface.
#[tokio::test]
async fn round_trip_get_update_notice_refetch() {
    let mut forest = Forest::fresh().await;

    // (1) Create the application through the public POST. The POST returns a
    //     lean body (the id only); the full row — including `revision` — is
    //     read back via GET, matching the convention of
    //     applications_revision_bumps_on_write. A freshly created row starts
    //     at revision 1 (the INSERT binds `1`).
    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;
    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(1));

    // (2)–(4) The declarative tree: the marker root chat fetches the
    //     application (stamping the read marker at revision 1); the mid-tree
    //     PUT bumps the revision to 2; the turn-2 chat notices the
    //     divergence (observed 1 < live 2) — the synthetic notice drives the
    //     mock to re-fetch in the same turn. The app DELETE is teardown, not
    //     a tree step — it runs after the post-grow reads (below), or the
    //     revision GET would 404 on a deleted row.
    let spec = TreeSpec::new("round_trip")
        .root_user(format!("{} show me this application", mock::app_refetch(&[&app_id])))
        .root_assy("mock: hi")
        .root_tools(["get_application"])
        .bump_app(app_id.clone(), json!({ "job_title": "Senior Backend Engineer" }))
        .chat(ChatOp {
            target: "$root_assistant",
            message: "is it still the same?",
            user: "",
            assy: "",
            tools: vec!["get_application".into()],
        });
    let forest = forest.grow(spec).await;
    let conv_id = forest.first_conv_id();

    // (2) Chat turn 1 (a new conversation): the marker message drives the
    //     mock to fetch the application, stamping the read marker at
    //     revision 1.
    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    let new_messages = &turn1["new_messages"];
    new_messages.as_array().expect("turn 1 new_messages is an array");
    // The turn opens with the user's own node: nothing has been observed yet,
    // so nothing can be stale — no notice on turn 1.
    asserts::field(turn1, "/new_messages/0/role", &json!("user"));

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
    assert_eq!(tu_block["name"], json!("get_application"), "the mock fetched through get_application: {tu_block}");
    assert_eq!(tu_block["input"], json!({ "id": app_id }), "the fetch targets the created application: {tu_block}");
    let tu_id = tu_block["id"].as_str().expect("the ToolUse block carries an id").to_string();

    // The tool result stamps the read marker at revision 1.
    let tool_result = node_by_content_type(new_messages, "tool_result", "turn 1");
    let tr_block = block_of_type(&tool_result, "tool_result", "turn 1 tool_result node");
    assert_eq!(tr_block["tool_use_id"], json!(tu_id), "the tool_result references the turn's ToolUse: {tr_block}");
    let tr_content = tr_block["content"].as_str().expect("the tool_result carries its content string");
    assert!(
        tr_content.contains(&format!("@@jd-app {app_id} read observed:1")),
        "the fetch stamps the read marker at revision 1: {tr_content}"
    );

    // (3) Bump the application's revision through the public PUT, then verify
    //     it advanced to 2.
    // the bump op response is recorded (the free fn already asserted 200);
    // the revision GET below is the observable.
    forest.op_response("app_bump_0").expect("the mid-tree bump op response is recorded");
    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(2));

    // (4) Chat turn 2 (continue the conversation from the turn-1 assistant
    //     leaf): the staleness scan sees observed 1 < live 2 and inserts the
    //     synthetic notice, which drives the mock to re-fetch in this same
    //     turn.
    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2.as_array().expect("turn 2 new_messages is an array");

    // (a) The turn OPENS with the user's own node — the new U node hangs off
    //     the turn-1 assistant leaf — and the synthetic staleness notice is
    //     the SECOND node, the U node's child above the run head (the 0081
    //     follow-up shape A_leaf → U → N → head). The response's
    //     user_message_id names the U node, not the notice.
    let u_node = arr2.first().expect("turn 2 new_messages is non-empty");
    asserts::field(turn2, "/new_messages/0/role", &json!("user"));
    let u2_id = u_node["id"].as_str().expect("the user node carries an id").to_string();
    asserts::field(turn2, "/user_message_id", &json!(u2_id));
    let notice = arr2.get(1).expect("turn 2 new_messages has a notice as its second node");
    asserts::field(turn2, "/new_messages/1/role", &json!("synthetic"));
    asserts::field(turn2, "/new_messages/1/content_type", &json!("text"));
    let notice_id = notice["id"].as_str().expect("the notice node carries an id").to_string();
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
    assert_eq!(tu2_block["type"], json!("tool_use"), "the re-fetch ToolUse is the node's first block: {tu2_block}");
    assert_eq!(tu2_block["name"], json!("get_application"), "the re-fetch goes through get_application: {tu2_block}");
    assert_eq!(tu2_block["input"], json!({ "id": app_id }), "the re-fetch targets the same application: {tu2_block}");

    // ...and a ToolResult stamping the read marker at revision 2, carrying
    // the UPDATED row (the model saw the new data).
    let tool_result2 = node_by_content_type(new_messages2, "tool_result", "turn 2");
    let tr2_block = block_of_type(&tool_result2, "tool_result", "turn 2 tool_result node");
    let tr2_content =
        tr2_block["content"].as_str().expect("the re-fetch tool_result carries its content string").to_string();
    assert!(
        tr2_content.contains(&format!("@@jd-app {app_id} read observed:2")),
        "the re-fetch stamps the read marker at revision 2: {tr2_content}"
    );
    assert!(
        tr2_content.contains("\"job_title\":\"Senior Backend Engineer\""),
        "the re-fetch result carries the updated row the PUT wrote: {tr2_content}"
    );

    // (c) The turn still completes with the model's final text.
    let last = arr2.last().expect("turn 2 new_messages is non-empty");
    assert_eq!(last["role"], json!("assistant"), "turn 2 must end with the assistant text node: {last}");
    assert_eq!(last["content_type"], json!("text"), "the turn's final node is a text node: {last}");

    // (5) Tree invariants of the persisted notice node (read through the
    //     public conversation GET — the frontend's own read path): the notice
    //     is a standalone non-run node (run_id NULL) at variant 1 — the U
    //     node's child, above the run head (the 0081 follow-up shape
    //     A_leaf → U → N → head).
    let (status, conv) = get_parsed(&forest.client, &format!("{}/conversations/{conv_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    let messages = conv["messages"].as_array().expect("the conversation carries its messages");
    let notice_row = messages
        .iter()
        .find(|m| m["id"] == json!(notice_id))
        .unwrap_or_else(|| panic!("the persisted notice node {notice_id} must be in the conversation tree: {conv}"))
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

    // Cleanup: no application tool ever auto-linked the conversation — the
    // mock issued plain get_application reads only (no take_ownership, no
    // write), and plan 0045's auto-link is the only link path — so the
    // DELETE removes only the application row (links_removed 0). The free fn
    // already asserted 200 and `/status == "deleted"`.
    let del = delete_app(&forest.client, &forest.base_url, &app_id).await;
    asserts::field(&del, "/links_removed", &json!(0));
}

/// Not stale → no notice, no re-fetch. The model fetched the application at
/// revision 1, the application is never bumped (stays at 1), so the next
/// turn's staleness scan finds `db_rev == observed` and injects NO notice.
/// The mock's fetch set is empty (`notified=0, read=1` → neither `notified >
/// read` nor `read == 0`), so the turn ends with the terminal text
/// "app data is up to date".
#[tokio::test]
async fn not_stale_no_notice_no_refetch() {
    let mut forest = Forest::fresh().await;

    // (1) Create the application (revision 1).
    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;

    // (2)+(4) The declarative tree: the marker root chat fetches the app at
    //     revision 1 (stamping the read marker), and the turn-2 chat is
    //     quiet — the app was never bumped, so there is NO synthetic notice
    //     and NO re-fetch.
    let spec = TreeSpec::new("not_stale")
        .root_user(format!("{} show me this application", mock::app_refetch(&[&app_id])))
        .root_assy("mock: hi")
        .root_tools(["get_application"])
        .chat(ChatOp {
            target: "$root_assistant",
            message: "is it still the same?",
            user: "",
            assy: "",
            tools: vec!["get_application".into()],
        });
    let forest = forest.grow(spec).await;

    // (2) Chat turn 1 (a new conversation): the mock fetches the app at
    //     revision 1, stamping the read marker at revision 1.
    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    // The turn-1 fetch stamped the read marker at revision 1.
    assert_turn1_read_marker(turn1, &app_id);

    // (3) Do NOT update the app — confirm it still sits at revision 1.
    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(1));

    // (4) Chat turn 2 (continue from the turn-1 assistant leaf). Nothing is
    //     stale, so there is NO synthetic notice and NO re-fetch.
    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2.as_array().expect("turn 2 new_messages is an array");

    // (a) The turn opens with the USER node — nothing is stale, so there is
    //     no synthetic notice.
    asserts::field(turn2, "/new_messages/0/role", &json!("user"));

    // (b) No re-fetch: the fetch set is empty (`notified=0, read=1` → neither
    //     `notified > read` nor `read == 0`), so there is NO tool_use node.
    assert!(
        arr2.iter().all(|n| n["content_type"] != json!("tool_use")),
        "turn 2 must not re-fetch (fetch set empty — notified=0, read=1): {new_messages2}"
    );

    // (c) Terminal-text pinning: the final node is the assistant's terminal
    //     text (the mock's empty-fetch-set branch).
    let last = arr2.last().expect("turn 2 new_messages is non-empty");
    assert_eq!(last["role"], json!("assistant"), "turn 2 must end with the assistant text node: {last}");
    assert_eq!(last["content_type"], json!("text"), "turn 2's final node is a text node: {last}");
    assert_eq!(
        text_block_text(last, "turn 2 final node"),
        "app data is up to date",
        "the empty-fetch-set turn ends with the terminal text: {last}"
    );
    // (Cleanup: the seeded application is deleted by the Forest drop guard.)
}

/// Multi-app: two stale applications produce a SINGLE synthetic notice
/// carrying BOTH marker lines, and the mock re-fetches BOTH in one tool_use
/// node (two `ToolUse` blocks, marker order A then B). Confirms the
/// multi-app persistence shape: one tool_use node holding two ToolUse blocks,
/// followed by one tool_result node holding two ToolResult blocks.
#[tokio::test]
async fn multi_app_multi_notice_multi_refetch() {
    let mut forest = Forest::fresh().await;

    // (1) Create two applications (both revision 1).
    let app_a = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;
    let app_b = forest.seed_app(AppSeed::new("Globex").job_title("Frontend Engineer")).await;

    // (2)+(3)+(4) The declarative tree: the marker root chat fetches BOTH
    //     apps (read markers at revision 1, both in ONE tool_use node); the
    //     two mid-tree PUTs bump each application to revision 2 (each body
    //     updates one field, so each bumps its own row); the turn-2 chat
    //     notices the divergence — the SINGLE notice carries BOTH marker
    //     lines, and the mock re-fetches BOTH in one tool_use node.
    let spec = TreeSpec::new("multi_app")
        .root_user(format!("{} show me these applications", mock::app_refetch(&[&app_a, &app_b])))
        .root_assy("mock: hi")
        .root_tools(["get_application"])
        .bump_app(app_a.clone(), json!({ "job_title": "Senior Backend Engineer" }))
        .bump_app(app_b.clone(), json!({ "job_title": "Senior Frontend Engineer" }))
        .chat(ChatOp {
            target: "$root_assistant",
            message: "is anything different?",
            user: "",
            assy: "",
            tools: vec!["get_application".into()],
        });
    let forest = forest.grow(spec).await;

    // (2) Chat turn 1: the turn-1 fetch is already a multi-block tool_use:
    //     BOTH apps in marker order (A then B) inside ONE tool_use node.
    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    let new_messages1 = &turn1["new_messages"];
    let tool_use1 = node_by_content_type(new_messages1, "tool_use", "turn 1");
    let tu1_blocks = tool_use1["content"].as_array().expect("turn 1 tool_use node has a content array");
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

    // (3) Bump BOTH applications to revision 2 (each PUT updated one field,
    //     so each bumped its own row to revision 2).
    let (status, row_a) = get_parsed(&forest.client, &format!("{}/applications/{app_a}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row_a, "/revision", &json!(2));
    let (status, row_b) = get_parsed(&forest.client, &format!("{}/applications/{app_b}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row_b, "/revision", &json!(2));

    // (4) Chat turn 2: the notice carries BOTH apps, and the mock re-fetches
    //     BOTH in one tool_use node (two ToolUse blocks, marker order A then
    //     B).
    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2.as_array().expect("turn 2 new_messages is an array");

    // (a) The turn OPENS with the user node, and the synthetic notice is the
    //     SECOND node (the U node's child, above the head — the 0081 follow-up
    //     shape A_leaf → U → N → head), carrying BOTH marker lines.
    asserts::field(turn2, "/new_messages/0/role", &json!("user"));
    let notice = arr2.get(1).expect("turn 2 new_messages has a notice as its second node");
    asserts::field(turn2, "/new_messages/1/role", &json!("synthetic"));
    asserts::field(turn2, "/new_messages/1/content_type", &json!("text"));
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
    let tu2_blocks = tool_use2["content"].as_array().expect("turn 2 tool_use node has a content array");
    assert_eq!(
        tu2_blocks.len(),
        2,
        "the re-fetch targets both apps: one tool_use node with two ToolUse blocks: {tool_use2}"
    );
    let tu2_0 = &tu2_blocks[0];
    let tu2_1 = &tu2_blocks[1];
    assert_eq!(tu2_0["type"], json!("tool_use"), "the first re-fetch block is a ToolUse: {tu2_0}");
    assert_eq!(tu2_0["name"], json!("get_application"), "the first re-fetch goes through get_application: {tu2_0}");
    assert_eq!(tu2_0["input"], json!({ "id": app_a }), "the first re-fetch targets app A: {tu2_0}");
    assert_eq!(tu2_1["type"], json!("tool_use"), "the second re-fetch block is a ToolUse: {tu2_1}");
    assert_eq!(tu2_1["name"], json!("get_application"), "the second re-fetch goes through get_application: {tu2_1}");
    assert_eq!(tu2_1["input"], json!({ "id": app_b }), "the second re-fetch targets app B: {tu2_1}");

    // (c) The re-fetch results: one tool_result node holding two ToolResult
    //     blocks, each stamping its app's read marker at revision 2.
    let tool_result2 = node_by_content_type(new_messages2, "tool_result", "turn 2");
    let tr2_blocks = tool_result2["content"].as_array().expect("turn 2 tool_result node has a content array");
    assert_eq!(
        tr2_blocks.len(),
        2,
        "the re-fetch results carry both apps: one tool_result node with two ToolResult blocks: {tool_result2}"
    );
    let tr2_0_content =
        tr2_blocks[0]["content"].as_str().expect("the first re-fetch tool_result carries its content string");
    let tr2_1_content =
        tr2_blocks[1]["content"].as_str().expect("the second re-fetch tool_result carries its content string");
    assert!(
        tr2_0_content.contains(&format!("@@jd-app {app_a} read observed:2")),
        "the first re-fetch stamps app A's read marker at revision 2: {tr2_0_content}"
    );
    assert!(
        tr2_1_content.contains(&format!("@@jd-app {app_b} read observed:2")),
        "the second re-fetch stamps app B's read marker at revision 2: {tr2_1_content}"
    );
    // (Cleanup: the seeded applications are deleted by the Forest drop guard.)
}

/// Quiet after re-fetch: after the turn-2 notice + re-fetch (which raised
/// `observed` to 2, matching the live rev 2), the app is no longer stale on
/// turn 3 — no notice, no re-fetch, terminal text "app data is up to date".
#[tokio::test]
async fn quiet_after_refetch_third_turn_no_notice() {
    let mut forest = Forest::fresh().await;

    // (1) Create the application (revision 1).
    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;

    // (2)–(5) The declarative tree: the marker root chat fetches the app at
    //     revision 1; the mid-tree PUT bumps the revision to 2; the turn-2
    //     chat notices the divergence (observed 1 -> notified 2) and the
    //     re-fetch stamps the read marker at revision 2; the turn-3 chat is
    //     quiet (observed 2 == live 2) — no notice, no re-fetch, terminal
    //     text.
    let spec = TreeSpec::new("quiet_third")
        .root_user(format!("{} show me this application", mock::app_refetch(&[&app_id])))
        .root_assy("mock: hi")
        .root_tools(["get_application"])
        .bump_app(app_id.clone(), json!({ "job_title": "Senior Backend Engineer" }))
        .chat(ChatOp {
            target: "$root_assistant",
            message: "is it still the same?",
            user: "",
            assy: "",
            tools: vec!["get_application".into()],
        })
        .chat(ChatOp {
            target: "$root_assistant_chat_0_assy",
            message: "any changes?",
            user: "",
            assy: "",
            tools: vec!["get_application".into()],
        });
    let forest = forest.grow(spec).await;

    // (4) Chat turn 2: the notice (observed 1 -> notified 2) + re-fetch @2.
    //     The re-fetch stamps the read marker at revision 2, so `observed`
    //     now matches the live revision.
    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    let new_messages2 = &turn2["new_messages"];
    let tool_result2 = node_by_content_type(new_messages2, "tool_result", "turn 2");
    let tr2_block = block_of_type(&tool_result2, "tool_result", "turn 2 tool_result node");
    let tr2_content = tr2_block["content"].as_str().expect("the turn-2 tool_result carries its content string");
    assert!(
        tr2_content.contains(&format!("@@jd-app {app_id} read observed:2")),
        "the turn-2 re-fetch stamps the read marker at revision 2: {tr2_content}"
    );

    // (5) Do NOT update again (stays rev 2). Confirm, then chat turn 3.
    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(2));

    let turn3 =
        forest.op_response("$root_assistant_chat_0_assy_chat_0").expect("the turn-3 chat op response is recorded");
    let new_messages3 = &turn3["new_messages"];
    let arr3 = new_messages3.as_array().expect("turn 3 new_messages is an array");

    // (a) The turn opens with the USER node — nothing is stale (observed 2 ==
    //     live 2), so there is no synthetic notice.
    asserts::field(turn3, "/new_messages/0/role", &json!("user"));

    // (b) No re-fetch: the fetch set is empty (`notified=2, read=2` → neither
    //     `notified > read` nor `read == 0`), so there is NO tool_use node.
    assert!(
        arr3.iter().all(|n| n["content_type"] != json!("tool_use")),
        "turn 3 must not re-fetch (fetch set empty — notified=2, read=2): {new_messages3}"
    );

    // (c) Terminal-text pinning: the empty-fetch-set branch ends the turn.
    let last = arr3.last().expect("turn 3 new_messages is non-empty");
    assert_eq!(last["role"], json!("assistant"), "turn 3 must end with the assistant text node: {last}");
    assert_eq!(last["content_type"], json!("text"), "turn 3's final node is a text node: {last}");
    assert_eq!(
        text_block_text(last, "turn 3 final node"),
        "app data is up to date",
        "the empty-fetch-set turn ends with the terminal text: {last}"
    );
    // (Cleanup: the seeded application is deleted by the Forest drop guard.)
}

/// Removed id: the application is deleted after the turn-1 fetch, so the
/// turn-2 staleness scan emits the REMOVED marker (`@@jd-app <id> removed
/// observed:1`, NO `notified:` field) instead of a `notice` line. The mock
/// never re-fetches a removed app (the removed marker has no `notified:`
/// field → `notified=0, read=1` → fetch set empty), so the turn ends with the
/// terminal text "app data is up to date".
#[tokio::test]
async fn removed_id_notice_no_refetch() {
    let mut forest = Forest::fresh().await;

    // (1) Create the application (revision 1).
    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;

    // (2)–(4) The declarative tree: the marker root chat fetches the app at
    //     revision 1 (stamping the read marker); the mid-tree DELETE removes
    //     the application (it is gone from the DB); the turn-2 chat emits the
    //     REMOVED marker (NOT a `notice ... notified:` line), and the app is
    //     NOT re-fetched.
    let spec = TreeSpec::new("removed_id")
        .root_user(format!("{} show me this application", mock::app_refetch(&[&app_id])))
        .root_assy("mock: hi")
        .root_tools(["get_application"])
        .delete_app(app_id.clone())
        .chat(ChatOp {
            target: "$root_assistant",
            message: "is it still there?",
            user: "",
            assy: "",
            tools: vec!["get_application".into()],
        });
    let forest = forest.grow(spec).await;

    // (2) Chat turn 1: fetch the app at revision 1 (stamping the read marker).
    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    // The turn-1 fetch stamped the read marker at revision 1.
    assert_turn1_read_marker(turn1, &app_id);

    // (3) DELETE the application (it is gone from the DB) — the free fn
    //     asserted 200 and `/status == "deleted"`.
    let _ = forest.op_response("app_del_0").expect("the app-delete op response is recorded");

    // (4) Chat turn 2: the removed marker is emitted (NOT a `notice ...
    //     notified:` line), and the app is NOT re-fetched.
    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2.as_array().expect("turn 2 new_messages is an array");

    // (a) The turn OPENS with the user node, and the synthetic notice is the
    //     SECOND node (the U node's child, above the head — the 0081 follow-up
    //     shape A_leaf → U → N → head), carrying the REMOVED marker (a
    //     `removed` line, NOT a `notice ... notified:` line).
    asserts::field(turn2, "/new_messages/0/role", &json!("user"));
    let notice = arr2.get(1).expect("turn 2 new_messages has a notice as its second node");
    asserts::field(turn2, "/new_messages/1/role", &json!("synthetic"));
    asserts::field(turn2, "/new_messages/1/content_type", &json!("text"));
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
    let last = arr2.last().expect("turn 2 new_messages is non-empty");
    assert_eq!(last["role"], json!("assistant"), "turn 2 must end with the assistant text node: {last}");
    assert_eq!(last["content_type"], json!("text"), "turn 2's final node is a text node: {last}");
    assert_eq!(
        text_block_text(last, "turn 2 final node"),
        "app data is up to date",
        "the removed app is never re-fetched, so the turn ends with the terminal text: {last}"
    );
    // (No application cleanup needed — the app was already deleted mid-tree.)
}
