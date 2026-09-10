//! `applications` CRUD (plan 0035, backend): the job (application) record is
//! the app's namesake, and plan 0035 adds the missing read/update/delete
//! surface over the existing `applications` table —
//!
//! - **CRUD flow** (test 1): grow a job-linked conversation (testkit creates
//!   the app via `INSERT OR IGNORE`) → `GET /applications` lists it →
//!   `GET /applications/:id` returns the full row → `PUT` sets only the
//!   provided field (partial-update semantics: absent fields unchanged) →
//!   `DELETE` cascades the one linked conversation;
//! - **missing id 404s raw** (test 2): get/put/delete on a nonexistent id all
//!   404 and name the missing id in the body (no-obfuscation);
//! - **cascade** (test 3): deleting a job removes its linked conversation
//!   (the `conversations.application_id` FK is `ON DELETE CASCADE`) and the
//!   response reports the cascade count;
//! - **fork inherits the link** (test 4): forking a job-linked conversation
//!   keeps the fork job-linked — the assertion that is RED before the
//!   `forking.rs` fix and GREEN after.
//!
//! Four `#[tokio::test]`s against a running backend (mock provider). Tests 1,
//! 3, and 4 use `Forest` for RAII cleanup (each uses a fresh app UUID, so the
//! test's own `DELETE` makes the Drop cleanup a no-op); test 2 needs no tree.

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};

use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_json_status, put_json_status,
    Forest, ForestGrow, TreeSpec,
};

/// GET a URL and parse the body; returns (status, parsed).
async fn get_parsed(client: &Client, url: &str) -> (StatusCode, Value) {
    let (status, text) = get_json_status(client, url).await;
    let value: Value =
        serde_json::from_str(&text).expect(&format!("response body is valid JSON: {text}"));
    (status, value)
}

/// 1. Full CRUD flow: create (via grow) → list → get → partial put → get →
///    delete (cascades) → get 404s.
#[tokio::test]
async fn applications_crud_flow() {
    let client = Client::new();
    let base_url = get_backend_url();
    let app_id = uuid::Uuid::new_v4().to_string();

    // grow() creates the app (company "TestApp-CRUD App") and a conversation
    // linked to it, both registered for RAII cleanup.
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("CRUD App")
                .application_id(app_id.clone())
                .root_user("hello")
                .root_assy("mock: hello"),
        )
        .await;

    // (1) The list shows the job.
    let (status, list) = get_parsed(&client, &format!("{base_url}/applications")).await;
    assert_eq!(status, StatusCode::OK, "body: {list}");
    let arr = list.as_array().expect("the list is an array");
    assert!(
        arr.iter().any(|item| item["id"] == json!(app_id)),
        "the created job must be in the list: {list}"
    );

    // (2) Get returns the full row.
    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(row["id"], json!(app_id));
    assert_eq!(row["company"], json!("TestApp-CRUD App"));

    // (3) Partial PUT: provide only `score`. It must be set; the absent
    //     `company` and `job_title` must be unchanged.
    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({ "score": 85 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {put_text}");
    let put_val: Value = serde_json::from_str(&put_text).expect("PUT body is JSON");
    assert_eq!(put_val["fields_updated"], json!(1));

    let (status, row2) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row2}");
    assert_eq!(row2["score"], json!(85), "the provided field is set");
    assert_eq!(
        row2["company"],
        json!("TestApp-CRUD App"),
        "an absent field is unchanged"
    );
    assert_eq!(row2["job_title"], Value::Null, "an absent field stays null");

    // (4) DELETE cascades the one linked conversation.
    let (status, del_text) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {del_text}");
    let del_val: Value = serde_json::from_str(&del_text).expect("DELETE body is JSON");
    assert_eq!(del_val["status"], json!("deleted"));
    assert_eq!(del_val["conversations_removed"], json!(1));

    // (5) The row is gone.
    let (status, _) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let _ = forest; // alive until here: its Drop cleanup is a no-op now.
}

/// 2. A missing id 404s raw on every mutating/reading verb, naming the id.
#[tokio::test]
async fn applications_missing_id_404s_raw() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let missing = uuid::Uuid::new_v4().to_string();
    let url = format!("{base_url}/applications/{missing}");

    // GET
    let (status, text) = get_json_status(&client, &url).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "body: {text}");
    assert!(text.contains(&missing), "the 404 must name the missing id: {text}");

    // PUT
    let (status, text) = put_json_status(&client, &url, &json!({ "score": 1 })).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "body: {text}");
    assert!(text.contains(&missing), "the 404 must name the missing id: {text}");

    // DELETE
    let (status, text) = delete_json_status(&client, &url, &json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "body: {text}");
    assert!(text.contains(&missing), "the 404 must name the missing id: {text}");
}

/// 3. Deleting a job removes its linked conversation (FK cascade) and reports
///    the cascade count.
#[tokio::test]
async fn applications_delete_cascades_conversations() {
    let client = Client::new();
    let base_url = get_backend_url();
    let app_id = uuid::Uuid::new_v4().to_string();

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Cascade App")
                .application_id(app_id.clone())
                .root_user("hi")
                .root_assy("mock: hi"),
        )
        .await;

    let conv_id = forest.first_conv_id();

    // The conversation exists before the delete.
    let (status, _) = get_json_status(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    assert_eq!(status, StatusCode::OK, "the conversation must exist before the delete");

    // Delete the job: the FK cascade removes its conversation.
    let (status, text) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {text}");
    let val: Value = serde_json::from_str(&text).expect("DELETE body is JSON");
    assert_eq!(val["conversations_removed"], json!(1));

    // The conversation is gone now. NOTE: the pre-existing get_conversation
    // handler maps a missing row to ValidationError — 400 "Conversation not
    // found: {id}" (conversations.rs), not 404. That status code is the
    // endpoint's existing contract, out of scope for plan 0035; what the test
    // pins is that the row no longer exists (a live row would 200).
    let (status, text) = get_json_status(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "the conversation must be cascade-removed (missing row -> 400 'Conversation not found'): {text}"
    );
    assert!(text.contains("Conversation not found"), "body: {text}");

    let _ = forest; // alive until here: its Drop cleanup is a no-op now.
}

/// 4. Fork inherits the job link: forking a job-linked conversation yields a
///    fork that still carries the same `application_id`. This is the assertion
///    that is RED before the `forking.rs` fix (fork hard-coded `None`) and
///    GREEN after (fork copies the parent's `application_id`).
#[tokio::test]
async fn fork_inherits_application_link() {
    let client = Client::new();
    let base_url = get_backend_url();
    let app_id = uuid::Uuid::new_v4().to_string();

    // A job-linked conversation with a root chat pair; fork at the root
    // assistant (on the viewed path).
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Fork Link App")
                .application_id(app_id.clone())
                .root_user("hello")
                .root_assy("mock: hello")
                .fork("$root_assistant", "Forked Job Link"),
        )
        .await;

    // The source conversation is job-linked (sanity).
    let src_id = forest.first_conv_id();
    let (status, src) = get_parsed(&client, &format!("{base_url}/conversations/{src_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {src}");
    assert_eq!(src["application_id"], json!(app_id));

    // The fork carries the SAME application_id (the fix under test).
    let fork_id = forest
        .name_to_id
        .get("Forked Job Link")
        .expect("the forked conversation is registered under its name");
    let (status, forked) = get_parsed(&client, &format!("{base_url}/conversations/{fork_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {forked}");
    assert_eq!(
        forked["application_id"],
        json!(app_id),
        "the fork must inherit the parent's application_id (not drop it): {forked}"
    );

    let _ = forest; // alive until here for RAII cleanup.
}
