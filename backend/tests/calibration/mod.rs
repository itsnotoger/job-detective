//! Calibration Q&A (plan 0036, backend): the record/suggest/derive loop over
//! the new `calibration_questions` table —
//!
//! - **round-trip** (test 1): record a Q&A tied to a job → `GET /calibration/
//!   questions?application_id=` returns it with the recorded fields; deleting
//!   the job cascade-removes it (FK `ON DELETE CASCADE`);
//! - **filter + ordering** (test 2): two fresh jobs each with their own
//!   recorded Q&A — each `?application_id=` filter returns ONLY that job's
//!   rows, and the rows come back in insertion order (`created_at ASC,
//!   rowid ASC` — pinned here by matching the server-returned ids);
//! - **suggest** (test 3): `POST /calibration/suggest` (mock) returns a
//!   non-empty `suggestions` array and does NOT persist anything (a scoped
//!   `GET` afterwards is still empty);
//! - **derive** (test 4): `POST /calibration/derive` (mock) returns a
//!   non-empty `draft` and does NOT write `user_background` — `GET
//!   /user-background` (the `default` key) is byte-identical before and
//!   after;
//! - **model_id contract** (test 5): a missing `model_id` 400s and names
//!   `model_id` on both `suggest` and `derive` (checked before any job
//!   lookup, so no job needs to exist).
//!
//! Test hygiene (HARD): every recorded question is tied to a job THIS test
//! creates (fresh UUID via the testkit `grow` pattern), and each test ends
//! with `DELETE /applications/{id}` so the FK cascade removes the questions —
//! the DB is left clean. We deliberately do NOT exercise the global
//! (`application_id` NULL) path: there is no DELETE endpoint for questions in
//! this plan, so a global row would leak. No test ever writes the real user
//! background (the `default` key is the user's own data) — test 4 is a
//! read-only assertion only.
//!
//! Five `#[tokio::test]`s against a running backend (mock provider).

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};

use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_json_status, post_json_status,
    Forest, ForestGrow, TreeSpec,
};

/// GET a URL and parse the body; returns (status, parsed).
async fn get_parsed(client: &Client, url: &str) -> (StatusCode, Value) {
    let (status, text) = get_json_status(client, url).await;
    let value: Value =
        serde_json::from_str(&text).expect(&format!("response body is valid JSON: {text}"));
    (status, value)
}

/// POST a JSON body and parse the response; returns (status, parsed).
async fn post_parsed(client: &Client, url: &str, body: &Value) -> (StatusCode, Value) {
    let (status, text) = post_json_status(client, url, body).await;
    let value: Value =
        serde_json::from_str(&text).expect(&format!("response body is valid JSON: {text}"));
    (status, value)
}

/// Record one Q&A tied to `app_id`; returns the server-assigned question id.
async fn record_question(
    client: &Client,
    base_url: &str,
    app_id: &str,
    question: &str,
    answer: &str,
) -> String {
    let (status, rec) = post_parsed(
        client,
        &format!("{base_url}/calibration/questions"),
        &json!({ "application_id": app_id, "question": question, "answer": answer }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {rec}");
    rec["id"]
        .as_str()
        .expect("the record response carries an id string")
        .to_string()
}

/// `GET /user-background` (the `default` key) — returns the raw content.
/// Read-only: never called with a write.
async fn get_default_background(client: &Client, base_url: &str) -> String {
    let (status, text) = get_json_status(client, &format!("{base_url}/user-background")).await;
    assert_eq!(status, StatusCode::OK, "body: {text}");
    let value: Value =
        serde_json::from_str(&text).expect(&format!("response body is valid JSON: {text}"));
    value["content"]
        .as_str()
        .expect("the background response carries a content string")
        .to_string()
}

/// 1. Record → GET round-trip (app-scoped), then DELETE cascade-removes.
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

    let q_id = record_question(
        &client,
        &base_url,
        &app_id,
        "What is your target salary?",
        "150k",
    )
    .await;

    // The scoped GET returns exactly the recorded row.
    let (status, list) = get_parsed(
        &client,
        &format!("{base_url}/calibration/questions?application_id={app_id}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {list}");
    let arr = list.as_array().expect("the list is an array");
    assert_eq!(arr.len(), 1, "exactly one recorded question for the job: {list}");
    assert_eq!(arr[0]["id"], json!(q_id), "the recorded id round-trips: {list}");
    assert_eq!(arr[0]["application_id"], json!(app_id), "the job link round-trips: {list}");
    assert_eq!(
        arr[0]["question"],
        json!("What is your target salary?"),
        "the question round-trips: {list}"
    );
    assert_eq!(arr[0]["answer"], json!("150k"), "the answer round-trips: {list}");
    assert!(
        arr[0]["created_at"].is_string(),
        "created_at is present and a string: {list}"
    );

    // DELETE the job → the FK cascade removes its recorded question.
    let (status, del_text) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {del_text}");

    // The scoped GET is now empty (the row was cascade-removed).
    let (status, list2) = get_parsed(
        &client,
        &format!("{base_url}/calibration/questions?application_id={app_id}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {list2}");
    assert!(
        list2.as_array().map(|a| a.is_empty()).unwrap_or(false),
        "the question was cascade-removed with its job: {list2}"
    );

    let _ = forest; // alive until here: its Drop cleanup is a no-op now.
}

/// 2. `?application_id=` filters to one job's rows and pins insertion order.
#[tokio::test]
async fn calibration_filter_and_ordering() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let app_a = uuid::Uuid::new_v4().to_string();
    let app_b = uuid::Uuid::new_v4().to_string();

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Filter A")
                .application_id(app_a.clone())
                .root_user("a")
                .root_assy("mock: a"),
        )
        .await
        .grow(
            TreeSpec::new("Filter B")
                .application_id(app_b.clone())
                .root_user("b")
                .root_assy("mock: b"),
        )
        .await;

    // Two questions for A (in this order) and one for B.
    let a1 = record_question(&client, &base_url, &app_a, "A q1", "A a1").await;
    let a2 = record_question(&client, &base_url, &app_a, "A q2", "A a2").await;
    let _b1 = record_question(&client, &base_url, &app_b, "B q1", "B a1").await;

    // A's filter returns only A's two rows, in insertion order (pinned).
    let (status, la) = get_parsed(&client, &format!("{base_url}/calibration/questions?application_id={app_a}")).await;
    assert_eq!(status, StatusCode::OK, "body: {la}");
    let arr_a = la.as_array().expect("A's list is an array");
    assert_eq!(arr_a.len(), 2, "A's filter returns exactly A's two rows: {la}");
    assert_eq!(arr_a[0]["id"], json!(a1), "insertion order pinned (first): {la}");
    assert_eq!(arr_a[1]["id"], json!(a2), "insertion order pinned (second): {la}");
    assert!(
        !arr_a.iter().any(|q| q["application_id"] == json!(app_b)),
        "no B rows leak into A's filter: {la}"
    );

    // B's filter returns only B's one row.
    let (status, lb) = get_parsed(&client, &format!("{base_url}/calibration/questions?application_id={app_b}")).await;
    assert_eq!(status, StatusCode::OK, "body: {lb}");
    let arr_b = lb.as_array().expect("B's list is an array");
    assert_eq!(arr_b.len(), 1, "B's filter returns exactly B's one row: {lb}");
    assert_eq!(arr_b[0]["application_id"], json!(app_b), "B's row carries B's link: {lb}");
    assert!(
        !arr_b.iter().any(|q| q["application_id"] == json!(app_a)),
        "no A rows leak into B's filter: {lb}"
    );

    // DELETE both jobs → their questions are cascade-removed.
    for app in [&app_a, &app_b] {
        let (status, text) = delete_json_status(
            &client,
            &format!("{base_url}/applications/{app}"),
            &json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body: {text}");
    }

    let _ = forest; // alive until here: its Drop cleanup is a no-op now.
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
        .grow(
            TreeSpec::new("Calibration Suggest")
                .application_id(app_id.clone())
                .root_user("hi")
                .root_assy("mock: hi"),
        )
        .await;

    let (status, sug) = post_parsed(
        &client,
        &format!("{base_url}/calibration/suggest"),
        &json!({ "application_id": app_id, "model_id": "test-model" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {sug}");
    let suggestions = sug["suggestions"]
        .as_array()
        .expect("the suggest response carries a suggestions array");
    assert!(!suggestions.is_empty(), "suggestions is non-empty: {sug}");
    for s in suggestions {
        let t = s.as_str().expect("each suggestion is a string");
        assert!(!t.is_empty(), "no empty suggestion lines: {sug}");
    }

    // NOT persisted: the scoped GET is still empty after the suggest call.
    let (status, list) = get_parsed(
        &client,
        &format!("{base_url}/calibration/questions?application_id={app_id}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {list}");
    assert!(
        list.as_array().map(|a| a.is_empty()).unwrap_or(false),
        "suggest must not persist any question: {list}"
    );

    // DELETE the job (no questions were created, but the job must still go).
    let (status, text) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {text}");

    let _ = forest; // alive until here: its Drop cleanup is a no-op now.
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
        .grow(
            TreeSpec::new("Calibration Derive")
                .application_id(app_id.clone())
                .root_user("d")
                .root_assy("mock: d"),
        )
        .await;

    // Record an answer so the derive has something to read.
    let _q_id = record_question(
        &client,
        &base_url,
        &app_id,
        "What do you enjoy most about your work?",
        "Designing systems",
    )
    .await;

    // Capture the `default` background BEFORE the derive (read-only).
    let before = get_default_background(&client, &base_url).await;

    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive"),
        &json!({ "application_id": app_id, "model_id": "test-model" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {drv}");
    let draft = drv["draft"]
        .as_str()
        .expect("the derive response carries a draft string")
        .to_string();
    assert!(!draft.is_empty(), "the draft is non-empty: {drv}");

    // The `default` background is byte-identical after the derive (no
    // auto-save — the sign-off boundary).
    let after = get_default_background(&client, &base_url).await;
    assert_eq!(
        before, after,
        "derive must NOT write user_background (the default key must be \
         byte-identical before and after)"
    );

    // DELETE the job → cascade-removes the recorded answer.
    let (status, text) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {text}");

    let _ = forest; // alive until here: its Drop cleanup is a no-op now.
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
