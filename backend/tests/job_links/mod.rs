use reqwest::{Client, StatusCode};
use serde_json::{json, Value};

use crate::testkit::{
    asserts, check_backend, delete_app, delete_json_status, get_backend_url, get_db_pool, get_json_status,
    post_json_status, seed_app, AppSeed, Forest, ForestGrow, TreeSpec,
};

async fn get_parsed(client: &Client, url: &str) -> (StatusCode, Value) {
    let (status, text) = get_json_status(client, url).await;
    let value: Value = serde_json::from_str(&text)
        .unwrap_or_else(|_| json!({ "_raw_body": text, "_error": "response body is not valid JSON" }));
    (status, value)
}

#[tokio::test]
async fn link_round_trips_through_both_list_endpoints() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let mut forest =
        Forest::fresh().await.grow(TreeSpec::new("Link Round Trip").root_user("hello").root_assy("mock: hello")).await;
    let conv_id = forest.first_conv_id();

    let app_id = seed_app(&client, &base_url, AppSeed::new("Round Trip Co")).await;

    let (status, text) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/applications/{app_id}"), &json!({}))
            .await;
    asserts::status(status, StatusCode::OK);
    let link_val: Value = serde_json::from_str(&text).expect("link body is JSON");
    asserts::field(&link_val, "/status", &json!("linked"));
    asserts::field(&link_val, "/conversation_id", &json!(conv_id));
    asserts::field(&link_val, "/application_id", &json!(app_id));

    let (status, jobs) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}/applications")).await;
    asserts::status(status, StatusCode::OK);
    let job_arr = jobs.as_array().expect("the conversation's jobs is an array");
    let app_row = job_arr
        .iter()
        .find(|j| j["id"] == json!(app_id))
        .unwrap_or_else(|| panic!("the linked app must appear in the conversation's jobs: {jobs}"));
    assert_eq!(
        app_row["company_name"],
        json!("Round Trip Co"),
        "the entry must be the app's FULL row (not a stub): {jobs}"
    );

    let (status, convs) = get_parsed(&client, &format!("{base_url}/applications/{app_id}/conversations")).await;
    asserts::status(status, StatusCode::OK);
    let conv_arr = convs.as_array().expect("the job's conversations is an array");
    assert!(
        conv_arr.iter().any(|c| c["id"] == json!(conv_id)),
        "the linked conversation must appear in the job's conversations: {convs}"
    );

    forest.delete_app(&app_id).await;

    let _ = forest;
}

#[tokio::test]
async fn unlink_removes_links_but_keeps_the_conversation() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let mut forest =
        Forest::fresh().await.grow(TreeSpec::new("Unlink Keeps Conv").root_user("hi").root_assy("mock: hi")).await;
    let conv_id = forest.first_conv_id();
    let app_id = seed_app(&client, &base_url, AppSeed::new("Unlink Co")).await;

    let (status, _) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/applications/{app_id}"), &json!({}))
            .await;
    asserts::status(status, StatusCode::OK);

    let (status, text) =
        delete_json_status(&client, &format!("{base_url}/conversations/{conv_id}/applications/{app_id}"), &json!({}))
            .await;
    asserts::status(status, StatusCode::OK);
    let unlink_val: Value = serde_json::from_str(&text).expect("unlink body is JSON");
    asserts::field(&unlink_val, "/status", &json!("unlinked"));
    asserts::field(&unlink_val, "/conversation_id", &json!(conv_id));
    asserts::field(&unlink_val, "/application_id", &json!(app_id));

    let (status, jobs) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}/applications")).await;
    asserts::status(status, StatusCode::OK);
    assert!(jobs.as_array().expect("array").is_empty(), "the conversation's jobs must be empty after unlink: {jobs}");
    let (status, convs) = get_parsed(&client, &format!("{base_url}/applications/{app_id}/conversations")).await;
    asserts::status(status, StatusCode::OK);
    assert!(convs.as_array().expect("array").is_empty(), "the job's conversations must be empty after unlink: {convs}");

    let (status, conv) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    asserts::status(status, StatusCode::OK);
    assert!(
        !conv["messages"].as_array().unwrap_or(&Vec::new()).is_empty(),
        "the conversation's messages must survive the unlink: {conv}"
    );

    forest.delete_app(&app_id).await;

    let _ = forest;
}

#[tokio::test]
async fn unknown_ids_404_naming_the_id() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let missing_conv = uuid::Uuid::new_v4().to_string();
    let missing_app = uuid::Uuid::new_v4().to_string();

    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/conversations/{missing_conv}/applications/{missing_app}"),
        &json!({}),
    )
    .await;
    asserts::status(status, StatusCode::NOT_FOUND);
    assert!(text.contains(&missing_conv), "the 404 must name the unknown conversation id: {text}");

    let forest =
        Forest::fresh().await.grow(TreeSpec::new("Unknown App Link").root_user("hi").root_assy("mock: hi")).await;
    let conv_id = forest.first_conv_id();
    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/applications/{missing_app}"),
        &json!({}),
    )
    .await;
    asserts::status(status, StatusCode::NOT_FOUND);
    assert!(text.contains(&missing_app), "the 404 must name the unknown application id: {text}");

    let (status, text) =
        get_json_status(&client, &format!("{base_url}/conversations/{missing_conv}/applications")).await;
    asserts::status(status, StatusCode::NOT_FOUND);
    assert!(text.contains(&missing_conv), "the 404 must name the unknown conversation id: {text}");

    let (status, text) =
        get_json_status(&client, &format!("{base_url}/applications/{missing_app}/conversations")).await;
    asserts::status(status, StatusCode::NOT_FOUND);
    assert!(text.contains(&missing_app), "the 404 must name the unknown application id: {text}");

    let _ = forest;
}

#[tokio::test]
async fn duplicate_link_400_naming_both_ids() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let mut forest =
        Forest::fresh().await.grow(TreeSpec::new("Duplicate Link").root_user("hi").root_assy("mock: hi")).await;
    let conv_id = forest.first_conv_id();
    let app_id = seed_app(&client, &base_url, AppSeed::new("Duplicate Co")).await;

    let link_url = format!("{base_url}/conversations/{conv_id}/applications/{app_id}");

    let (status, _) = post_json_status(&client, &link_url, &json!({})).await;
    asserts::status(status, StatusCode::OK);

    let (status, text) = post_json_status(&client, &link_url, &json!({})).await;
    asserts::status(status, StatusCode::BAD_REQUEST);
    assert!(text.contains(&conv_id), "the 400 must name the conversation id: {text}");
    assert!(text.contains(&app_id), "the 400 must name the application id: {text}");

    forest.delete_app(&app_id).await;

    let _ = forest;
}

#[tokio::test]
async fn unlink_of_a_missing_link_404_naming_both_ids() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let mut forest =
        Forest::fresh().await.grow(TreeSpec::new("Missing Unlink").root_user("hi").root_assy("mock: hi")).await;
    let conv_id = forest.first_conv_id();
    let app_id = seed_app(&client, &base_url, AppSeed::new("Missing Unlink Co")).await;

    let (status, text) =
        delete_json_status(&client, &format!("{base_url}/conversations/{conv_id}/applications/{app_id}"), &json!({}))
            .await;
    asserts::status(status, StatusCode::NOT_FOUND);
    assert!(text.contains(&conv_id), "the 404 must name the conversation id: {text}");
    assert!(text.contains(&app_id), "the 404 must name the application id: {text}");

    forest.delete_app(&app_id).await;

    let _ = forest;
}

#[tokio::test]
async fn resolver_ranks_by_newest_last_message_not_newest_creation() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let mut forest = Forest::fresh()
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

    let app_id = seed_app(&client, &base_url, AppSeed::new("Resolver Rank Co")).await;

    for conv_id in [&older, &newer] {
        let (status, _) =
            post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/applications/{app_id}"), &json!({}))
                .await;
        asserts::status(status, StatusCode::OK);
    }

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

    let (status, value) =
        get_parsed(&client, &format!("{base_url}/applications/{app_id}/conversations/most-recent")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&value, "/conversation_id", &json!(older));

    forest.delete_app(&app_id).await;

    let _ = forest;
}

#[tokio::test]
async fn resolver_falls_back_to_created_at_for_an_empty_conversation() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let mut forest = Forest::fresh()
        .await
        .grow(TreeSpec::new("Resolver Empty Fallback").root_user("hi").root_assy("mock: hi"))
        .await;
    let conv_id = forest.first_conv_id();
    let app_id = seed_app(&client, &base_url, AppSeed::new("Empty Fallback Co")).await;

    let (status, _) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/applications/{app_id}"), &json!({}))
            .await;
    asserts::status(status, StatusCode::OK);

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

    let (status, _) =
        post_json_status(&client, &format!("{base_url}/conversations/{empty_id}/applications/{app_id}"), &json!({}))
            .await;
    asserts::status(status, StatusCode::OK);

    let (status, value) =
        get_parsed(&client, &format!("{base_url}/applications/{app_id}/conversations/most-recent")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&value, "/conversation_id", &json!(empty_id));

    sqlx::query!("DELETE FROM conversation_applications WHERE conversation_id = ?", &empty_id)
        .execute(&pool)
        .await
        .expect("cleanup: remove the empty conversation's link row");
    sqlx::query!("DELETE FROM conversations WHERE id = ?", &empty_id)
        .execute(&pool)
        .await
        .expect("cleanup: remove the empty conversation");

    forest.delete_app(&app_id).await;

    let _ = forest;
}

#[tokio::test]
async fn resolver_null_for_unlinked_job_and_404_for_unknown_job() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let app_id = seed_app(&client, &base_url, AppSeed::new("Unlinked Resolver Co")).await;
    let (status, value) =
        get_parsed(&client, &format!("{base_url}/applications/{app_id}/conversations/most-recent")).await;
    asserts::status(status, StatusCode::OK);
    assert_eq!(value["conversation_id"], json!(null), "the body must be {{\"conversation_id\": null}}: {value}");

    delete_app(&client, &base_url, &app_id).await;

    let missing_app = uuid::Uuid::new_v4().to_string();
    let (status, text) =
        get_json_status(&client, &format!("{base_url}/applications/{missing_app}/conversations/most-recent")).await;
    asserts::status(status, StatusCode::NOT_FOUND);
    assert!(text.contains(&missing_app), "the 404 must name the unknown application id: {text}");
}
