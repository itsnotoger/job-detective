//! `/query` endpoint: pins the hardened contract (plan 0025) —
//!
//! - the **relaxed guard** checks statement shape + table scope and nothing
//!   else: `WITH`-started CTEs pass (test 2), string literals containing
//!   formerly-blocked words or `--` pass (tests 3-4), while non-SELECT/WITH
//!   starts (test 5), out-of-scope tables (test 7), and embedded `;`
//!   (test 8) still 400 with the canonical guard strings;
//! - **write prevention is engine-enforced**: a data-modifying CTE
//!   (`WITH d AS (DELETE …)`) passes the guard and is rejected by the
//!   read-only pool at execution (test 6 — non-2xx, code not pinned);
//! - the **1000-row cap**: over-cap results return exactly 1000 rows with
//!   `truncated: true` (test 9);
//! - the **row value shapes**: the `row_to_json_value` type ladder —
//!   INTEGER decodes as i64 in full range (above i32::MAX and below
//!   i32::MIN), SQL NULL stays JSON null (not `0`), REAL stays f64, TEXT
//!   stays string (test 10).
//!
//! Success shape pinned throughout: `{"data": [...], "truncated": bool}` —
//! `data` is an array of row objects, `truncated` always present.
//!
//! Twelve plain `#[tokio::test]`s against a running backend (mock provider).
//! The two seeding tests (9, 10) carry fresh-UUID `company` markers and
//! delete their seed rows on the way out, so the run leaves no application
//! rows behind.

use reqwest::{Client, StatusCode};
use serde_json::json;

use crate::testkit::{check_backend, get_backend_url, get_db_pool, post_json_status};

/// POST /query with the given SQL; returns (status, parsed body).
async fn send_query(client: &Client, base_url: &str, query: &str) -> (StatusCode, serde_json::Value) {
    let (status, body) = post_json_status(client, &format!("{base_url}/query"), &json!({ "query": query })).await;
    let value: serde_json::Value =
        serde_json::from_str(&body).unwrap_or_else(|_| panic!("response body is valid JSON: {body}"));
    (status, value)
}

/// Assert the guard rejected with 400 and the body carries the EXACT
/// canonical error pair — `error` = the guard message (never a weakened
/// fragment), `details` = the `AppError::ValidationError` format
/// (`"Validation error: <msg>"`).
fn assert_guard_400(status: StatusCode, value: &serde_json::Value, expected_error: &str) {
    assert_eq!(status, StatusCode::BAD_REQUEST, "expected 400, got {status}: {value}");
    let error = value["error"].as_str().expect("error field is a string");
    assert_eq!(error, expected_error, "expected the canonical guard error string, got: {error}");
    let expected_details = format!("Validation error: {expected_error}");
    assert_eq!(
        value["details"].as_str(),
        Some(expected_details.as_str()),
        "details must carry the raw ValidationError format"
    );
}

/// 1. Simple SELECT: the baseline success path. 200 with a 1-row `data`
///    array (the `COUNT(*) AS x` row object) and `truncated: false`.
#[tokio::test]
async fn query_simple_select() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, value) = send_query(&client, &base_url, "SELECT COUNT(*) AS x FROM applications").await;

    assert_eq!(status, StatusCode::OK, "body: {value}");
    let data = value["data"].as_array().expect("data is an array of row objects");
    assert_eq!(data.len(), 1, "exactly 1 row: {value}");
    assert!(data[0]["x"].is_i64(), "the row object carries an integer x: {value}");
    assert_eq!(value["truncated"], json!(false), "truncated is false under the cap");
}

/// 2. CTE allowed: `WITH`-started statements pass the relaxed guard
///    (RED before the keyword blocklist was deleted — the guard now checks
///    shape + scope only). 200 with the success shape.
#[tokio::test]
async fn query_cte_allowed() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, value) =
        send_query(&client, &base_url, "WITH c AS (SELECT COUNT(*) AS n FROM conversations) SELECT * FROM c").await;

    assert_eq!(status, StatusCode::OK, "WITH-started CTE must pass the guard: body: {value}");
    assert!(value["data"].is_array(), "success shape carries a data array: {value}");
    assert_eq!(value["truncated"], json!(false), "truncated is false under the cap");
}

/// 3. Literal containing a formerly-blocked word: `'update'` inside a
///    string literal must not false-positive (the `contains()` blocklist is
///    gone — write prevention lives in the engine). 200.
#[tokio::test]
async fn query_literal_blocked_word() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, value) =
        send_query(&client, &base_url, "SELECT * FROM applications WHERE company LIKE '%update%'").await;

    assert_eq!(status, StatusCode::OK, "a string literal containing 'update' must not be rejected: body: {value}");
    assert!(value["data"].is_array(), "success shape carries a data array: {value}");
}

/// 4. Literal containing `--`: the comment ban is gone; `'--'` inside a
///    string literal is ordinary data (the `reasons` column). 200.
#[tokio::test]
async fn query_literal_comment() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, value) = send_query(&client, &base_url, "SELECT * FROM applications WHERE reasons LIKE '%--%'").await;

    assert_eq!(status, StatusCode::OK, "a string literal containing '--' must not be rejected: body: {value}");
    assert!(value["data"].is_array(), "success shape carries a data array: {value}");
}

/// 5. Non-SELECT/WITH start: the statement-shape check stays. 400 with the
///    canonical "Only SELECT statements" string.
#[tokio::test]
async fn query_rejects_update() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, value) = send_query(
        &client,
        &base_url,
        "UPDATE applications SET company = 'x' WHERE id = '00000000-0000-0000-0000-000000000000'",
    )
    .await;

    assert_guard_400(status, &value, "Only SELECT statements are allowed for safety.");
}

/// 6. Data-modifying CTE: `WITH d AS (DELETE …)` passes the guard (shape +
///    scope only — defense in depth) and is rejected by the READ-ONLY pool
///    at execution. Pin the rejection only; the status code is the engine
///    error path's, not a contract this test owns.
#[tokio::test]
async fn query_data_modifying_cte_rejected() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, value) =
        send_query(&client, &base_url, "WITH d AS (DELETE FROM applications RETURNING *) SELECT * FROM d").await;

    assert!(
        !status.is_success(),
        "the read-only engine must reject the data-modifying CTE: status={status}, body: {value}"
    );
}

/// 7. Table scope: `sqlite_master` exists in the engine but is not one of
///    the six user tables — the guard rejects it BEFORE execution (the
///    read-only pool would happily serve it), so this pins the scope check
///    itself. 400 with the canonical "must target" string (all six user
///    tables named, plan 0109 D2).
#[tokio::test]
async fn query_rejects_disallowed_table() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, value) = send_query(&client, &base_url, "SELECT * FROM sqlite_master").await;

    assert_guard_400(
        status,
        &value,
        "Query must target the 'applications', 'calibration_questions', 'conversations', 'conversation_messages', 'conversation_applications', or 'user_background' tables.",
    );
}

/// 8. Multi-statement: any embedded `;` is rejected by the
///    single-statement check. 400 with the canonical string.
#[tokio::test]
async fn query_rejects_multi_statement() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, value) =
        send_query(&client, &base_url, "SELECT 1 FROM applications; SELECT 2 FROM applications").await;

    assert_guard_400(status, &value, "Multiple statements are not allowed.");
}

/// 9. Row cap: seed 1001 rows directly via the testkit pool under a
///    distinctive `company` marker (fresh UUID — no collision), then query
///    for them: the response carries EXACTLY 1000 rows with `truncated:
///    true`. The seeded rows are deleted on the way out (fresh-UUID marker,
///    see the cleanup below) so the run leaves no application rows behind.
#[tokio::test]
async fn query_row_cap() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let marker = format!("rowcap-{}", uuid::Uuid::new_v4());
    let pool = get_db_pool().await;
    for _ in 0..1001 {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query!(r#"INSERT OR IGNORE INTO applications (id, company) VALUES (?, ?)"#, id, &marker)
            .execute(&pool)
            .await
            .expect("insert application row");
    }

    let (status, value) =
        send_query(&client, &base_url, &format!("SELECT * FROM applications WHERE company = '{marker}'")).await;

    assert_eq!(status, StatusCode::OK, "body: {value}");
    let data = value["data"].as_array().expect("data is an array of row objects");
    assert_eq!(data.len(), 1000, "exactly 1000 rows returned (the cap): got {} rows", data.len());
    assert_eq!(value["truncated"], json!(true), "truncated must be true above the cap");

    // Stop the DB leak: delete this run's seeded rows. The fresh-UUID marker
    // is unique to this run, so the delete is precise and cannot touch any
    // other row. A failed cleanup surfaces rather than being swallowed.
    sqlx::query!("DELETE FROM applications WHERE company = ?", &marker)
        .execute(&pool)
        .await
        .expect("cleanup: failed to delete the rowcap seed rows");
}

/// 10. Row value shapes: the `row_to_json_value` type ladder (plan 0027
///     Fix A) — INTEGER decodes as i64 in full range (above i32::MAX and
///     below i32::MIN), SQL NULL stays JSON null (not `0`), REAL stays
///     f64, TEXT stays string. One guard-passing query over a freshly
///     seeded row (fresh-UUID `company` marker, deleted on the way out):
///     the test owns its single row, so the exactly-one-row assertion
///     holds whether or not the table is otherwise empty.
#[tokio::test]
async fn query_row_value_shapes() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let marker = format!("rowshapes-{}", uuid::Uuid::new_v4());
    let pool = get_db_pool().await;
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(r#"INSERT OR IGNORE INTO applications (id, company) VALUES (?, ?)"#, id, &marker)
        .execute(&pool)
        .await
        .expect("insert application row");

    let (status, value) = send_query(
        &client,
        &base_url,
        &format!("SELECT 4294967296 AS big, -2147483649 AS small, NULL AS missing, 1.5 AS half, 'text' AS t FROM applications WHERE company = '{marker}' LIMIT 1"),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "body: {value}");
    let data = value["data"].as_array().expect("data is an array of row objects");
    assert_eq!(data.len(), 1, "exactly 1 row: {value}");
    assert_eq!(data[0]["big"], json!(4294967296i64), "INTEGER above i32::MAX must decode as i64: {value}");
    assert_eq!(data[0]["small"], json!(-2147483649i64), "INTEGER below i32::MIN must decode as i64: {value}");
    assert_eq!(data[0]["missing"], json!(null), "SQL NULL must stay JSON null, not 0: {value}");
    assert_eq!(data[0]["half"], json!(1.5f64), "REAL must decode as f64: {value}");
    assert_eq!(data[0]["t"], json!("text"), "TEXT must decode as string: {value}");

    // Stop the DB leak: delete this run's seeded row. The fresh-UUID marker
    // is unique to this run, so the delete is precise and cannot touch any
    // other row. A failed cleanup surfaces rather than being swallowed.
    sqlx::query!("DELETE FROM applications WHERE company = ?", &marker)
        .execute(&pool)
        .await
        .expect("cleanup: failed to delete the rowshapes seed row");
}

/// 11. Whitelisted `calibration_questions` (plan 0109 D2): the calibration
///     Q&A library is one of the six user tables — a plain SELECT passes the
///     guard and returns the success shape (rows may be legitimately empty).
#[tokio::test]
async fn query_calibration_questions_select() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, value) =
        send_query(&client, &base_url, "SELECT id, question, answer FROM calibration_questions").await;

    assert_eq!(status, StatusCode::OK, "calibration_questions is a whitelisted user table: body: {value}");
    assert!(value["data"].is_array(), "success shape carries a data array: {value}");
    assert_eq!(value["truncated"], json!(false), "truncated is false under the cap");
}

/// 12. Whitelisted `user_background` (plan 0109 D2): the keyed background
///     table is one of the six user tables — a plain SELECT passes the guard
///     and returns the success shape (the seeded `default` row may carry
///     empty content).
#[tokio::test]
async fn query_user_background_select() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, value) = send_query(&client, &base_url, "SELECT key, content, updated_at FROM user_background").await;

    assert_eq!(status, StatusCode::OK, "user_background is a whitelisted user table: body: {value}");
    assert!(value["data"].is_array(), "success shape carries a data array: {value}");
    assert_eq!(value["truncated"], json!(false), "truncated is false under the cap");
}
