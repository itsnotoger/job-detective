//! `POST /analyze` (the insights tool loop, plan 0023): pins the
//! restructured single-call loop and the mock provider's tool-calling
//! mode —
//!
//! - **plain echo** (test 1): no marker → the mock's byte-for-byte echo
//!   behavior is untouched;
//! - **contract** (test 2): a missing `model_id` still 400s with the
//!   canonical "model_id is required" string;
//! - **real execution** (tests 3-4): scripted `[MOCK_TOOLS: …]` steps are
//!   executed against the live tables (via the read-only pool) and the
//!   row JSON is fed back to the LLM — the final echo carries the step's
//!   result object, proving the loop ran N steps and terminated;
//! - **feedback path** (tests 5-6): a guard-rejected query and a
//!   runtime SQL error are fed back as a User message (the LLM gets a
//!   retry round) — the insight is a plain echo again, NOT the old-code
//!   apology shape;
//! - **error paths** (tests 7-9): an empty query in a tool call, an
//!   unsupported tool, and loop exhaustion all 500 with the raw detail
//!   pinned in `details` (the `error` field is the generic "An internal
//!   server error occurred");
//! - **row cap** (test 10): a single-step result far below the 1000-row
//!   cap carries NO `truncated` marker — the marker is appended only when
//!   the cap actually truncates (E3).
//!
//! Ten plain `#[tokio::test]`s against a running backend (mock provider).
//! The /analyze endpoint is stateless — no conversation tree, no cleanup.
//! All scripted SQL passes the query guard and targets a real table;
//! `SELECT COUNT(*) …` returns exactly one row regardless of DB state.

use reqwest::{Client, StatusCode};
use serde_json::json;

use crate::testkit::{check_backend, get_backend_url, post_json_status};

/// POST /analyze with the given JSON body; returns (status, parsed body).
async fn send_analyze(
    client: &Client,
    base_url: &str,
    body: &serde_json::Value,
) -> (StatusCode, serde_json::Value) {
    let (status, text) = post_json_status(
        client,
        &format!("{base_url}/analyze"),
        body,
    )
    .await;
    let value: serde_json::Value =
        serde_json::from_str(&text).expect(&format!("response body is valid JSON: {text}"));
    (status, value)
}

/// Pull the `insight` field out of a 200 /analyze response.
fn get_insight(value: &serde_json::Value) -> String {
    value["insight"]
        .as_str()
        .expect("insight field is a string")
        .to_string()
}

/// Pull the `details` field out of a 500 /analyze response.
fn get_details(value: &serde_json::Value) -> String {
    value["details"]
        .as_str()
        .expect("details field is a string")
        .to_string()
}

/// 1. Plain prompt, no marker: the mock's pre-existing echo behavior is
///    byte-for-byte — the insight is exactly the echo of the prompt.
#[tokio::test]
async fn analyze_echo_no_tools() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let prompt = "How many applications do I have?";
    let (status, value) = send_analyze(
        &client,
        &base_url,
        &json!({ "prompt": prompt, "model_id": "test-model" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "body: {value}");
    assert_eq!(
        get_insight(&value),
        format!("mock llm response for user message: {prompt}"),
        "no marker → byte-for-byte echo of the prompt"
    );
}

/// 2. Contract: `model_id` omitted from the body → 400 with the
///    canonical "model_id is required" string.
#[tokio::test]
async fn analyze_missing_model_id() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, value) = send_analyze(&client, &base_url, &json!({ "prompt": "anything" })).await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {value}");
    let error = value["error"].as_str().expect("error field is a string");
    assert!(
        error.contains("model_id is required"),
        "the 400 must name the missing field: {error}"
    );
}

/// 3. Single scripted step: the query is executed against the live table
///    and the row JSON is fed back to the LLM — the final echo carries
///    the step's result object `{"one": …}`.
#[tokio::test]
async fn analyze_single_tool_call() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let prompt = "[MOCK_TOOLS: SELECT COUNT(*) AS one FROM applications]";
    let (status, value) = send_analyze(
        &client,
        &base_url,
        &json!({ "prompt": prompt, "model_id": "test-model" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "body: {value}");
    let insight = get_insight(&value);
    assert!(
        insight.contains(r#"{"one":"#),
        "the executed step's result object must be in the feedback: {insight}"
    );
}

/// 4. Two scripted steps: the loop runs both steps (the assistant reply is
///    recorded between them) and terminates — the final echo carries the
///    SECOND step's result object `{"two": …}`.
#[tokio::test]
async fn analyze_multi_step_tool_chain() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let prompt =
        "[MOCK_TOOLS: SELECT COUNT(*) AS one FROM applications | SELECT COUNT(*) AS two FROM conversations]";
    let (status, value) = send_analyze(
        &client,
        &base_url,
        &json!({ "prompt": prompt, "model_id": "test-model" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "body: {value}");
    let insight = get_insight(&value);
    assert!(
        insight.contains(r#"{"two":"#),
        "the second step's result object must be in the feedback: {insight}"
    );
}

/// 5. Guard-rejected query: `DELETE …` fails the statement-shape check;
///    the rejection is fed back as a User message and the LLM gets a retry
///    round — the insight is the plain echo again, NOT the old-code apology
///    shape ("I'm sorry, …").
#[tokio::test]
async fn analyze_guard_rejected_feedback() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let prompt = "[MOCK_TOOLS: DELETE FROM applications WHERE 1=1]";
    let (status, value) = send_analyze(
        &client,
        &base_url,
        &json!({ "prompt": prompt, "model_id": "test-model" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "body: {value}");
    let insight = get_insight(&value);
    assert!(
        insight.starts_with("mock llm response for user message:"),
        "the rejection must be fed back as a User message the LLM echoes: {insight}"
    );
    assert!(
        !insight.contains("I'm sorry"),
        "no old-code apology shape in the feedback path: {insight}"
    );
}

/// 6. Runtime SQL error: the query passes the guard (allowed table, no
///    blocked keywords) but fails in the engine — the "no such column"
///    error is fed back as a User message.
#[tokio::test]
async fn analyze_runtime_sql_error_feedback() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let prompt = "[MOCK_TOOLS: SELECT nonexistent_column FROM applications]";
    let (status, value) = send_analyze(
        &client,
        &base_url,
        &json!({ "prompt": prompt, "model_id": "test-model" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "body: {value}");
    let insight = get_insight(&value);
    assert!(
        insight.contains("no such column"),
        "the engine error must be in the feedback: {insight}"
    );
}

/// 7. Malformed empty tool call: `[TOOL_CALL: execute_sql:]` with no query
///    → 500; the raw reply is pinned in `details`.
#[tokio::test]
async fn analyze_malformed_empty_tool_call() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let prompt = "[MOCK_TOOL_EMPTY]";
    let (status, value) = send_analyze(
        &client,
        &base_url,
        &json!({ "prompt": prompt, "model_id": "test-model" }),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "body: {value}"
    );
    let details = get_details(&value);
    assert!(
        details.contains("empty query"),
        "the 500 detail must name the empty query: {details}"
    );
}

/// 8. Unsupported tool: a `[TOOL_CALL:]` for a non-execute_sql tool → 500;
///    the raw reply (carrying `fetch_web`) is pinned in `details`.
#[tokio::test]
async fn analyze_unknown_tool_call() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let prompt = "[MOCK_TOOL_UNKNOWN]";
    let (status, value) = send_analyze(
        &client,
        &base_url,
        &json!({ "prompt": prompt, "model_id": "test-model" }),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "body: {value}"
    );
    let details = get_details(&value);
    assert!(
        details.contains("fetch_web"),
        "the 500 detail must carry the raw reply with the unknown tool: {details}"
    );
}

/// 9. Loop exhaustion: all five iterations issue tool calls (five scripted
///    steps, one per allowed table) and never produce a final answer → 500
///    with "exceeded 5 iterations" pinned in `details`.
#[tokio::test]
async fn analyze_tool_loop_exhaustion() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let prompt = "[MOCK_TOOLS: SELECT COUNT(*) AS s1 FROM applications | SELECT COUNT(*) AS s2 FROM conversations | SELECT COUNT(*) AS s3 FROM conversation_messages | SELECT COUNT(*) AS s4 FROM applications | SELECT COUNT(*) AS s5 FROM conversations]";
    let (status, value) = send_analyze(
        &client,
        &base_url,
        &json!({ "prompt": prompt, "model_id": "test-model" }),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "body: {value}"
    );
    let details = get_details(&value);
    assert!(
        details.contains("exceeded 5 iterations"),
        "the 500 detail must name the exhaustion: {details}"
    );
}

/// 10. Row cap (E3): a single-step result far below the 1000-row cap must
///     NOT carry the truncation marker — the marker is appended only when
///     the cap actually truncates. The test DB is far under 1000 rows, so
///     the marker's absence pins the below-cap path.
#[tokio::test]
async fn analyze_tool_result_below_cap_no_truncation_marker() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let prompt = "[MOCK_TOOLS: SELECT COUNT(*) AS one FROM applications]";
    let (status, value) = send_analyze(
        &client,
        &base_url,
        &json!({ "prompt": prompt, "model_id": "test-model" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "body: {value}");
    let insight = get_insight(&value);
    assert!(
        insight.contains(r#"{"one":"#),
        "the executed step's result object must be in the feedback: {insight}"
    );
    assert!(
        !insight.contains("truncated"),
        "below the 1000-row cap there is no truncation marker: {insight}"
    );
}
