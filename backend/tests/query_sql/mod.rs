use reqwest::{Client, StatusCode};
use serde_json::json;

use crate::testkit::{
    asserts, check_backend, get_backend_url, get_db_pool, get_json_status, get_parsed, mock, post_json_status,
    post_run, ConvGuard, Forest, ForestGrow, TreeSpec,
};

fn message_with_id<'a>(messages: &'a [serde_json::Value], id: &str) -> &'a serde_json::Value {
    messages.iter().find(|m| m["id"] == id).unwrap_or_else(|| panic!("message {id} not in GET response"))
}

#[tokio::test]
async fn query_sql_happy_path() {
    let pool = get_db_pool().await;
    let seed_conv_id = uuid::Uuid::new_v4().to_string();
    let marker = format!("esql-happy-{}", uuid::Uuid::new_v4());
    let mut guard = ConvGuard::new();
    guard.track(&seed_conv_id);
    sqlx::query!(r#"INSERT INTO conversations (id, title) VALUES (?, ?)"#, &seed_conv_id, &marker)
        .execute(&pool)
        .await
        .expect("seed the happy-path conversation");

    let query = format!("SELECT title FROM conversations WHERE title = '{marker}'");

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Query Sql - Happy Path")
                .root_user(format!("Mine it. {}", mock::query_sql(&query)))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_sql"]),
        )
        .await;

    let tree = forest.first_tree();
    let conv_id = forest.first_conv_id();

    assert_eq!(tree.message_count(), 4, "U -> C -> R -> A");
    tree.assert_role("$root_user", "user")
        .assert_role("$root_tool_use_1", "tool_use")
        .assert_role("$root_tool_result_1", "tool_result")
        .assert_role("$root_assistant", "assistant");

    let expected_rows = format!("[{{\"title\":\"{marker}\"}}]");
    tree.assert_content_type("$root_assistant", "text");
    tree.assert_content_eq("$root_assistant", &format!("mock query_sql result: {expected_rows}"));

    let (status, body_str) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    asserts::status(status, StatusCode::OK);
    let body: serde_json::Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let c_id = tree.ctx.require_id("$root_tool_use_1");
    let r_id = tree.ctx.require_id("$root_tool_result_1");

    let tool_use_block = &message_with_id(messages, &c_id)["content"][0];
    assert_eq!(tool_use_block["type"], "tool_use");
    assert_eq!(tool_use_block["id"], "mock_tu_1");
    assert_eq!(tool_use_block["name"], "query_sql");
    assert_eq!(tool_use_block["input"], json!({ "query": query }));

    let tool_result_block = &message_with_id(messages, &r_id)["content"][0];
    assert_eq!(tool_result_block["type"], "tool_result");
    assert_eq!(tool_result_block["tool_use_id"], "mock_tu_1");
    assert_eq!(tool_result_block["content"], expected_rows);
    assert_eq!(tool_result_block["is_error"], false, "a successful result carries is_error: false");

    drop(guard);
}

#[tokio::test]
async fn query_sql_guard_rejection() {
    let bad_query = "UPDATE conversations SET title = 'x'";

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Query Sql - Guard Rejection")
                .root_user(format!("Run it. {}", mock::query_sql(bad_query)))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_sql"]),
        )
        .await;

    let tree = forest.first_tree();
    let conv_id = forest.first_conv_id();

    assert_eq!(tree.message_count(), 4, "U -> C -> R -> A");
    tree.assert_role("$root_user", "user")
        .assert_role("$root_tool_use_1", "tool_use")
        .assert_role("$root_tool_result_1", "tool_result")
        .assert_role("$root_assistant", "assistant");

    const EXPECTED_ERR: &str = "Validation error: Only SELECT statements are allowed for safety.";
    tree.assert_content_type("$root_assistant", "text");
    tree.assert_content_eq("$root_assistant", &format!("mock query_sql result: {EXPECTED_ERR}"));

    let (status, body_str) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    asserts::status(status, StatusCode::OK);
    let body: serde_json::Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let c_id = tree.ctx.require_id("$root_tool_use_1");
    let r_id = tree.ctx.require_id("$root_tool_result_1");

    let tool_use_block = &message_with_id(messages, &c_id)["content"][0];
    assert_eq!(tool_use_block["type"], "tool_use");
    assert_eq!(tool_use_block["id"], "mock_tu_1");
    assert_eq!(tool_use_block["name"], "query_sql");
    assert_eq!(tool_use_block["input"], json!({ "query": bad_query }));

    let tool_result_block = &message_with_id(messages, &r_id)["content"][0];
    assert_eq!(tool_result_block["type"], "tool_result");
    assert_eq!(tool_result_block["tool_use_id"], "mock_tu_1");
    assert_eq!(tool_result_block["content"], EXPECTED_ERR);
    assert_eq!(tool_result_block["is_error"], true, "a rejected result carries is_error: true");
}

#[tokio::test]
async fn query_sql_truncation() {
    let pool = get_db_pool().await;
    let marker = format!("esql-trunc-{}", uuid::Uuid::new_v4());
    let mut guard = ConvGuard::new();
    for i in 0..101 {
        let id = uuid::Uuid::new_v4().to_string();
        let title = format!("{marker}-{i}");
        sqlx::query!(r#"INSERT INTO conversations (id, title) VALUES (?, ?)"#, &id, &title)
            .execute(&pool)
            .await
            .expect("seed a truncation conversation");
        guard.track(&id);
    }

    let query = format!("SELECT title FROM conversations WHERE title LIKE '{marker}-%'");

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Query Sql - Truncation")
                .root_user(format!("Mine it. {}", mock::query_sql(&query)))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_sql"]),
        )
        .await;

    let tree = forest.first_tree();
    let conv_id = forest.first_conv_id();

    assert_eq!(tree.message_count(), 4, "U -> C -> R -> A");

    let (status, body_str) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    asserts::status(status, StatusCode::OK);
    let body: serde_json::Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let r_id = tree.ctx.require_id("$root_tool_result_1");
    let tool_result_block = &message_with_id(messages, &r_id)["content"][0];
    assert_eq!(tool_result_block["type"], "tool_result");
    assert_eq!(tool_result_block["tool_use_id"], "mock_tu_1");
    assert_eq!(tool_result_block["is_error"], false, "truncation is a success, not a failure");

    const MARKER: &str = " // [truncated: showing first 100 of 101 rows]";
    let content = tool_result_block["content"].as_str().expect("content is a string");
    assert!(content.ends_with(MARKER), "the over-cap result carries the truncation marker, got: {content}");
    let json_prefix = content.strip_suffix(MARKER).expect("marker suffix present (asserted above)");
    let rows: Vec<serde_json::Value> = serde_json::from_str(json_prefix).expect("the JSON prefix is a valid row array");
    assert_eq!(rows.len(), 100, "exactly 100 rows (the cap): got {}", rows.len());
    for row in &rows {
        let title = row["title"].as_str().expect("each row carries a title string");
        assert!(title.starts_with(&format!("{marker}-")), "each returned row is one of the seeded rows, got: {title}");
    }

    drop(guard);
}

#[tokio::test]
async fn kind_insight_creation() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let value: serde_json::Value = post_run(
        &client,
        &format!("{base_url}/"),
        &json!({ "message": "insight seed", "model_id": "mock-chat-v1", "kind": "insight", "generate_reasoning": true }),
    )
    .await;
    let conv_id = value["conversation_id"].as_str().expect("response carries conversation_id").to_string();

    let (list_status, list_value) = get_parsed(&client, &format!("{base_url}/conversations")).await;
    asserts::status(list_status, StatusCode::OK);
    let entries = list_value.as_array().expect("conversations is an array");
    let mine = entries
        .iter()
        .find(|e| e["id"] == conv_id)
        .unwrap_or_else(|| panic!("created conversation {conv_id} not in the list: {list_value}"));
    assert_eq!(mine["kind"], json!("insight"), "the created conversation reads back as kind 'insight': {mine}");

    let pool = get_db_pool().await;
    sqlx::query!("DELETE FROM conversations WHERE id = ?", &conv_id)
        .execute(&pool)
        .await
        .expect("cleanup: failed to delete the insight conversation");
}

#[tokio::test]
async fn kind_default_chat() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let value: serde_json::Value = post_run(
        &client,
        &format!("{base_url}/"),
        &json!({ "message": "default seed", "model_id": "mock-chat-v1", "generate_reasoning": true }),
    )
    .await;
    let conv_id = value["conversation_id"].as_str().expect("response carries conversation_id").to_string();

    let (list_status, list_value) = get_parsed(&client, &format!("{base_url}/conversations")).await;
    asserts::status(list_status, StatusCode::OK);
    let entries = list_value.as_array().expect("conversations is an array");
    let mine = entries
        .iter()
        .find(|e| e["id"] == conv_id)
        .unwrap_or_else(|| panic!("created conversation {conv_id} not in the list: {list_value}"));
    assert_eq!(mine["kind"], json!("chat"), "an absent kind defaults to 'chat': {mine}");

    let pool = get_db_pool().await;
    sqlx::query!("DELETE FROM conversations WHERE id = ?", &conv_id)
        .execute(&pool)
        .await
        .expect("cleanup: failed to delete the default conversation");
}

#[tokio::test]
async fn kind_invalid_400() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, body) = post_json_status(
        &client,
        &format!("{base_url}/"),
        &json!({ "message": "bad seed", "model_id": "mock-chat-v1", "kind": "bogus", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::BAD_REQUEST);
    let value: serde_json::Value = serde_json::from_str(&body).expect("response body is valid JSON: {body}");
    let error = value["error"].as_str().expect("error field is a string");
    assert!(
        error.contains("kind must be one of 'chat', 'insight', 'import', 'onboarding'"),
        "the error names the valid literals, got: {error}"
    );
    assert!(error.contains("got 'bogus'"), "the error names the offending value, got: {error}");
}
