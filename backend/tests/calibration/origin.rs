//! Origin-conversation provenance (plan 0107): the record-on-answer path
//! stamps `origin_conversation_id` with the endpoint's conversation id
//! (system-stamped, model-free); the manual record path leaves it NULL (the
//! form is conversation-less — NULL is a real value, not an omission);
//! conversation delete kills the link, never the row (ON DELETE SET NULL);
//! the global GET carries the field; the stale-list race (list fetched,
//! conversation deleted, link clicked) surfaces an error (the backend's
//! GET /conversations/:id maps a missing row to a 400 `Conversation not
//! found: <id>` ValidationError) — the contract the frontend's origin-pill
//! click relies on (appendError on any non-OK, no silent fallback).
use crate::testkit::asserts;
use crate::testkit::{
    delete_json_status, delete_row, find_row, get_db_pool, get_json_status, list_questions, record_answer,
    record_question, render,
};

use super::*;

/// 1. The record-on-answer path (chat → continue with answer) stamps the
///    row's `origin_conversation_id` with the conversation the answer was
///    recorded from, and `GET /calibration/questions` carries the field with
///    the full row shape (exactly the seven fields — no legacy
///    `application_id`).
#[tokio::test]
async fn origin_stamped_on_record_on_answer() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;

    const ANSWER: &str = "origin-stamp-answer";
    let (row_id, _r_content, conv_id, _guard) = record_answer(&client, &base_url, &pool, ANSWER).await;

    let list = list_questions(&client, &base_url).await;
    let row = find_row(&list, &row_id)
        .unwrap_or_else(|| panic!("the recorded row is present in the global list: {}", render(&list)));
    assert_eq!(
        row["origin_conversation_id"],
        json!(conv_id),
        "the row's origin is the conversation the answer was recorded from (the backend stamps it — the model never fills it): {row}"
    );
    // The GET shape: exactly the seven fields, one each.
    let keys: Vec<&str> =
        row.as_object().expect("the row is a JSON object: {row}").keys().map(|s| s.as_str()).collect();
    let mut sorted = keys.clone();
    sorted.sort_unstable();
    assert_eq!(
        sorted,
        vec!["answer", "background_included", "created_at", "created_by", "id", "origin_conversation_id", "question"],
        "the row carries exactly the seven GET fields (no legacy application_id): {row}"
    );

    delete_row(&client, &base_url, &row_id).await;
}

/// 2. The manual record path (POST /calibration/questions — the questions
///    subpage form, conversation-less) leaves `origin_conversation_id` NULL:
///    a real value, not an omission (no default may fill it).
#[tokio::test]
async fn origin_null_on_manual_record() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const QUESTION: &str = "origin manual record question";
    const ANSWER: &str = "origin manual record answer";
    let q_id = record_question(&client, &base_url, QUESTION, ANSWER).await;

    let list = list_questions(&client, &base_url).await;
    let row = find_row(&list, &q_id)
        .unwrap_or_else(|| panic!("the recorded row is present in the global list: {}", render(&list)));
    assert!(
        row["origin_conversation_id"].is_null(),
        "the manual add has no origin conversation — NULL is the real value (the form is conversation-less): {row}"
    );

    delete_row(&client, &base_url, &q_id).await;
}

/// 3. Deleting the origin conversation kills the LINK, never the ROW
///    (ON DELETE SET NULL — 0048 D4 durability: knowledge about the user
///    outlives the thread; the provenance annotation dies with the thread).
#[tokio::test]
async fn origin_deleted_conversation_sets_null_preserves_row() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;

    const ANSWER: &str = "origin delete-set-null-answer";
    let (row_id, _r_content, conv_id, _guard) = record_answer(&client, &base_url, &pool, ANSWER).await;

    // Sanity: the link is live before the delete.
    let list = list_questions(&client, &base_url).await;
    let row = find_row(&list, &row_id)
        .unwrap_or_else(|| panic!("the recorded row is present in the global list: {}", render(&list)));
    assert_eq!(row["origin_conversation_id"], json!(conv_id), "the link is live pre-delete: {row}");

    // DELETE the origin conversation via the public endpoint (the run is
    // paused, not generating — no 409).
    let (status, text) = delete_json_status(&client, &format!("{base_url}/conversations/{conv_id}"), &json!({})).await;
    asserts::status(status, StatusCode::OK);
    let _ = text;

    // The row SURVIVES and the link is NULLed.
    let list2 = list_questions(&client, &base_url).await;
    let row = find_row(&list2, &row_id).unwrap_or_else(|| {
        panic!(
            "the row SURVIVES its origin conversation's delete (the FK kills the link, never the row): {}",
            render(&list2)
        )
    });
    assert!(
        row["origin_conversation_id"].is_null(),
        "the link is NULLed by the conversation delete (ON DELETE SET NULL): {row}"
    );

    // The conversation is already gone — the guard's delete is a no-op (and
    // its /stop a 404, ignored). Clean the surviving row up.
    delete_row(&client, &base_url, &row_id).await;
}

/// 4. The stale-list race: the list is fetched while the origin exists (the
///    row shows the origin id), the conversation is then deleted, and the
///    origin-pill click resolves — GET /conversations/:id on the deleted
///    conversation is a 400 `Conversation not found: <id>` ValidationError
///    (the backend's get_conversation maps a missing row to ValidationError,
///    not NotFound). That error is the path the frontend surfaces
///    (appendError in syncConversation on any non-OK — no silent fallback),
///    not a broken state.
#[tokio::test]
async fn origin_stale_list_surfaces_error_path() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;

    const ANSWER: &str = "origin stale-list-race-answer";
    let (row_id, _r_content, conv_id, _guard) = record_answer(&client, &base_url, &pool, ANSWER).await;

    // The stale list: fetched while the origin still exists.
    let stale = list_questions(&client, &base_url).await;
    let stale_row = find_row(&stale, &row_id)
        .unwrap_or_else(|| panic!("the recorded row is present in the global list: {}", render(&stale)));
    assert_eq!(
        stale_row["origin_conversation_id"],
        json!(conv_id),
        "the fetched list shows the live origin id: {stale_row}"
    );

    // The conversation is deleted — the fetched list above is now stale.
    let (status, text) = delete_json_status(&client, &format!("{base_url}/conversations/{conv_id}"), &json!({})).await;
    asserts::status(status, StatusCode::OK);
    let _ = text;

    // The link click: GET /conversations/:id on the deleted conversation is
    // the 400 `Conversation not found: <id>` ValidationError (the backend's
    // get_conversation maps a missing row to ValidationError, not
    // NotFound). The frontend's syncConversation surfaces any non-OK via
    // appendError — that error is the contract; never a silent fallback.
    let (status, body) = get_json_status(&client, &format!("{base_url}/conversations/{conv_id}")).await;

    // Clean up the surviving row BEFORE asserting: a failed assertion must
    // never leave this row behind (the suite's integrity check diffs the
    // table against its pre-suite snapshot).
    delete_row(&client, &base_url, &row_id).await;

    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "the stale origin link resolves to the error path, not a broken state: {body}"
    );
    assert!(
        body.contains(&format!("Conversation not found: {conv_id}")),
        "the error names the missing conversation (raw detail, no obfuscation): {body}"
    );
}
