//! Dynamic job links (plan 0044, backend): the `conversation_applications`
//! m2m replaces the single `conversations.application_id` column. This module
//! grows incrementally — Inc 1 lands the bug-first RED test that pins the
//! at-birth validation the creation path is missing; Inc 3 adds the
//! link/unlink/list endpoints; Inc 4 adds the most-recently-active resolver.
//!
//! **Inc 1 — a nonexistent `application_id` at creation must 404 (RED):** the
//! `POST /` creation path (no `conversation_id`) captures
//! `payload.application_id` verbatim (`chat.rs`) and defers the `conversations`
//! INSERT to *after* the LLM call, so a nonexistent job id reaches the
//! `conversations.application_id` FK and 500s with a raw "FOREIGN KEY" body.
//! The test asserts the intended contract — a 404 naming the id, returned
//! before any work — so it is RED until Inc 2 adds the at-birth validation
//! (the `calibration.rs` pattern: reject an unknown `application_id` before
//! doing work).
//!
//! **Inc 3 — the link / unlink / list endpoints:**
//! - **link round-trips through both list endpoints** (test 2): a conversation
//!   grown with no link is linked to an application created via the public
//!   `POST /applications`; the conversation's jobs then shows the app's full
//!   row (matching id) and the job's conversations shows the conversation
//!   (matching id).
//! - **unlink removes links but destroys nothing** (test 3): unlinking empties
//!   both lists, yet the conversation still fetches 200 with its messages
//!   intact (unlink ≠ destroy).
//! - **unknown ids 404 and name the id** (test 4): link on an unknown
//!   conversation, link on an unknown application, and each GET list on an
//!   unknown id all 404, each body naming the offending id.
//! - **a duplicate link is a 400 naming BOTH ids** (test 5) — never a 500 on
//!   the unique constraint.
//! - **unlinking a pair that is not linked is a loud 404 naming BOTH ids**
//!   (test 6) — never a silent no-op.
//!
//! **Inc 4 — the most-recently-active resolver (D4):**
//! - **the resolver ranks by newest last message, not newest creation**
//!   (test 7): two linked conversations, the *older-created* one given the
//!   *newer* last-message timestamp via the testkit's DB seam (the public API
//!   can't set timestamps, and `CURRENT_TIMESTAMP` has second granularity) →
//!   the resolver returns the newer-last-message one, not the newer-created
//!   one.
//! - **a zero-message conversation ranks by its `created_at`** (test 8): a
//!   directly-seeded empty conversation (no public op produces one) with the
//!   newest `created_at` among the job's links wins — the ranking falls back
//!   to `conversations.created_at`.
//! - **an unlinked job is a legitimate 200-null; an unknown job is a 404**
//!   (test 9): `{"conversation_id": null}` for a known job with no links
//!   (D3), and a 404 naming the id for an unknown job.
//!
//! Every test leaves no rows behind: conversations are grown via [`Forest`]
//! (RAII cleanup), and applications created through the public endpoint are
//! deleted by the test's own `DELETE /applications/:id` (which cascades the
//! link row).

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};

use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_db_pool, get_json_status,
    post_json_status, Forest, ForestGrow, TreeSpec,
};

/// `POST /applications` with a minimal body (only `company` is required);
/// returns the new application's id. Mirrors what a frontend user would do —
/// the app row is then the test's responsibility to delete (the [`Forest`]
/// only cleans up the rows it grew).
async fn create_app(client: &Client, base_url: &str, company: &str) -> String {
    let (status, text) = post_json_status(
        client,
        &format!("{base_url}/applications"),
        &json!({ "company": company }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "app create must succeed: {text}");
    let val: Value = serde_json::from_str(&text).expect("app create body is JSON");
    val["id"]
        .as_str()
        .expect("app create returns an id")
        .to_string()
}

/// GET a URL and parse the body; returns `(status, parsed)`. A non-JSON body is
/// wrapped in a diagnostic object (never a parse panic) so a caller asserting
/// on `status` sees the real reason.
async fn get_parsed(client: &Client, url: &str) -> (StatusCode, Value) {
    let (status, text) = get_json_status(client, url).await;
    let value: Value = serde_json::from_str(&text).unwrap_or_else(|_| {
        json!({ "_raw_body": text, "_error": "response body is not valid JSON" })
    });
    (status, value)
}

/// A `POST /` that creates a new conversation (no `conversation_id`) and links
/// it to a NONEXISTENT application must 404 and name the id — the at-birth
/// validation the creation path is missing. RED today (500 with a raw
/// "FOREIGN KEY" body); GREEN once Inc 2 validates the id before the LLM call.
///
/// No tree / no cleanup: in the GREEN state the 404 is returned before any row
/// is written, and in the RED state the failed INSERT rolls the transaction
/// back — no rows persist in either state.
#[tokio::test]
async fn new_conversation_unknown_application_id_404s() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let missing_app_id = uuid::Uuid::new_v4().to_string();

    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/"),
        &json!({
            "message": "link probe",
            "model_id": "test-model",
            "application_id": missing_app_id,
        }),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "an unknown application_id at creation must 404 (not 500 on the FK): {text}"
    );
    assert!(
        text.contains(&missing_app_id),
        "the 404 must name the missing application id: {text}"
    );
}

/// Link a conversation to an application, then read it back through BOTH list
/// endpoints: the conversation's jobs shows the app's FULL row (matching id),
/// and the job's conversations shows the conversation (matching id).
#[tokio::test]
async fn link_round_trips_through_both_list_endpoints() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // A conversation grown with NO job link at birth.
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Link Round Trip")
                .root_user("hello")
                .root_assy("mock: hello"),
        )
        .await;
    let conv_id = forest.first_conv_id();

    // An application created the way a frontend user would (public endpoint).
    let app_id = create_app(&client, &base_url, "Round Trip Co").await;

    // Link it.
    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the link must succeed: {text}");
    let link_val: Value = serde_json::from_str(&text).expect("link body is JSON");
    assert_eq!(link_val["status"], json!("linked"));
    assert_eq!(link_val["conversation_id"], json!(conv_id));
    assert_eq!(link_val["application_id"], json!(app_id));

    // The conversation's jobs shows the app — a FULL row with the matching id.
    let (status, jobs) =
        get_parsed(&client, &format!("{base_url}/conversations/{conv_id}/applications")).await;
    assert_eq!(status, StatusCode::OK, "body: {jobs}");
    let job_arr = jobs.as_array().expect("the conversation's jobs is an array");
    let app_row = job_arr
        .iter()
        .find(|j| j["id"] == json!(app_id))
        .unwrap_or_else(|| panic!("the linked app must appear in the conversation's jobs: {jobs}"));
    assert_eq!(
        app_row["company"],
        json!("Round Trip Co"),
        "the entry must be the app's FULL row (not a stub): {jobs}"
    );

    // The job's conversations shows the conversation (matching id).
    let (status, convs) =
        get_parsed(&client, &format!("{base_url}/applications/{app_id}/conversations")).await;
    assert_eq!(status, StatusCode::OK, "body: {convs}");
    let conv_arr = convs.as_array().expect("the job's conversations is an array");
    assert!(
        conv_arr.iter().any(|c| c["id"] == json!(conv_id)),
        "the linked conversation must appear in the job's conversations: {convs}"
    );

    // Cleanup: delete the app (cascades the link row). The conversation is
    // cleaned by the forest.
    let (status, text) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "app cleanup must succeed: {text}");

    let _ = forest; // alive until here for RAII cleanup.
}

/// Unlinking empties BOTH lists, yet the conversation still fetches 200 with
/// its messages intact — unlink ≠ destroy.
#[tokio::test]
async fn unlink_removes_links_but_keeps_the_conversation() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Unlink Keeps Conv")
                .root_user("hi")
                .root_assy("mock: hi"),
        )
        .await;
    let conv_id = forest.first_conv_id();
    let app_id = create_app(&client, &base_url, "Unlink Co").await;

    // Link first (so there is something to unlink).
    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the link must succeed: {text}");

    // Unlink.
    let (status, text) = delete_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the unlink must succeed: {text}");
    let unlink_val: Value = serde_json::from_str(&text).expect("unlink body is JSON");
    assert_eq!(unlink_val["status"], json!("unlinked"));
    assert_eq!(unlink_val["conversation_id"], json!(conv_id));
    assert_eq!(unlink_val["application_id"], json!(app_id));

    // Both lists are now empty.
    let (status, jobs) =
        get_parsed(&client, &format!("{base_url}/conversations/{conv_id}/applications")).await;
    assert_eq!(status, StatusCode::OK, "body: {jobs}");
    assert!(
        jobs.as_array().expect("array").is_empty(),
        "the conversation's jobs must be empty after unlink: {jobs}"
    );
    let (status, convs) =
        get_parsed(&client, &format!("{base_url}/applications/{app_id}/conversations")).await;
    assert_eq!(status, StatusCode::OK, "body: {convs}");
    assert!(
        convs.as_array().expect("array").is_empty(),
        "the job's conversations must be empty after unlink: {convs}"
    );

    // The conversation SURVIVES the unlink with its messages intact.
    let (status, conv) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the conversation must survive the unlink: {conv}"
    );
    assert!(
        !conv["messages"].as_array().unwrap_or(&Vec::new()).is_empty(),
        "the conversation's messages must survive the unlink: {conv}"
    );

    // Cleanup.
    let (status, text) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "app cleanup must succeed: {text}");

    let _ = forest; // alive until here for RAII cleanup.
}

/// Unknown ids 404 and NAME the id, on every endpoint: link on an unknown
/// conversation, link on an unknown application, and each GET list on an
/// unknown id.
#[tokio::test]
async fn unknown_ids_404_naming_the_id() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let missing_conv = uuid::Uuid::new_v4().to_string();
    let missing_app = uuid::Uuid::new_v4().to_string();

    // (a) Link on an unknown conversation -> 404 naming the conversation.
    //     (The conversation is checked first, so the application is irrelevant
    //     here; a missing application is covered separately in (b).)
    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/conversations/{missing_conv}/applications/{missing_app}"),
        &json!({}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "link on an unknown conversation must 404: {text}"
    );
    assert!(
        text.contains(&missing_conv),
        "the 404 must name the unknown conversation id: {text}"
    );

    // (b) Link a KNOWN conversation to an unknown application -> 404 naming
    //     the application.
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Unknown App Link")
                .root_user("hi")
                .root_assy("mock: hi"),
        )
        .await;
    let conv_id = forest.first_conv_id();
    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/applications/{missing_app}"),
        &json!({}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "link on an unknown application must 404: {text}"
    );
    assert!(
        text.contains(&missing_app),
        "the 404 must name the unknown application id: {text}"
    );

    // (c) GET the conversation's jobs for an unknown conversation -> 404.
    let (status, text) =
        get_json_status(&client, &format!("{base_url}/conversations/{missing_conv}/applications"))
            .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "GET on an unknown conversation must 404: {text}"
    );
    assert!(
        text.contains(&missing_conv),
        "the 404 must name the unknown conversation id: {text}"
    );

    // (d) GET the job's conversations for an unknown application -> 404.
    let (status, text) =
        get_json_status(&client, &format!("{base_url}/applications/{missing_app}/conversations"))
            .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "GET on an unknown application must 404: {text}"
    );
    assert!(
        text.contains(&missing_app),
        "the 404 must name the unknown application id: {text}"
    );

    let _ = forest; // alive until here for RAII cleanup (no app was created).
}

/// Linking a pair that is ALREADY linked is a 400 naming BOTH ids — never a
/// 500 on the unique constraint.
#[tokio::test]
async fn duplicate_link_400_naming_both_ids() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Duplicate Link")
                .root_user("hi")
                .root_assy("mock: hi"),
        )
        .await;
    let conv_id = forest.first_conv_id();
    let app_id = create_app(&client, &base_url, "Duplicate Co").await;

    let link_url = format!("{base_url}/conversations/{conv_id}/applications/{app_id}");

    // First link succeeds.
    let (status, text) = post_json_status(&client, &link_url, &json!({})).await;
    assert_eq!(status, StatusCode::OK, "the first link must succeed: {text}");

    // Second link is a 400 naming BOTH ids.
    let (status, text) = post_json_status(&client, &link_url, &json!({})).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a duplicate link must 400 (not 500 on the unique constraint): {text}"
    );
    assert!(
        text.contains(&conv_id),
        "the 400 must name the conversation id: {text}"
    );
    assert!(
        text.contains(&app_id),
        "the 400 must name the application id: {text}"
    );

    // Cleanup.
    let (status, text) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "app cleanup must succeed: {text}");

    let _ = forest; // alive until here for RAII cleanup.
}

/// Unlinking a pair that is NOT linked is a loud 404 naming BOTH ids — never a
/// silent no-op. (Both ids name real, existing rows; only the link is absent.)
#[tokio::test]
async fn unlink_of_a_missing_link_404_naming_both_ids() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Missing Unlink")
                .root_user("hi")
                .root_assy("mock: hi"),
        )
        .await;
    let conv_id = forest.first_conv_id();
    let app_id = create_app(&client, &base_url, "Missing Unlink Co").await;

    // The pair is NOT linked. Unlinking must 404 naming BOTH ids.
    let (status, text) = delete_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "unlink of a missing link must 404 (not a silent no-op): {text}"
    );
    assert!(
        text.contains(&conv_id),
        "the 404 must name the conversation id: {text}"
    );
    assert!(
        text.contains(&app_id),
        "the 404 must name the application id: {text}"
    );

    // Cleanup.
    let (status, text) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "app cleanup must succeed: {text}");

    let _ = forest; // alive until here for RAII cleanup.
}

/// The resolver ranks by the **newest last message**, not by newest creation
/// (D4): two linked conversations, the *older-created* one given the *newer*
/// last-message timestamp via the testkit's DB seam (the public API can't set
/// timestamps, and `CURRENT_TIMESTAMP` has second granularity) → the resolver
/// returns the newer-last-message one, NOT the newer-created one.
#[tokio::test]
async fn resolver_ranks_by_newest_last_message_not_newest_creation() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // Two conversations on one forest (RAII cleans up both): the first grown
    // is the older-created one.
    let forest = Forest::fresh()
        .await
        .grow(TreeSpec::new("Resolver Older Created").root_user("old").root_assy("mock: old"))
        .await
        .grow(TreeSpec::new("Resolver Newer Created").root_user("new").root_assy("mock: new"))
        .await;
    let older = forest
        .name_to_id
        .get("Resolver Older Created")
        .cloned()
        .expect("the older-created conversation must have been grown");
    let newer = forest
        .name_to_id
        .get("Resolver Newer Created")
        .cloned()
        .expect("the newer-created conversation must have been grown");

    let app_id = create_app(&client, &base_url, "Resolver Rank Co").await;

    // Link BOTH to the job (the public link endpoint).
    for conv_id in [&older, &newer] {
        let (status, text) = post_json_status(
            &client,
            &format!("{base_url}/conversations/{conv_id}/applications/{app_id}"),
            &json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the link must succeed: {text}");
    }

    // Set the last-message timestamps DIRECTLY (the public API can't set
    // timestamps): the OLDER-created conversation gets the NEWER last message,
    // the newer-created one gets an older one.
    let pool = get_db_pool().await;
    sqlx::query!(
        "UPDATE conversation_messages SET created_at = ? WHERE conversation_id = ?",
        "2099-01-01 00:00:00",
        &older
    )
    .execute(&pool)
    .await
    .expect("set the older-created conversation's message timestamps");
    sqlx::query!(
        "UPDATE conversation_messages SET created_at = ? WHERE conversation_id = ?",
        "2020-01-01 00:00:00",
        &newer
    )
    .execute(&pool)
    .await
    .expect("set the newer-created conversation's message timestamps");

    // The resolver must return the OLDER-created conversation (the one with
    // the newer last message) — not the newer-created one.
    let (status, value) = get_parsed(
        &client,
        &format!("{base_url}/applications/{app_id}/conversations/most-recent"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {value}");
    assert_eq!(
        value["conversation_id"],
        json!(older),
        "the resolver must return the conversation with the NEWER last message \
         (the older-created one), not the newer-created one: {value}"
    );

    // Cleanup: delete the job (cascades both link rows). The forest cleans up
    // both conversations (and their messages).
    let (status, text) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "app cleanup must succeed: {text}");

    let _ = forest; // alive until here for RAII cleanup.
}

/// A zero-message conversation ranks by its own `created_at` (D4): seed an
/// empty conversation directly (no public op produces one — the creation path
/// always inserts a user node), linked to the job with the *newest*
/// `created_at` among the job's links → the resolver must return it (the
/// ranking falls back to `conversations.created_at`).
#[tokio::test]
async fn resolver_falls_back_to_created_at_for_an_empty_conversation() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // A normal (message-bearing) conversation linked to the job.
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Resolver Empty Fallback")
                .root_user("hi")
                .root_assy("mock: hi"),
        )
        .await;
    let conv_id = forest.first_conv_id();
    let app_id = create_app(&client, &base_url, "Empty Fallback Co").await;

    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the link must succeed: {text}");

    // Seed a zero-message conversation directly: its created_at is the NEWEST
    // among the job's links (the message-bearing conversation's last message
    // is "now"; 2099 beats it).
    let pool = get_db_pool().await;
    let empty_id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        "INSERT INTO conversations (id, title, created_at) VALUES (?, ?, ?)",
        &empty_id,
        "Resolver Empty Seed",
        "2099-01-01 00:00:00"
    )
    .execute(&pool)
    .await
    .expect("seed the empty conversation");

    // Link it the way a frontend user would (the public link endpoint).
    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/conversations/{empty_id}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the link must succeed: {text}");

    // The resolver must return the empty conversation — the ranking fell back
    // to conversations.created_at (it has no messages at all).
    let (status, value) = get_parsed(
        &client,
        &format!("{base_url}/applications/{app_id}/conversations/most-recent"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {value}");
    assert_eq!(
        value["conversation_id"],
        json!(empty_id),
        "a zero-message conversation with the newest created_at must win \
         (the ranking falls back to conversations.created_at): {value}"
    );

    // Cleanup: remove the seeded conversation's link row and its row (the
    // forest only cleans up rows it grew itself), then delete the job
    // (cascades the grown conversation's link row).
    sqlx::query!(
        "DELETE FROM conversation_applications WHERE conversation_id = ?",
        &empty_id
    )
    .execute(&pool)
    .await
    .expect("cleanup: remove the empty conversation's link row");
    sqlx::query!("DELETE FROM conversations WHERE id = ?", &empty_id)
        .execute(&pool)
        .await
        .expect("cleanup: remove the empty conversation");

    let (status, text) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "app cleanup must succeed: {text}");

    let _ = forest; // alive until here for RAII cleanup.
}

/// The resolver's two boundary results (D3): a KNOWN job with no links is a
/// legitimate 200 `{"conversation_id": null}` (0042's Chat action branches on
/// it to create a fresh linked conversation); an UNKNOWN job id is a 404
/// naming the id.
#[tokio::test]
async fn resolver_null_for_unlinked_job_and_404_for_unknown_job() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // (a) A known job with no links → 200 with conversation_id null.
    let app_id = create_app(&client, &base_url, "Unlinked Resolver Co").await;
    let (status, value) = get_parsed(
        &client,
        &format!("{base_url}/applications/{app_id}/conversations/most-recent"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a known unlinked job is a legitimate 200, not an error: {value}"
    );
    assert_eq!(
        value["conversation_id"],
        json!(null),
        "the body must be {{\"conversation_id\": null}}: {value}"
    );

    // Cleanup.
    let (status, text) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "app cleanup must succeed: {text}");

    // (b) An unknown job id → 404 naming the id.
    let missing_app = uuid::Uuid::new_v4().to_string();
    let (status, text) = get_json_status(
        &client,
        &format!("{base_url}/applications/{missing_app}/conversations/most-recent"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "an unknown application must 404: {text}"
    );
    assert!(
        text.contains(&missing_app),
        "the 404 must name the unknown application id: {text}"
    );
}
