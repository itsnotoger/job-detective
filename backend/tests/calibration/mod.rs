//! Calibration Q&A (plan 0036, backend): the record/suggest/derive loop over
//! the `calibration_questions` table —
//!
//! - **round-trip** (test 1): record a Q&A → `GET /calibration/questions`
//!   (the global list — plan 0048 D1 de-scoped it from jobs) returns it with
//!   the recorded fields; deleting the job does NOT remove it (the
//!   `application_id` FK cascade is gone — D4 durability: calibration is
//!   about the user, not the thread);
//! - **ordering** (test 2): the global list comes back in insertion order
//!   (`created_at ASC, rowid ASC` — pinned here by matching the
//!   server-returned ids);
//! - **suggest** (test 3): `POST /calibration/suggest` (mock) returns a
//!   non-empty `suggestions` array and does NOT persist anything (the global
//!   list is unchanged afterwards);
//! - **derive** (test 4): `POST /calibration/derive` (mock) returns a
//!   non-empty `draft` and does NOT write `user_background` — `GET
//!   /user-background` (the `default` key) is byte-identical before and
//!   after; the recorded answer survives the job delete (D4);
//! - **model_id contract** (test 5): a missing `model_id` 400s and names
//!   `model_id` on both `suggest` and `derive` (checked before any job
//!   lookup, so no job needs to exist).
//!
//! Test hygiene (HARD): the library is GLOBAL (plan 0048 D1), so tests
//! cannot assert list length or emptiness — they locate their own rows by
//! the server-returned id (and diff the id set for suggest). The job-delete
//! cascade is gone, so each test EXPLICITLY deletes the calibration rows it
//! creates (direct SQL — the public DELETE endpoint lands in plan 0048
//! increment 2); jobs and conversations go via the API + `Forest` Drop
//! cleanup. No test ever writes the real user background (the `default` key
//! is the user's own data) — test 4 is a read-only assertion only.
//!
//! Five `#[tokio::test]`s against a running backend (mock provider).

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};

use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_db_pool, get_json_status, get_parsed, post_json_status,
    Forest, ForestGrow, TreeSpec,
};

/// POST a JSON body and parse the response; returns (status, parsed).
async fn post_parsed(client: &Client, url: &str, body: &Value) -> (StatusCode, Value) {
    let (status, text) = post_json_status(client, url, body).await;
    let value: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("response body is valid JSON: {text}"));
    (status, value)
}

/// Record one Q&A; returns the server-assigned question id.
async fn record_question(client: &Client, base_url: &str, question: &str, answer: &str) -> String {
    let (status, rec) = post_parsed(
        client,
        &format!("{base_url}/calibration/questions"),
        &json!({ "question": question, "answer": answer }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {rec}");
    rec["id"].as_str().expect("the record response carries an id string").to_string()
}

/// `GET /calibration/questions` — the full global list (may carry
/// pre-existing rows; callers locate their own rows by id).
async fn list_questions(client: &Client, base_url: &str) -> Vec<Value> {
    let (status, list) = get_parsed(client, &format!("{base_url}/calibration/questions")).await;
    assert_eq!(status, StatusCode::OK, "body: {list}");
    list.as_array().expect("the list is an array").clone()
}

/// Find a row by id in a question list.
fn find_row<'a>(list: &'a [Value], id: &str) -> Option<&'a Value> {
    list.iter().find(|q| q["id"] == json!(id))
}

/// Render a question list as a JSON string for panic messages.
fn render(list: &[Value]) -> String {
    serde_json::to_string(list).unwrap_or_else(|_| "<unserializable>".to_string())
}

/// Explicitly delete a calibration row (direct SQL — the public DELETE
/// endpoint lands in plan 0048 increment 2). The job-delete cascade is gone
/// (plan 0048 D1/D4), so tests must not leave orphan rows behind.
async fn delete_calibration_row(q_id: &str) {
    let pool = get_db_pool().await;
    sqlx::query!("DELETE FROM calibration_questions WHERE id = ?", q_id)
        .execute(&pool)
        .await
        .expect("deleting the test calibration row succeeds");
}

/// `GET /user-background` (the `default` key) — returns the raw content.
/// Read-only: never called with a write.
async fn get_default_background(client: &Client, base_url: &str) -> String {
    let (status, text) = get_json_status(client, &format!("{base_url}/user-background")).await;
    assert_eq!(status, StatusCode::OK, "body: {text}");
    let value: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("response body is valid JSON: {text}"));
    value["content"].as_str().expect("the background response carries a content string").to_string()
}

/// 1. Record → GET round-trip (global list), then job DELETE no longer
///    cascade-removes the row (plan 0048 D4 durability).
#[tokio::test]
async fn calibration_record_get_roundtrip() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let app_id = uuid::Uuid::new_v4().to_string();

    // grow() creates the job (RAII-registered) and a linked conversation.
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Calibration Roundtrip")
                .application_id(app_id.clone())
                .root_user("hello")
                .root_assy("mock: hello"),
        )
        .await;

    let q_id = record_question(&client, &base_url, "What is your target salary?", "150k").await;

    // The global GET returns the recorded row (located by id — the list is
    // global and may carry pre-existing rows).
    let list = list_questions(&client, &base_url).await;
    let row = find_row(&list, &q_id)
        .unwrap_or_else(|| panic!("the recorded row is present in the global list: {}", render(&list)));
    assert_eq!(row["id"], json!(q_id), "the recorded id round-trips: {row}");
    assert_eq!(row["question"], json!("What is your target salary?"), "the question round-trips: {row}");
    assert_eq!(row["answer"], json!("150k"), "the answer round-trips: {row}");
    assert!(row["created_at"].is_string(), "created_at is present and a string: {row}");
    assert!(row.get("application_id").is_none(), "the de-scoped row carries no application_id: {row}");

    // DELETE the job — the FK cascade is gone (plan 0048 D1/D4): the row
    // SURVIVES (calibration is about the user, not the thread).
    let (status, del_text) =
        delete_json_status(&client, &format!("{base_url}/applications/{app_id}"), &json!({})).await;
    assert_eq!(status, StatusCode::OK, "body: {del_text}");

    // The row still exists after the job delete.
    let list2 = list_questions(&client, &base_url).await;
    assert!(
        find_row(&list2, &q_id).is_some(),
        "the question SURVIVES its job delete (the cascade is gone): {}",
        render(&list2)
    );

    // Explicit cleanup: the cascade no longer removes the row (and the
    // public DELETE endpoint lands in increment 2) — delete it directly.
    delete_calibration_row(&q_id).await;

    let _ = forest; // alive until here: its Drop cleans up the conversation
                    // (the app delete above already removed the job and its link rows).
}

/// 2. The global list is pinned to insertion order (`created_at ASC,
///    rowid ASC`) — rows recorded in this order come back in that order.
#[tokio::test]
async fn calibration_ordering() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let app_a = uuid::Uuid::new_v4().to_string();
    let app_b = uuid::Uuid::new_v4().to_string();

    let forest = Forest::fresh()
        .await
        .grow(TreeSpec::new("Order A").application_id(app_a.clone()).root_user("a").root_assy("mock: a"))
        .await
        .grow(TreeSpec::new("Order B").application_id(app_b.clone()).root_user("b").root_assy("mock: b"))
        .await;

    // Three questions, recorded in this order (two jobs mirror the
    // pre-descope shape; the ordering is on the global list).
    let a1 = record_question(&client, &base_url, "A q1", "A a1").await;
    let a2 = record_question(&client, &base_url, "A q2", "A a2").await;
    let b1 = record_question(&client, &base_url, "B q1", "B a1").await;

    // The global list carries the three rows in insertion order (their
    // relative order — pre-existing rows are not ours to assert).
    let list = list_questions(&client, &base_url).await;
    let pos = |id: &str| {
        list.iter()
            .position(|q| q["id"] == json!(id))
            .unwrap_or_else(|| panic!("recorded row {id} is present in the global list: {}", render(&list)))
    };
    assert!(
        pos(&a1) < pos(&a2) && pos(&a2) < pos(&b1),
        "insertion order pinned (a1 before a2 before b1): {}",
        render(&list)
    );

    // DELETE both jobs — their questions survive (D4); clean the rows up
    // explicitly (the cascade is gone).
    for app in [&app_a, &app_b] {
        let (status, text) = delete_json_status(&client, &format!("{base_url}/applications/{app}"), &json!({})).await;
        assert_eq!(status, StatusCode::OK, "body: {text}");
    }
    for q in [&a1, &a2, &b1] {
        delete_calibration_row(q).await;
    }

    let _ = forest; // alive until here: its Drop cleans up the conversations
                    // (the app deletes above already removed the jobs and their link rows).
}

/// 3. Suggest (mock) returns a non-empty array and does NOT persist.
#[tokio::test]
async fn calibration_suggest_not_persisted() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let app_id = uuid::Uuid::new_v4().to_string();

    let forest = Forest::fresh()
        .await
        .grow(TreeSpec::new("Calibration Suggest").application_id(app_id.clone()).root_user("hi").root_assy("mock: hi"))
        .await;

    // Snapshot the global list BEFORE the suggest call (the list is global
    // and may carry pre-existing rows — only the diff matters).
    let before: Vec<String> = list_questions(&client, &base_url)
        .await
        .iter()
        .map(|q| q["id"].as_str().expect("each row carries an id").to_string())
        .collect();

    let (status, sug) = post_parsed(
        &client,
        &format!("{base_url}/calibration/suggest"),
        &json!({ "application_id": app_id, "model_id": "test-model" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {sug}");
    let suggestions = sug["suggestions"].as_array().expect("the suggest response carries a suggestions array");
    assert!(!suggestions.is_empty(), "suggestions is non-empty: {sug}");
    for s in suggestions {
        let t = s.as_str().expect("each suggestion is a string");
        assert!(!t.is_empty(), "no empty suggestion lines: {sug}");
    }

    // NOT persisted: the global list is unchanged after the suggest call.
    let after: Vec<String> = list_questions(&client, &base_url)
        .await
        .iter()
        .map(|q| q["id"].as_str().expect("each row carries an id").to_string())
        .collect();
    assert_eq!(before, after, "suggest must not persist any question (the global list is unchanged)");

    // DELETE the job (no questions were created, but the job must still go).
    let (status, text) = delete_json_status(&client, &format!("{base_url}/applications/{app_id}"), &json!({})).await;
    assert_eq!(status, StatusCode::OK, "body: {text}");

    let _ = forest; // alive until here: its Drop cleans up the conversation
                    // (the app delete above already removed the job and its link rows).
}

/// 4. Derive (mock) returns a non-empty draft and does NOT write the
///    `default` user background (byte-identical before and after).
#[tokio::test]
async fn calibration_derive_does_not_write_background() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let app_id = uuid::Uuid::new_v4().to_string();

    let forest = Forest::fresh()
        .await
        .grow(TreeSpec::new("Calibration Derive").application_id(app_id.clone()).root_user("d").root_assy("mock: d"))
        .await;

    // Record an answer so the derive has something to read.
    let q_id =
        record_question(&client, &base_url, "What do you enjoy most about your work?", "Designing systems").await;

    // Capture the `default` background BEFORE the derive (read-only).
    let before = get_default_background(&client, &base_url).await;

    let (status, drv) =
        post_parsed(&client, &format!("{base_url}/calibration/derive"), &json!({ "model_id": "test-model" })).await;
    assert_eq!(status, StatusCode::OK, "body: {drv}");
    let draft = drv["draft"].as_str().expect("the derive response carries a draft string").to_string();
    assert!(!draft.is_empty(), "the draft is non-empty: {drv}");

    // The `default` background is byte-identical after the derive (no
    // auto-save — the sign-off boundary).
    let after = get_default_background(&client, &base_url).await;
    assert_eq!(
        before, after,
        "derive must NOT write user_background (the default key must be \
         byte-identical before and after)"
    );

    // DELETE the job — the cascade is gone (plan 0048 D1/D4): the recorded
    // answer SURVIVES.
    let (status, text) = delete_json_status(&client, &format!("{base_url}/applications/{app_id}"), &json!({})).await;
    assert_eq!(status, StatusCode::OK, "body: {text}");

    // The row still exists after the job delete (D4 durability).
    let list = list_questions(&client, &base_url).await;
    assert!(
        find_row(&list, &q_id).is_some(),
        "the recorded answer SURVIVES its job delete (the cascade is gone): {}",
        render(&list)
    );

    // Explicit cleanup: the cascade no longer removes the row (and the
    // public DELETE endpoint lands in increment 2) — delete it directly.
    delete_calibration_row(&q_id).await;

    let _ = forest; // alive until here: its Drop cleans up the conversation
                    // (the app delete above already removed the job and its link rows).
}

/// 5. A missing `model_id` 400s and names `model_id` on both suggest and
///    derive — checked before any job lookup, so no job needs to exist.
#[tokio::test]
async fn calibration_missing_model_id_400s() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // Suggest without model_id → 400 naming model_id.
    let (status, sug) = post_parsed(&client, &format!("{base_url}/calibration/suggest"), &json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {sug}");
    let err = sug["error"].as_str().expect("the 400 carries an error string");
    assert!(err.contains("model_id"), "the 400 must name model_id: {err}");

    // Derive without model_id → 400 naming model_id.
    let (status, drv) = post_parsed(&client, &format!("{base_url}/calibration/derive"), &json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {drv}");
    let err = drv["error"].as_str().expect("the 400 carries an error string");
    assert!(err.contains("model_id"), "the 400 must name model_id: {err}");
}
