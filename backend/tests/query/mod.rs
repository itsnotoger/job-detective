use reqwest::{Client, StatusCode};
use serde_json::json;

use crate::testkit::{asserts, check_backend, get_backend_url, get_db_pool, post_json_status};

async fn send_query(client: &Client, base_url: &str, query: &str) -> (StatusCode, serde_json::Value) {
    let (status, body) = post_json_status(client, &format!("{base_url}/query"), &json!({ "query": query })).await;
    let value: serde_json::Value =
        serde_json::from_str(&body).unwrap_or_else(|_| panic!("response body is valid JSON: {body}"));
    (status, value)
}

fn assert_guard_400(status: StatusCode, value: &serde_json::Value, expected_error: &str) {
    asserts::status(status, StatusCode::BAD_REQUEST);
    let expected_details = format!("Validation error: {expected_error}");
    asserts::field(value, "/error", &json!(expected_error));
    asserts::field(value, "/details", &json!(expected_details));
}

#[tokio::test]
async fn query_simple_select() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, value) = send_query(&client, &base_url, "SELECT COUNT(*) AS x FROM applications").await;

    asserts::status(status, StatusCode::OK);
    let data = value["data"].as_array().expect("data is an array of row objects");
    assert_eq!(data.len(), 1, "exactly 1 row: {value}");
    assert!(data[0]["x"].is_i64(), "the row object carries an integer x: {value}");
    asserts::field(&value, "/truncated", &json!(false));
}

#[tokio::test]
async fn query_cte_allowed() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, value) =
        send_query(&client, &base_url, "WITH c AS (SELECT COUNT(*) AS n FROM conversations) SELECT * FROM c").await;

    asserts::status(status, StatusCode::OK);
    assert!(value["data"].is_array(), "success shape carries a data array: {value}");
    asserts::field(&value, "/truncated", &json!(false));
}

#[tokio::test]
async fn query_literal_blocked_word() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, value) =
        send_query(&client, &base_url, "SELECT * FROM applications WHERE company_name LIKE '%update%'").await;

    asserts::status(status, StatusCode::OK);
    assert!(value["data"].is_array(), "success shape carries a data array: {value}");
}

#[tokio::test]
async fn query_literal_comment() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, value) =
        send_query(&client, &base_url, "SELECT * FROM applications WHERE rejection_wording LIKE '%--%'").await;

    asserts::status(status, StatusCode::OK);
    assert!(value["data"].is_array(), "success shape carries a data array: {value}");
}

#[tokio::test]
async fn query_rejects_update() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, value) = send_query(
        &client,
        &base_url,
        "UPDATE applications SET company_name = 'x' WHERE id = '00000000-0000-0000-0000-000000000000'",
    )
    .await;

    assert_guard_400(status, &value, "Only SELECT statements are allowed for safety.");
}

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

#[tokio::test]
async fn query_rejects_disallowed_table() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, value) = send_query(&client, &base_url, "SELECT * FROM sqlite_master").await;

    assert_guard_400(
        status,
        &value,
        "Query must target the 'applications', 'calibration_questions', 'content_blocks', 'conversations', 'conversation_messages', 'conversation_applications', 'user_background', or 'import_deferred_rows' tables.",
    );
}

#[tokio::test]
async fn query_rejects_multi_statement() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, value) =
        send_query(&client, &base_url, "SELECT 1 FROM applications; SELECT 2 FROM applications").await;

    assert_guard_400(status, &value, "Multiple statements are not allowed.");
}

#[tokio::test]
async fn query_row_cap() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let marker = format!("rowcap-{}", uuid::Uuid::new_v4());
    let pool = get_db_pool().await;
    for _ in 0..1001 {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query!(
            r#"INSERT OR IGNORE INTO applications (id, company_name, job_title, action_state, revision) VALUES (?, ?, 'seed role', 'to_apply', 0)"#,
            id,
            &marker
        )
        .execute(&pool)
        .await
        .expect("insert application row");
    }

    let (status, value) =
        send_query(&client, &base_url, &format!("SELECT * FROM applications WHERE company_name = '{marker}'")).await;

    asserts::status(status, StatusCode::OK);
    let data = value["data"].as_array().expect("data is an array of row objects");
    assert_eq!(data.len(), 1000, "exactly 1000 rows returned (the cap): got {} rows", data.len());
    asserts::field(&value, "/truncated", &json!(true));

    sqlx::query!("DELETE FROM applications WHERE company_name = ?", &marker)
        .execute(&pool)
        .await
        .expect("cleanup: failed to delete the rowcap seed rows");
}

#[tokio::test]
async fn query_row_value_shapes() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let marker = format!("rowshapes-{}", uuid::Uuid::new_v4());
    let pool = get_db_pool().await;
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        r#"INSERT OR IGNORE INTO applications (id, company_name, job_title, action_state, revision) VALUES (?, ?, 'seed role', 'to_apply', 0)"#,
        id,
        &marker
    )
    .execute(&pool)
    .await
    .expect("insert application row");

    let (status, value) = send_query(
        &client,
        &base_url,
        &format!("SELECT 4294967296 AS big, -2147483649 AS small, NULL AS missing, 1.5 AS half, 'text' AS t FROM applications WHERE company_name = '{marker}' LIMIT 1"),
    )
    .await;

    asserts::status(status, StatusCode::OK);
    let data = value["data"].as_array().expect("data is an array of row objects");
    assert_eq!(data.len(), 1, "exactly 1 row: {value}");
    asserts::field(&value, "/data/0/big", &json!(4294967296i64));
    asserts::field(&value, "/data/0/small", &json!(-2147483649i64));
    assert_eq!(data[0]["missing"], json!(null), "SQL NULL must stay JSON null, not 0: {value}");
    asserts::field(&value, "/data/0/half", &json!(1.5f64));
    asserts::field(&value, "/data/0/t", &json!("text"));

    sqlx::query!("DELETE FROM applications WHERE company_name = ?", &marker)
        .execute(&pool)
        .await
        .expect("cleanup: failed to delete the rowshapes seed row");
}

#[tokio::test]
async fn query_calibration_questions_select() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, value) =
        send_query(&client, &base_url, "SELECT id, question, answer FROM calibration_questions").await;

    asserts::status(status, StatusCode::OK);
    assert!(value["data"].is_array(), "success shape carries a data array: {value}");
    asserts::field(&value, "/truncated", &json!(false));
}

#[tokio::test]
async fn query_user_background_select() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, value) = send_query(&client, &base_url, "SELECT key, content, updated_at FROM user_background").await;

    asserts::status(status, StatusCode::OK);
    assert!(value["data"].is_array(), "success shape carries a data array: {value}");
    asserts::field(&value, "/truncated", &json!(false));
}
