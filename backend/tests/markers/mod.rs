//! The marker contract for the conversations table: conv-level
//! revision / last_seen_revision / updated_at + per-node unseen,
//! driven through the public API.

use reqwest::{Client, Response, StatusCode};
use sqlx::sqlite::SqlitePool;

use crate::testkit::mock;
use crate::testkit::{
    asserts, check_backend, delete_json_status, get_backend_url, get_db_pool, get_parsed, next_line, post_run,
    put_json_status, seed_conversation, BranchOp, ChatOp, Forest, ForestGrow, TreeSpec,
};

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
        "generate_reasoning": true,
        "branch_viewed_child_variant": bvcv,
    });
    post_run::<serde_json::Value>(client, &format!("{base_url}/"), &body).await
}

async fn view_get(client: &Client, base_url: &str, conv_id: &str) -> (reqwest::StatusCode, serde_json::Value) {
    get_parsed(client, &format!("{base_url}/conversations/{conv_id}")).await
}

async fn unseen_in_list(client: &Client, base_url: &str, conv_id: &str) -> Option<bool> {
    let (_status, list) = get_parsed(client, &format!("{base_url}/conversations")).await;
    list.as_array()
        .expect("the list is an array")
        .iter()
        .find(|item| item["id"] == conv_id)
        .map(|item| item["unseen"].as_bool().expect("the item's unseen field is a bool"))
}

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
        "model_id": "mock-chat-v1",
        "tools": [],
        "generate_reasoning": true,
        "branch_viewed_child_variant": bvcv,
    });
    let resp = client
        .post(format!("{base_url}/"))
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .expect("the hang chat POST succeeds (transport)");
    asserts::status(resp.status(), StatusCode::OK);
    resp
}

#[tokio::test]
async fn content_commit_bumps_revision_view_does_not() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "markers_a").await;

    let (rev0, seen0, upd0) = get_markers(&pool, &conv_id).await;
    assert_eq!((rev0, seen0), (0, 0), "a fresh conversation starts at revision 0, seen 0");
    assert_eq!(upd0, "1970-01-01 00:00:00", "a fresh conversation's updated_at is the migration placeholder");

    chat(&client, &base_url, &conv_id, "hello", &serde_json::json!({})).await;
    let (rev1, seen1, upd1) = get_markers(&pool, &conv_id).await;
    assert_eq!(rev1, 2, "a plain chat (two content commits) raises revision 0 -> 2");
    assert_eq!(seen1, 0, "no view-GET has happened, so last_seen_revision stays 0");
    assert_ne!(upd1, "1970-01-01 00:00:00", "the content commit bumped updated_at off the placeholder: {upd1}");

    let (status, _body) = view_get(&client, &base_url, &conv_id).await;
    asserts::status(status, StatusCode::OK);
    let (rev2, _seen2, _upd2) = get_markers(&pool, &conv_id).await;
    assert_eq!(rev2, 2, "a view-GET does NOT bump revision (it is a seen-mark, not a content commit)");
}

#[tokio::test]
async fn seen_mark_flow() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "markers_b").await;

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

    let (status, body) = view_get(&client, &base_url, &conv_id).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&body, "/just_seen", &serde_json::json!([u1_id.clone(), a1_id.clone()]));
    assert!(!unseen_of(&body, &u1_id), "U1 is seen after the view-GET: {body}");
    assert!(!unseen_of(&body, &a1_id), "A1 is seen after the view-GET: {body}");
    asserts::field(&body, "/last_seen_revision", &serde_json::json!(2));
    assert!(body.get("updated_at").is_some(), "the view-GET response carries updated_at: {body}");
    assert_eq!(
        unseen_in_list(&client, &base_url, &conv_id).await,
        Some(false),
        "after the seen-mark (view-GET), every node is seen → the list item is seen"
    );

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

    let (status, body) = view_get(&client, &base_url, &conv_id).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&body, "/just_seen", &serde_json::json!([u2_id.clone(), a2_id.clone()]));
    for id in [&u1_id, &a1_id, &u2_id, &a2_id] {
        assert!(!unseen_of(&body, id), "path node {id} is seen after the second view-GET: {body}");
    }
    assert_eq!(
        unseen_in_list(&client, &base_url, &conv_id).await,
        Some(false),
        "after the second seen-mark, every node is seen → the list item is seen"
    );
}

#[tokio::test]
async fn list_shape_and_ordering() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_a, _guard_a) = seed_conversation(&pool, "markers_list_a").await;
    let (conv_b, _guard_b) = seed_conversation(&pool, "markers_list_b").await;

    chat(&client, &base_url, &conv_a, "hello a", &serde_json::json!({})).await;
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    chat(&client, &base_url, &conv_b, "hello b", &serde_json::json!({})).await;

    let (_ra, _sa, upd_a) = get_markers(&pool, &conv_a).await;
    let (_rb, _sb, upd_b) = get_markers(&pool, &conv_b).await;
    assert!(upd_b > upd_a, "B's updated_at is strictly later than A's (the test premise): b={upd_b} a={upd_a}");

    let (_status, list) = get_parsed(&client, &format!("{base_url}/conversations")).await;
    let items = list.as_array().expect("the list is an array");
    assert!(!items.is_empty(), "the list is non-empty");

    for field in ["id", "title", "model_id", "kind", "unseen", "revision", "last_seen_revision", "updated_at"] {
        for item in items {
            assert!(item.get(field).is_some(), "every list item carries the {field} field: {item}");
        }
    }

    for pair in items.iter().zip(items.iter().skip(1)) {
        let a = pair.0["updated_at"].as_str().expect("item updated_at is a string");
        let b = pair.1["updated_at"].as_str().expect("item updated_at is a string");
        assert!(a >= b, "the list is ordered updated_at DESC: {a} should be >= {b}");
    }

    let idx_a = items.iter().position(|item| item["id"] == conv_a).expect("A is in the list");
    let idx_b = items.iter().position(|item| item["id"] == conv_b).expect("B is in the list");
    assert!(
        idx_b < idx_a,
        "B (the later content commit) appears before A in the updated_at DESC list: b@{idx_b} a@{idx_a}"
    );
}

#[tokio::test]
async fn opening_does_not_bump_updated_at() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "markers_d").await;

    chat(&client, &base_url, &conv_id, "hello", &serde_json::json!({})).await;
    let (rev1, _seen1, upd1) = get_markers(&pool, &conv_id).await;
    assert_ne!(upd1, "1970-01-01 00:00:00", "the chat bumped updated_at off the placeholder");

    let (status, _body) = view_get(&client, &base_url, &conv_id).await;
    asserts::status(status, StatusCode::OK);

    let (rev2, seen2, upd2) = get_markers(&pool, &conv_id).await;
    assert_eq!(rev2, rev1, "opening does not change revision");
    assert_eq!(seen2, rev1, "opening sets last_seen_revision := revision (the seen-mark)");
    assert_eq!(
        upd2, upd1,
        "opening does NOT bump updated_at (the sort key is stable under viewing): before={upd1} after={upd2}"
    );
}

#[tokio::test]
async fn edit_and_delete_bump_revision() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "markers_e").await;

    let resp = chat(&client, &base_url, &conv_id, "hello", &serde_json::json!({})).await;
    let new_messages = resp["new_messages"].as_array().expect("new_messages is an array");
    assert_eq!(new_messages.len(), 2, "a plain chat yields U + A: {resp}");
    let u_id = new_messages[0]["id"].as_str().expect("U id is a string").to_string();
    let a_id = new_messages[1]["id"].as_str().expect("A id is a string").to_string();

    let (rev_after_chat, _, _) = get_markers(&pool, &conv_id).await;
    assert_eq!(rev_after_chat, 2, "a plain chat raises revision 0 -> 2");

    let bvcv = serde_json::json!({ u_id: 1 });

    let edit_url = format!("{base_url}/conversations/{conv_id}/messages/{a_id}");
    let edit_body = serde_json::json!({ "content": "edited", "branch_viewed_child_variant": bvcv });
    let (status, _) = put_json_status(&client, &edit_url, &edit_body).await;
    asserts::status(status, StatusCode::OK);
    let (rev_after_edit, _, _) = get_markers(&pool, &conv_id).await;
    assert_eq!(rev_after_edit, 3, "an edit (a content commit) raises revision 2 -> 3");

    let delete_url = format!("{base_url}/conversations/{conv_id}/runs/r_{a_id}");
    let delete_body = serde_json::json!({ "branch_viewed_child_variant": bvcv, "delete_sibling_set": false });
    let (status, _) = delete_json_status(&client, &delete_url, &delete_body).await;
    asserts::status(status, StatusCode::OK);
    let (rev_after_delete, _, _) = get_markers(&pool, &conv_id).await;
    assert_eq!(rev_after_delete, 4, "a run-delete (a content commit) raises revision 3 -> 4");
}

#[tokio::test]
async fn revisit_generation_unseen_persists_across_reopen() {
    let mut forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("markers_revisit")
                .root_user(format!("{} root question", mock::hang()))
                .root_assy("mock A")
                .branch(BranchOp { target: "$root_assistant", assy: "$B", tools: vec![] }),
        )
        .await;
    let conv_id = forest.first_conv_id();
    let ctx = forest.branches.get(&conv_id).expect("the grown conversation has a branch context");
    let root_user_id = ctx.require_id("$root_user");
    let a_id = ctx.require_id("$root_assistant");
    let b_id = ctx.require_id("$B");
    let client = forest.client.clone();
    let base_url = forest.base_url.clone();

    assert_eq!(
        forest.unseen_in_list("markers_revisit").await,
        Some(true),
        "after grow, the list dot is carried by the unviewed sibling A"
    );

    let mut resp = send_hang_chat(&client, &base_url, &conv_id, &serde_json::json!({ root_user_id.clone(): 2 })).await;
    let mut buf = Vec::new();

    let first_line = next_line(&mut resp, &mut buf).await.expect("the stream yields the U message line");
    assert_eq!(first_line["type"].as_str(), Some("message"), "line 1 is a message line: {first_line}");
    let u2_id = first_line["message"]["id"].as_str().expect("the U line carries the node id").to_string();
    assert_eq!(first_line["message"]["role"].as_str(), Some("user"), "line 1 is the U node: {first_line}");

    forest.switch_sibling("$root_assistant").await;
    let (status, body) = forest.flush_bvcv().await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&body, "/branch_viewed_child_variant", &serde_json::json!({ root_user_id.clone(): 1 }));
    asserts::field(&body, "/just_seen", &serde_json::json!([a_id.clone()]));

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

    let (status, body) = view_get(&client, &base_url, &conv_id).await;
    asserts::status(status, StatusCode::OK);
    assert_eq!(
        forest.unseen_in_list("markers_revisit").await,
        Some(true),
        "CORE: the list dot PERSISTS across the re-open — the re-open must not mark unviewed generated content seen"
    );
    asserts::field(&body, "/just_seen", &serde_json::json!([]));
    assert!(!unseen_of(&body, &root_user_id), "root_user (viewed path) stays seen: {body}");
    assert!(!unseen_of(&body, &a_id), "A (the viewed sibling) stays seen: {body}");
    assert!(unseen_of(&body, &u2_id), "B's generated U node stays unseen across the re-open: {body}");
    assert!(unseen_of(&body, &a2_id), "B's generated A node stays unseen across the re-open: {body}");

    let bvcv_to_b = serde_json::json!({ root_user_id.clone(): 2, u2_id.clone(): 1 });
    let (status, body) = put_view(&client, &base_url, &conv_id, &bvcv_to_b).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&body, "/branch_viewed_child_variant", &bvcv_to_b);
    asserts::field(&body, "/just_seen", &serde_json::json!([u2_id.clone(), a2_id.clone()]));

    let (status, body) = view_get(&client, &base_url, &conv_id).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&body, "/just_seen", &serde_json::json!([]));
    for id in [&root_user_id, &a_id, &b_id, &u2_id, &a2_id] {
        assert!(!unseen_of(&body, id), "node {id} is seen after navigating to B: {body}");
    }
    assert_eq!(
        forest.unseen_in_list("markers_revisit").await,
        Some(false),
        "every node is seen → the list dot is cleared"
    );
}

#[tokio::test]
async fn viewed_branch_generation_stays_seen() {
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

    let (status, body) = view_get(client, base_url, &conv_id).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&body, "/just_seen", &serde_json::json!([]));
    for id in [&root_user_id, &b_id, &u2_id, &a2_id] {
        assert!(
            !unseen_of(&body, id),
            "viewed-path node {id} ends unseen: false by the end of the generation (no false dot from the viewed generation): {body}"
        );
    }
    assert!(unseen_of(&body, &a_id), "the unviewed sibling A alone is still unseen: {body}");
    assert_eq!(
        forest.unseen_in_list("markers_viewed_gen").await,
        Some(true),
        "the list dot is true — carried by A alone, not by the viewed generation"
    );
}

#[tokio::test]
async fn put_view_marks_new_path_seen() {
    let mut forest = Forest::fresh()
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
    let client = forest.client.clone();
    let base_url = forest.base_url.clone();

    assert_eq!(
        forest.unseen_in_list("markers_put_view").await,
        Some(true),
        "after grow, the list dot is carried by the unviewed sibling A"
    );

    forest.switch_sibling("$root_assistant").await;
    let (status, body) = forest.flush_bvcv().await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&body, "/branch_viewed_child_variant", &serde_json::json!({ root_user_id.clone(): 1 }));
    asserts::field(&body, "/just_seen", &serde_json::json!([a_id.clone()]));

    let (status, body) = view_get(&client, &base_url, &conv_id).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&body, "/just_seen", &serde_json::json!([]));
    assert!(!unseen_of(&body, &root_user_id), "root_user is seen: {body}");
    assert!(!unseen_of(&body, &a_id), "A is seen after the view PUT: {body}");
    assert!(!unseen_of(&body, &b_id), "B (seen by grow's terminal sync) stays seen: {body}");
    assert_eq!(
        forest.unseen_in_list("markers_put_view").await,
        Some(false),
        "every node is seen → the list dot is cleared"
    );
}

#[tokio::test]
async fn put_view_response_carries_conversation_unseen() {
    let mut forest = Forest::fresh()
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

    assert_eq!(
        forest.unseen_in_list("markers_put_view_unseen").await,
        Some(true),
        "after grow, the list dot is carried by the unviewed siblings A and A2"
    );

    let (status, body) = view_get(client, base_url, &conv_id).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&body, "/just_seen", &serde_json::json!([]));
    assert!(unseen_of(&body, &a_id), "A (unviewed sibling) is unseen: {body}");
    assert!(unseen_of(&body, &a2_id), "A2 (unviewed sibling) is unseen: {body}");
    assert!(!unseen_of(&body, &root_user_id), "root_user (viewed path) is seen: {body}");
    assert!(!unseen_of(&body, &b_id), "B (viewed path) is seen: {body}");
    assert!(!unseen_of(&body, &u2_id), "U2 (viewed path) is seen: {body}");
    assert!(!unseen_of(&body, &a3_id), "A3 (viewed path) is seen: {body}");

    forest.switch_sibling("$root_assistant").await;
    let (status, body) = forest.flush_bvcv().await;
    asserts::status(status, StatusCode::OK);
    asserts::field(
        &body,
        "/branch_viewed_child_variant",
        &serde_json::json!({ root_user_id.clone(): 1, u2_id.clone(): 2 }),
    );
    asserts::field(&body, "/just_seen", &serde_json::json!([a_id.clone()]));
    asserts::field(&body, "/unseen", &serde_json::json!(true));
    assert_eq!(
        forest.unseen_in_list("markers_put_view_unseen").await,
        Some(true),
        "the list projection agrees: A2 is still unseen"
    );

    forest.switch_sibling("$B").await;
    forest.switch_sibling("$a2").await;
    let (status, body) = forest.flush_bvcv().await;
    asserts::status(status, StatusCode::OK);
    asserts::field(
        &body,
        "/branch_viewed_child_variant",
        &serde_json::json!({ root_user_id.clone(): 2, u2_id.clone(): 1 }),
    );
    asserts::field(&body, "/just_seen", &serde_json::json!([a2_id.clone()]));
    asserts::field(&body, "/unseen", &serde_json::json!(false));
    assert_eq!(
        forest.unseen_in_list("markers_put_view_unseen").await,
        Some(false),
        "the list projection agrees: every node is seen → the dot is cleared"
    );

    let (status, body) = forest.flush_bvcv().await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&body, "/just_seen", &serde_json::json!([]));
    asserts::field(&body, "/unseen", &serde_json::json!(false));
}

// wire carries raw DB truth; the frontend live-run guard (justSeenCardIds, tree.js) declines to border live runs
#[tokio::test]
async fn mid_generation_put_view_reports_live_nodes_raw() {
    let mut forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("markers_mid_gen_put")
                .root_user(format!("{} root question", mock::hang()))
                .root_assy("mock A")
                .branch(BranchOp { target: "$root_assistant", assy: "$B", tools: vec![] }),
        )
        .await;
    let conv_id = forest.first_conv_id();
    let ctx = forest.branches.get(&conv_id).expect("the grown conversation has a branch context");
    let root_user_id = ctx.require_id("$root_user");
    let client = &forest.client;
    let base_url = &forest.base_url;

    let mut resp = send_hang_chat(client, base_url, &conv_id, &serde_json::json!({ root_user_id.clone(): 2 })).await;
    let mut buf = Vec::new();

    let first_line = next_line(&mut resp, &mut buf).await.expect("the stream yields the U message line");
    assert_eq!(first_line["type"].as_str(), Some("message"), "line 1 is a message line: {first_line}");
    let u2_id = first_line["message"]["id"].as_str().expect("the U line carries the node id").to_string();
    assert_eq!(first_line["message"]["role"].as_str(), Some("user"), "line 1 is the U node: {first_line}");

    let (status, body) = forest.flush_bvcv().await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&body, "/branch_viewed_child_variant", &serde_json::json!({ root_user_id.clone(): 2 }));
    asserts::field(&body, "/just_seen", &serde_json::json!([u2_id.clone()]));

    loop {
        let line = next_line(&mut resp, &mut buf).await.expect("the stream continues to the completion line");
        if line.get("type").is_none() {
            break;
        }
    }
}

// analog of the frontend's onGenerationTerminal cycle (generations.js); the wire still carries the just-committed node — the frontend guard suppresses the flash, not the backend
#[tokio::test]
async fn terminal_put_view_consumes_just_revealed_signal() {
    let mut forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("markers_term_put")
                .root_user(format!("{} root question", mock::hang()))
                .root_assy("mock A")
                .branch(BranchOp { target: "$root_assistant", assy: "$B", tools: vec![] }),
        )
        .await;
    let conv_id = forest.first_conv_id();
    let ctx = forest.branches.get(&conv_id).expect("the grown conversation has a branch context");
    let root_user_id = ctx.require_id("$root_user");
    let b_id = ctx.require_id("$B");
    let client = forest.client.clone();
    let base_url = forest.base_url.clone();

    let mut resp = send_hang_chat(&client, &base_url, &conv_id, &serde_json::json!({ root_user_id.clone(): 2 })).await;
    let mut buf = Vec::new();

    let first_line = next_line(&mut resp, &mut buf).await.expect("the stream yields the U message line");
    let u2_id = first_line["message"]["id"].as_str().expect("the U line carries the node id").to_string();

    let (status, body) = forest.flush_bvcv().await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&body, "/just_seen", &serde_json::json!([u2_id.clone()]));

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

    let (status, body) =
        put_view(&client, &base_url, &conv_id, &serde_json::json!({ root_user_id.clone(): 2, u2_id.clone(): 1 })).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(
        &body,
        "/branch_viewed_child_variant",
        &serde_json::json!({ root_user_id.clone(): 2, u2_id.clone(): 1 }),
    );
    asserts::field(&body, "/just_seen", &serde_json::json!([a2_id.clone()]));

    let (status, body) = view_get(&client, &base_url, &conv_id).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&body, "/just_seen", &serde_json::json!([]));
    assert!(!unseen_of(&body, &root_user_id), "root_user is seen: {body}");
    assert!(!unseen_of(&body, &b_id), "B (viewed path) is seen: {body}");
    assert!(!unseen_of(&body, &u2_id), "U2 is seen (mid-gen PUT): {body}");
    assert!(!unseen_of(&body, &a2_id), "A2 is seen (terminal PUT): {body}");
}
