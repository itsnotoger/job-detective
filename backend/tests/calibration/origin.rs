//! Origin provenance (plan 0107): the record-on-answer path stamps
//! `origin_conversation_id` with the endpoint's conversation id and
//! `origin_message_id` with the answered `tool_use` C-node (system-stamped,
//! model-free, stored for future deep-linking); the manual record path leaves
//! both NULL (the form is conversation- and message-less — NULL is a real
//! value, not an omission); conversation delete kills the conversation link,
//! message delete kills the message link — never the row (ON DELETE SET NULL
//! on both, the finer-grained link dying first); the global GET carries both
//! fields; the stale-list race (list fetched,
//! conversation deleted, link clicked) surfaces an error (the backend's
//! GET /conversations/:id maps a missing row to a 400 `Conversation not
//! found: <id>` ValidationError) — the contract the frontend's origin-pill
//! click relies on (appendError on any non-OK, no silent fallback).
use crate::testkit::asserts;
use crate::testkit::{
    delete_json_status, delete_row, find_row, get_db_pool, get_json_status, list_questions, record_answer,
    record_question, render, BranchCtx, Tree,
};

use super::*;

/// 1. The record-on-answer path (chat → continue with answer) stamps the
///    row's `origin_conversation_id` with the conversation the answer was
///    recorded from AND `origin_message_id` with the answered `tool_use`
///    C-node (the R's parent — system-stamped, model-free, stored for future
///    deep-linking), and `GET /calibration/questions` carries both fields
///    with the full row shape (exactly the eight fields — no legacy
///    `application_id`).
#[tokio::test]
async fn origin_stamped_on_record_on_answer() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;

    const ANSWER: &str = "origin-stamp-answer";
    let (row_id, _r_content, conv_id, _guard) = record_answer(&client, &base_url, &pool, ANSWER).await;

    // The origin message is the answered C-node — the R's parent (the run is
    // U → C1 → R1 → C2-pending; the recorded answer's R hangs off C1).
    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    let r_id = tree.sole_id("tool_result");
    let c_id = tree
        .messages
        .get(&r_id)
        .expect("the R node is present in the tree")
        .parent_message_id
        .clone()
        .expect("the R node's parent is the answered C-node");

    let list = list_questions(&client, &base_url).await;
    let row = find_row(&list, &row_id)
        .unwrap_or_else(|| panic!("the recorded row is present in the global list: {}", render(&list)));
    assert_eq!(
        row["origin_conversation_id"],
        json!(conv_id),
        "the row's origin is the conversation the answer was recorded from (the backend stamps it — the model never fills it): {row}"
    );
    assert_eq!(
        row["origin_message_id"],
        json!(c_id),
        "the row's origin message is the answered C-node (stamped at the same site — stored for future deep-linking): {row}"
    );
    // The GET shape: exactly the eight fields, one each.
    let keys: Vec<&str> =
        row.as_object().expect("the row is a JSON object: {row}").keys().map(|s| s.as_str()).collect();
    let mut sorted = keys.clone();
    sorted.sort_unstable();
    assert_eq!(
        sorted,
        vec![
            "answer",
            "background_included",
            "created_at",
            "created_by",
            "id",
            "origin_conversation_id",
            "origin_message_id",
            "question"
        ],
        "the row carries exactly the eight GET fields (no legacy application_id): {row}"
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
    assert!(
        row["origin_message_id"].is_null(),
        "the manual add has no origin message either — NULL is the real value (the form is message-less): {row}"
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

/// 4. Deleting the origin MESSAGE kills the message link, never the row, and
///    the 0032 conversation link SURVIVES (ON DELETE SET NULL on
///    origin_message_id — the origin message is finer-grained provenance, so
///    the conversation link outlives it). The delete goes through the public
///    messages route (subtree delete: {C} ∪ descendants — the answered C-node
///    carries its own R and the pending second C), threading the dense bvcv
///    exactly as the frontend does.
#[tokio::test]
async fn origin_message_deleted_sets_null_preserves_row_and_conversation_link() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;

    const ANSWER: &str = "origin-message-delete-answer";
    let (row_id, _r_content, conv_id, _guard) = record_answer(&client, &base_url, &pool, ANSWER).await;

    // The origin message is the answered C-node — the R's parent. The run is
    // U → C1 → R1 → C2-pending.
    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    let r_id = tree.sole_id("tool_result");
    let c_id = tree
        .messages
        .get(&r_id)
        .expect("the R node is present in the tree")
        .parent_message_id
        .clone()
        .expect("the R node's parent is the answered C-node");
    // The dense bvcv map exactly as the detail-GET persists it (what the
    // frontend would thread to the delete).
    let dense_bvcv = tree.branch_viewed_child_variant.clone();

    // Sanity: both origin facts are live before the delete.
    let list = list_questions(&client, &base_url).await;
    let row = find_row(&list, &row_id)
        .unwrap_or_else(|| panic!("the recorded row is present in the global list: {}", render(&list)));
    assert_eq!(row["origin_conversation_id"], json!(conv_id), "the conversation link is live pre-delete: {row}");
    assert_eq!(row["origin_message_id"], json!(c_id), "the message link is live pre-delete: {row}");

    // DELETE the origin message via the public messages route (subtree delete:
    // {C} ∪ descendants — the run is paused, not generating — no 409).
    let (status, text) = delete_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/messages/{c_id}"),
        &json!({ "branch_viewed_child_variant": dense_bvcv, "delete_sibling_set": false }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let _ = text;

    // The row SURVIVES; the MESSAGE link is NULLed; the CONVERSATION link
    // survives (finer-grained provenance dies first).
    let list2 = list_questions(&client, &base_url).await;
    let row = find_row(&list2, &row_id).unwrap_or_else(|| {
        panic!(
            "the row SURVIVES its origin message's delete (the FK kills the link, never the row): {}",
            render(&list2)
        )
    });
    assert!(
        row["origin_message_id"].is_null(),
        "the message link is NULLed by the message delete (ON DELETE SET NULL): {row}"
    );
    assert_eq!(
        row["origin_conversation_id"],
        json!(conv_id),
        "the conversation link SURVIVES the message delete (the finer-grained provenance dies first): {row}"
    );

    // Clean up the surviving row (the guard deletes the now-childless
    // conversation; its /stop is a no-op, ignored).
    delete_row(&client, &base_url, &row_id).await;
}

/// 5. The stale-list race: the list is fetched while the origin exists (the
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
