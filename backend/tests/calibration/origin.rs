use crate::testkit::asserts;
use crate::testkit::{
    delete_json_status, delete_row, find_row, get_db_pool, get_json_status, list_questions, record_answer,
    record_question, render, BranchCtx, Tree,
};

use super::*;

#[tokio::test]
async fn origin_stamped_on_record_on_answer() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;

    const ANSWER: &str = "origin-stamp-answer";
    let (row_id, _r_content, conv_id, _guard) = record_answer(&client, &base_url, &pool, ANSWER).await;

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

#[tokio::test]
async fn origin_deleted_conversation_sets_null_preserves_row() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;

    const ANSWER: &str = "origin delete-set-null-answer";
    let (row_id, _r_content, conv_id, _guard) = record_answer(&client, &base_url, &pool, ANSWER).await;

    let list = list_questions(&client, &base_url).await;
    let row = find_row(&list, &row_id)
        .unwrap_or_else(|| panic!("the recorded row is present in the global list: {}", render(&list)));
    assert_eq!(row["origin_conversation_id"], json!(conv_id), "the link is live pre-delete: {row}");

    let (status, text) = delete_json_status(&client, &format!("{base_url}/conversations/{conv_id}"), &json!({})).await;
    asserts::status(status, StatusCode::OK);
    let _ = text;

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

    delete_row(&client, &base_url, &row_id).await;
}

#[tokio::test]
async fn origin_message_deleted_sets_null_preserves_row_and_conversation_link() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;

    const ANSWER: &str = "origin-message-delete-answer";
    let (row_id, _r_content, conv_id, _guard) = record_answer(&client, &base_url, &pool, ANSWER).await;

    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    let r_id = tree.sole_id("tool_result");
    let c_id = tree
        .messages
        .get(&r_id)
        .expect("the R node is present in the tree")
        .parent_message_id
        .clone()
        .expect("the R node's parent is the answered C-node");
    let dense_bvcv = tree.branch_viewed_child_variant.clone();

    let list = list_questions(&client, &base_url).await;
    let row = find_row(&list, &row_id)
        .unwrap_or_else(|| panic!("the recorded row is present in the global list: {}", render(&list)));
    assert_eq!(row["origin_conversation_id"], json!(conv_id), "the conversation link is live pre-delete: {row}");
    assert_eq!(row["origin_message_id"], json!(c_id), "the message link is live pre-delete: {row}");

    let (status, text) = delete_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/messages/{c_id}"),
        &json!({ "branch_viewed_child_variant": dense_bvcv, "delete_sibling_set": false }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let _ = text;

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

    delete_row(&client, &base_url, &row_id).await;
}

#[tokio::test]
async fn origin_stale_list_surfaces_error_path() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;

    const ANSWER: &str = "origin stale-list-race-answer";
    let (row_id, _r_content, conv_id, _guard) = record_answer(&client, &base_url, &pool, ANSWER).await;

    let stale = list_questions(&client, &base_url).await;
    let stale_row = find_row(&stale, &row_id)
        .unwrap_or_else(|| panic!("the recorded row is present in the global list: {}", render(&stale)));
    assert_eq!(
        stale_row["origin_conversation_id"],
        json!(conv_id),
        "the fetched list shows the live origin id: {stale_row}"
    );

    let (status, text) = delete_json_status(&client, &format!("{base_url}/conversations/{conv_id}"), &json!({})).await;
    asserts::status(status, StatusCode::OK);
    let _ = text;

    let (status, body) = get_json_status(&client, &format!("{base_url}/conversations/{conv_id}")).await;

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
