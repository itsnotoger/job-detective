//! `execute_sql` native tool (plan 0046) — the read-only SQL tool that lets the
//! model mine patterns and statistics across the Job Detective database.
//!
//! The mock provider's `[MOCK_EXECUTE_SQL: <query>]` gate drives a real
//! `execute_sql` native tool call: the test bakes a raw SQL string into the
//! first user message, the mock emits the ToolUse with that string VERBATIM as
//! the `query` input, the backend runs it (or the guard rejects it), and the
//! mock's terminal text echoes the tool result. These scenarios pin, end to
//! end over the public API:
//!
//! 1. happy path — a guard-passing SELECT executes on the read-only pool and
//!    the row serializes through the shared `row_to_json_value` ladder
//!    (`is_error: false`, compact JSON array, echoed into the final text);
//! 2. guard rejection — a non-SELECT statement is rejected by `validate_query`
//!    and the RAW validation message becomes a FAILED tool_result
//!    (`is_error: true`, never a generic error);
//! 3. truncation — a >100-row result returns exactly the first 100 rows plus
//!    the truncation marker (SQL_ROW_CAP = 100).
//!
//! The three `kind` scenarios (plan 0046 D3) pin the request-boundary
//! validation of the optional conversation `kind` on conversation creation
//! (insight / default chat / invalid → 400 naming the literals) and its
//! read-back through the conversation list.
//!
//! The two seeding tests (1, 3) carry fresh-UUID `title` markers and delete
//! their seed rows on the way out, so the run leaves no stray conversations
//! behind; the forest conversations follow the established fresh-UUID pattern
//! (their messages cascade with the conversation).

use reqwest::{Client, StatusCode};
use serde_json::json;

use crate::testkit::{
    check_backend, get_backend_url, get_db_pool, get_json_status, get_parsed, post_json_status,
    Forest, ForestGrow, TreeSpec,
};

/// Find the GET-boundary message object for a UUID, or panic (the same data
/// the frontend renders — the tool payload and result content are asserted
/// here, not through the tree's internal state).
fn message_with_id<'a>(messages: &'a [serde_json::Value], id: &str) -> &'a serde_json::Value {
    messages
        .iter()
        .find(|m| m["id"] == id)
        .unwrap_or_else(|| panic!("message {id} not in GET response"))
}

/// 1. Happy path: a guard-passing SELECT executes on the read-only pool; the
///    single row serializes through `row_to_json_value` to a compact JSON
///    array (`[{"title":"<marker>"}]`), the tool_result is a SUCCESS
///    (`is_error: false`), and the mock's terminal text echoes the result.
#[tokio::test]
async fn execute_sql_happy_path() {
    let pool = get_db_pool().await;
    let seed_conv_id = uuid::Uuid::new_v4().to_string();
    let marker = format!("esql-happy-{}", uuid::Uuid::new_v4());
    // Seed one conversation the query will target (fresh-UUID marker).
    sqlx::query!(
        r#"INSERT INTO conversations (id, title) VALUES (?, ?)"#,
        &seed_conv_id,
        &marker
    )
    .execute(&pool)
    .await
    .expect("seed the happy-path conversation");

    let query = format!("SELECT title FROM conversations WHERE title = '{marker}'");

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Execute Sql - Happy Path")
                .root_user(format!("Mine it. [MOCK_EXECUTE_SQL: {query}]"))
                .root_assy("ignored — the mock decides")
                .root_tools(["execute_sql"]),
        )
        .await;

    let tree = forest.first_tree();
    let conv_id = forest.first_conv_id();

    // The run is the full tool turn U -> C -> R -> A.
    assert_eq!(tree.message_count(), 4, "U -> C -> R -> A");
    tree.assert_role("$root_user", "user")
        .assert_role("$root_tool_use_1", "tool_use")
        .assert_role("$root_tool_result_1", "tool_result")
        .assert_role("$root_assistant", "assistant");

    // The run ends in a final text echoing the tool result.
    let expected_rows = format!("[{{\"title\":\"{marker}\"}}]");
    tree.assert_content_type("$root_assistant", "text");
    tree.assert_content_eq("$root_assistant", &format!("mock execute_sql result: {expected_rows}"));

    // The per-block payload via the GET boundary.
    let (status, body_str) = get_json_status(
        &forest.client,
        &format!("{}/conversations/{}", forest.base_url, conv_id),
    )
    .await;
    assert!(status.is_success(), "GET conversation returned {status}");
    let body: serde_json::Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let c_id = tree.ctx.require_id("$root_tool_use_1");
    let r_id = tree.ctx.require_id("$root_tool_result_1");

    // The C node carries the test-specified query VERBATIM.
    let tool_use_block = &message_with_id(messages, &c_id)["content"][0];
    assert_eq!(tool_use_block["type"], "tool_use");
    assert_eq!(tool_use_block["id"], "mock_tu_1");
    assert_eq!(tool_use_block["name"], "execute_sql");
    assert_eq!(tool_use_block["input"], json!({ "query": query }));

    // The R node is the SUCCESS result: compact JSON array, is_error: false.
    let tool_result_block = &message_with_id(messages, &r_id)["content"][0];
    assert_eq!(tool_result_block["type"], "tool_result");
    assert_eq!(tool_result_block["tool_use_id"], "mock_tu_1");
    assert_eq!(tool_result_block["content"], expected_rows);
    assert_eq!(
        tool_result_block["is_error"], false,
        "a successful result carries is_error: false"
    );

    // Stop the DB leak: delete the seeded conversation (its messages cascade).
    sqlx::query!("DELETE FROM conversations WHERE id = ?", &seed_conv_id)
        .execute(&pool)
        .await
        .expect("cleanup: failed to delete the happy-path seed conversation");
}

/// 2. Guard rejection: a non-SELECT statement is rejected by `validate_query`
///    BEFORE execution, and the RAW validation message becomes a FAILED
///    tool_result (`is_error: true`) — never a generic "something went wrong".
///    No data is touched (rejection precedes execution), so no cleanup.
#[tokio::test]
async fn execute_sql_guard_rejection() {
    let bad_query = "UPDATE conversations SET title = 'x'";

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Execute Sql - Guard Rejection")
                .root_user(format!("Run it. [MOCK_EXECUTE_SQL: {bad_query}]"))
                .root_assy("ignored — the mock decides")
                .root_tools(["execute_sql"]),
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
    // The run ends in a final text echoing the FAILED result's error text.
    tree.assert_content_type("$root_assistant", "text");
    tree.assert_content_eq("$root_assistant", &format!("mock execute_sql result: {EXPECTED_ERR}"));

    let (status, body_str) = get_json_status(
        &forest.client,
        &format!("{}/conversations/{}", forest.base_url, conv_id),
    )
    .await;
    assert!(status.is_success(), "GET conversation returned {status}");
    let body: serde_json::Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let c_id = tree.ctx.require_id("$root_tool_use_1");
    let r_id = tree.ctx.require_id("$root_tool_result_1");

    // The C node carries the rejected query VERBATIM.
    let tool_use_block = &message_with_id(messages, &c_id)["content"][0];
    assert_eq!(tool_use_block["type"], "tool_use");
    assert_eq!(tool_use_block["id"], "mock_tu_1");
    assert_eq!(tool_use_block["name"], "execute_sql");
    assert_eq!(tool_use_block["input"], json!({ "query": bad_query }));

    // The R node is the FAILED result: the RAW guard message, is_error: true.
    let tool_result_block = &message_with_id(messages, &r_id)["content"][0];
    assert_eq!(tool_result_block["type"], "tool_result");
    assert_eq!(tool_result_block["tool_use_id"], "mock_tu_1");
    assert_eq!(tool_result_block["content"], EXPECTED_ERR);
    assert_eq!(
        tool_result_block["is_error"], true,
        "a rejected result carries is_error: true"
    );
}

/// 3. Truncation: seed 101 conversations under a fresh-UUID marker; a query
///    matching all 101 returns EXACTLY the first 100 rows (SQL_ROW_CAP) plus
///    the truncation marker. The seed rows are deleted on the way out.
#[tokio::test]
async fn execute_sql_truncation() {
    let pool = get_db_pool().await;
    let marker = format!("esql-trunc-{}", uuid::Uuid::new_v4());
    // Seed 101 conversations (one over the cap).
    for i in 0..101 {
        let id = uuid::Uuid::new_v4().to_string();
        let title = format!("{marker}-{i}");
        sqlx::query!(
            r#"INSERT INTO conversations (id, title) VALUES (?, ?)"#,
            &id,
            &title
        )
        .execute(&pool)
        .await
        .expect("seed a truncation conversation");
    }

    let query = format!("SELECT title FROM conversations WHERE title LIKE '{marker}-%'");

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Execute Sql - Truncation")
                .root_user(format!("Mine it. [MOCK_EXECUTE_SQL: {query}]"))
                .root_assy("ignored — the mock decides")
                .root_tools(["execute_sql"]),
        )
        .await;

    let tree = forest.first_tree();
    let conv_id = forest.first_conv_id();

    assert_eq!(tree.message_count(), 4, "U -> C -> R -> A");

    let (status, body_str) = get_json_status(
        &forest.client,
        &format!("{}/conversations/{}", forest.base_url, conv_id),
    )
    .await;
    assert!(status.is_success(), "GET conversation returned {status}");
    let body: serde_json::Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let r_id = tree.ctx.require_id("$root_tool_result_1");
    let tool_result_block = &message_with_id(messages, &r_id)["content"][0];
    assert_eq!(tool_result_block["type"], "tool_result");
    assert_eq!(tool_result_block["tool_use_id"], "mock_tu_1");
    assert_eq!(
        tool_result_block["is_error"], false,
        "truncation is a success, not a failure"
    );

    // The result carries exactly the first 100 rows plus the truncation marker.
    const MARKER: &str = " // [truncated: showing first 100 of 101 rows]";
    let content = tool_result_block["content"].as_str().expect("content is a string");
    assert!(
        content.ends_with(MARKER),
        "the over-cap result carries the truncation marker, got: {content}"
    );
    let json_prefix = content
        .strip_suffix(MARKER)
        .expect("marker suffix present (asserted above)");
    let rows: Vec<serde_json::Value> =
        serde_json::from_str(json_prefix).expect("the JSON prefix is a valid row array");
    assert_eq!(rows.len(), 100, "exactly 100 rows (the cap): got {}", rows.len());
    for row in &rows {
        let title = row["title"].as_str().expect("each row carries a title string");
        assert!(
            title.starts_with(&format!("{marker}-")),
            "each returned row is one of the seeded rows, got: {title}"
        );
    }

    // Stop the DB leak: delete this run's seeded rows (fresh-UUID marker).
    sqlx::query!("DELETE FROM conversations WHERE title LIKE ?", format!("{marker}-%"))
        .execute(&pool)
        .await
        .expect("cleanup: failed to delete the truncation seed rows");
}

/// 4. kind = "insight": creating a conversation with `kind: "insight"`
///    succeeds (200) and the kind reads back as `"insight"` through the
///    conversation list. Cleanup: delete the created conversation (its
///    messages cascade).
#[tokio::test]
async fn kind_insight_creation() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, body) = post_json_status(
        &client,
        &format!("{base_url}/"),
        &json!({ "message": "insight seed", "model_id": "mock-chat-v1", "kind": "insight" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "kind 'insight' must be accepted: body={body}");
    let value: serde_json::Value =
        serde_json::from_str(&body).expect("response body is valid JSON: {body}");
    let conv_id = value["conversation_id"]
        .as_str()
        .expect("response carries conversation_id")
        .to_string();

    // The kind reads back through the conversation list.
    let (list_status, list_value) = get_parsed(&client, &format!("{base_url}/conversations")).await;
    assert_eq!(list_status, StatusCode::OK, "list conversations: {list_value}");
    let entries = list_value.as_array().expect("conversations is an array");
    let mine = entries
        .iter()
        .find(|e| e["id"] == conv_id)
        .unwrap_or_else(|| panic!("created conversation {conv_id} not in the list: {list_value}"));
    assert_eq!(
        mine["kind"],
        json!("insight"),
        "the created conversation reads back as kind 'insight': {mine}"
    );

    // Cleanup: delete the created conversation (its messages cascade).
    let pool = get_db_pool().await;
    sqlx::query!("DELETE FROM conversations WHERE id = ?", &conv_id)
        .execute(&pool)
        .await
        .expect("cleanup: failed to delete the insight conversation");
}

/// 5. kind default = "chat": creating a conversation WITHOUT a `kind` field
///    succeeds (200) and the kind reads back as the default `"chat"` through
///    the conversation list.
#[tokio::test]
async fn kind_default_chat() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, body) = post_json_status(
        &client,
        &format!("{base_url}/"),
        &json!({ "message": "default seed", "model_id": "mock-chat-v1" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "absent kind must default to 'chat': body={body}");
    let value: serde_json::Value =
        serde_json::from_str(&body).expect("response body is valid JSON: {body}");
    let conv_id = value["conversation_id"]
        .as_str()
        .expect("response carries conversation_id")
        .to_string();

    let (list_status, list_value) = get_parsed(&client, &format!("{base_url}/conversations")).await;
    assert_eq!(list_status, StatusCode::OK, "list conversations: {list_value}");
    let entries = list_value.as_array().expect("conversations is an array");
    let mine = entries
        .iter()
        .find(|e| e["id"] == conv_id)
        .unwrap_or_else(|| panic!("created conversation {conv_id} not in the list: {list_value}"));
    assert_eq!(
        mine["kind"],
        json!("chat"),
        "an absent kind defaults to 'chat': {mine}"
    );

    // Cleanup: delete the created conversation (its messages cascade).
    let pool = get_db_pool().await;
    sqlx::query!("DELETE FROM conversations WHERE id = ?", &conv_id)
        .execute(&pool)
        .await
        .expect("cleanup: failed to delete the default conversation");
}

/// 6. Invalid kind → 400: a `kind` outside ('chat','insight') is rejected at
///    the request boundary with a message naming BOTH the valid literals and
///    the offending value. Validation precedes the INSERT, so no conversation
///    is created and there is nothing to clean up.
#[tokio::test]
async fn kind_invalid_400() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, body) = post_json_status(
        &client,
        &format!("{base_url}/"),
        &json!({ "message": "bad seed", "model_id": "mock-chat-v1", "kind": "bogus" }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "an invalid kind must be rejected with 400: body={body}"
    );
    let value: serde_json::Value =
        serde_json::from_str(&body).expect("response body is valid JSON: {body}");
    let error = value["error"].as_str().expect("error field is a string");
    assert!(
        error.contains("kind must be 'chat' or 'insight'"),
        "the error names the valid literals, got: {error}"
    );
    assert!(
        error.contains("got 'bogus'"),
        "the error names the offending value, got: {error}"
    );
}
