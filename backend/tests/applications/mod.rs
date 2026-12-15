use reqwest::{Client, StatusCode};
use serde_json::{json, Value};

use crate::testkit::{
    asserts, check_backend, delete_json_status, get_backend_url, get_json_status, get_parsed, post_json_status,
    put_json_status, Forest, ForestGrow, TreeSpec,
};

async fn query_rows(client: &Client, base_url: &str, sql: &str) -> Vec<Value> {
    let (status, text) = post_json_status(client, &format!("{base_url}/query"), &json!({ "query": sql })).await;
    asserts::status(status, StatusCode::OK);
    let val: Value = serde_json::from_str(&text).expect("/query body is JSON");
    val["data"].as_array().expect("/query returns a data array").clone()
}

async fn conv_link_app_ids(client: &Client, base_url: &str, conv_id: &str) -> Vec<Value> {
    let rows = query_rows(
        client,
        base_url,
        &format!("SELECT application_id FROM conversation_applications WHERE conversation_id = '{conv_id}'"),
    )
    .await;
    rows.into_iter().map(|r| r["application_id"].clone()).collect()
}

#[tokio::test]
async fn applications_crud_flow() {
    let client = Client::new();
    let base_url = get_backend_url();
    let app_id = uuid::Uuid::new_v4().to_string();

    let forest = Forest::fresh()
        .await
        .grow(TreeSpec::new("CRUD App").application_id(app_id.clone()).root_user("hello").root_assy("mock: hello"))
        .await;

    let (status, list) = get_parsed(&client, &format!("{base_url}/applications")).await;
    asserts::status(status, StatusCode::OK);
    let arr = list.as_array().expect("the list is an array");
    assert!(arr.iter().any(|item| item["id"] == json!(app_id)), "the created job must be in the list: {list}");

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/id", &json!(app_id));
    asserts::field(&row, "/company_name", &json!("TestApp-CRUD App"));

    let (status, put_text) =
        put_json_status(&client, &format!("{base_url}/applications/{app_id}"), &json!({ "verdict_score": 8.5 })).await;
    asserts::status(status, StatusCode::OK);
    let put_val: Value = serde_json::from_str(&put_text).expect("PUT body is JSON");
    asserts::field(&put_val, "/fields_updated", &json!(1));

    let (status, row2) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row2, "/verdict_score", &json!(8.5));
    asserts::field(&row2, "/company_name", &json!("TestApp-CRUD App"));
    assert_eq!(row2["outcome"], Value::Null, "an absent field stays null");

    let (status, del_text) =
        delete_json_status(&client, &format!("{base_url}/applications/{app_id}"), &json!({})).await;
    asserts::status(status, StatusCode::OK);
    let del_val: Value = serde_json::from_str(&del_text).expect("DELETE body is JSON");
    asserts::field(&del_val, "/status", &json!("deleted"));
    asserts::field(&del_val, "/links_removed", &json!(1));

    let (status, _) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    asserts::status(status, StatusCode::NOT_FOUND);

    let _ = forest;
}

#[tokio::test]
async fn applications_list_returns_full_projection() {
    let client = Client::new();
    let base_url = get_backend_url();

    let (status, create_text) = post_json_status(
        &client,
        &format!("{base_url}/applications"),
        &json!({
            "company_name": "FullProj Co",
            "job_title": "Senior Engineer",
            "action_state": "to_apply",
            "company_score": 8.0,
            "verdict_score": 7.0,
            "discovery_source": "referral",
        }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let created_id = created["id"].as_str().expect("the create response carries an id");

    let (status, list) = get_parsed(&client, &format!("{base_url}/applications")).await;
    asserts::status(status, StatusCode::OK);
    let item = list
        .as_array()
        .expect("the list is an array")
        .iter()
        .find(|i| i["id"] == json!(created_id))
        .expect("the seeded job must be in the list");

    let full_fields: &[&str] = &[
        "id",
        "company_name",
        "company_size",
        "applicants",
        "industry",
        "job_title",
        "normalized_role",
        "seniority",
        "work_arrangement",
        "location",
        "commute_minutes",
        "employment_type",
        "compensation_listed",
        "job_description_text",
        "job_posting_url",
        "date_posted",
        "date_applied",
        "date_first_response",
        "date_last_activity",
        "created_at",
        "discovery_source",
        "application_method",
        "referral_contact",
        "resume_version",
        "cover_letter_type",
        "work_sample_sent",
        "prep_time_minutes",
        "action_state",
        "next_action",
        "nudge_count",
        "date_last_nudge",
        "stage_screen",
        "stage_interview_1",
        "stage_interview_2",
        "stage_interview_3",
        "stage_trial",
        "trial_effort_minutes",
        "revision",
        "outcome",
        "rejection_reason_enum",
        "rejection_wording",
        "vibe_user_to_company_score",
        "vibe_company_to_user_score",
        "interview_key_takeaway",
        "offer_details",
        "activity_log",
        "verdict_score",
        "company_score",
        "boilerplate",
        "integrity",
        "energy_draw",
    ];
    for field in full_fields {
        assert!(item.get(field).is_some(), "the list item must carry `{field}`: {item}");
    }

    asserts::field(item, "/company_name", &json!("FullProj Co"));
    asserts::field(item, "/company_score", &json!(8.0));
    asserts::field(item, "/verdict_score", &json!(7.0));
    asserts::field(item, "/job_title", &json!("Senior Engineer"));
    asserts::field(item, "/discovery_source", &json!("referral"));

    let (status, del_text) =
        delete_json_status(&client, &format!("{base_url}/applications/{created_id}"), &json!({})).await;
    asserts::status(status, StatusCode::OK);
    let del_val: Value = serde_json::from_str(&del_text).expect("DELETE body is JSON");
    asserts::field(&del_val, "/status", &json!("deleted"));
}

#[tokio::test]
async fn applications_revision_bumps_on_write() {
    let client = Client::new();
    let base_url = get_backend_url();

    let company = format!("RevBump Co-{}", uuid::Uuid::new_v4().simple());
    let (status, create_text) = post_json_status(
        &client,
        &format!("{base_url}/applications"),
        &json!({ "company_name": company, "job_title": "Seed Role", "action_state": "to_apply" }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let created_id = created["id"].as_str().expect("the create response carries an id");

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{created_id}")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(1));

    let (status, put_text) =
        put_json_status(&client, &format!("{base_url}/applications/{created_id}"), &json!({ "verdict_score": 8.5 }))
            .await;
    asserts::status(status, StatusCode::OK);
    let put_val: Value = serde_json::from_str(&put_text).expect("PUT body is JSON");
    asserts::field(&put_val, "/fields_updated", &json!(1));

    let (status, row2) = get_parsed(&client, &format!("{base_url}/applications/{created_id}")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row2, "/revision", &json!(2));

    let (status, noop_text) =
        put_json_status(&client, &format!("{base_url}/applications/{created_id}"), &json!({})).await;
    asserts::status(status, StatusCode::OK);
    let noop_val: Value = serde_json::from_str(&noop_text).expect("PUT body is JSON");
    asserts::field(&noop_val, "/fields_updated", &json!(0));

    let (status, row3) = get_parsed(&client, &format!("{base_url}/applications/{created_id}")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row3, "/revision", &json!(2));

    let (status, del_text) =
        delete_json_status(&client, &format!("{base_url}/applications/{created_id}"), &json!({})).await;
    asserts::status(status, StatusCode::OK);
    let del_val: Value = serde_json::from_str(&del_text).expect("DELETE body is JSON");
    asserts::field(&del_val, "/status", &json!("deleted"));
}

#[tokio::test]
async fn applications_numeric_tri_state_clear_and_omit() {
    let client = Client::new();
    let base_url = get_backend_url();

    let company = format!("TriState Co-{}", uuid::Uuid::new_v4().simple());
    let (status, create_text) = post_json_status(
        &client,
        &format!("{base_url}/applications"),
        &json!({
            "company_name": company,
            "job_title": "Seed Role",
            "action_state": "to_apply",
            "verdict_score": 8.5,
            "applicants": 12,
        }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let created_id = created["id"].as_str().expect("the create response carries an id");

    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{created_id}"),
        &json!({ "verdict_score": null, "applicants": null }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let put_val: Value = serde_json::from_str(&put_text).expect("PUT body is JSON");
    asserts::field(&put_val, "/fields_updated", &json!(2));

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{created_id}")).await;
    asserts::status(status, StatusCode::OK);
    assert_eq!(row["verdict_score"], Value::Null, "an explicit null clears verdict_score to NULL");
    assert_eq!(row["applicants"], Value::Null, "an explicit null clears applicants to NULL");
    asserts::field(&row, "/revision", &json!(2));
    assert_eq!(row["outcome"], Value::Null, "a field absent from every patch stays NULL");

    let (status, _) =
        put_json_status(&client, &format!("{base_url}/applications/{created_id}"), &json!({ "verdict_score": 9.0 }))
            .await;
    asserts::status(status, StatusCode::OK);

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{created_id}")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/verdict_score", &json!(9.0));
    assert_eq!(row["applicants"], Value::Null, "the other cleared column stays cleared");

    let (status, put_text) =
        put_json_status(&client, &format!("{base_url}/applications/{created_id}"), &json!({ "applicants": 7 })).await;
    asserts::status(status, StatusCode::OK);
    let put_val: Value = serde_json::from_str(&put_text).expect("PUT body is JSON");
    asserts::field(&put_val, "/fields_updated", &json!(1));

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{created_id}")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/applicants", &json!(7));
    asserts::field(&row, "/verdict_score", &json!(9.0));

    let (status, put_text) =
        put_json_status(&client, &format!("{base_url}/applications/{created_id}"), &json!({ "outcome": null })).await;
    asserts::status(status, StatusCode::OK);
    let put_val: Value = serde_json::from_str(&put_text).expect("PUT body is JSON");
    asserts::field(&put_val, "/fields_updated", &json!(0));

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{created_id}")).await;
    asserts::status(status, StatusCode::OK);
    assert_eq!(row["outcome"], Value::Null, "the no-op patch left outcome NULL");
    asserts::field(&row, "/revision", &json!(4));

    let (status, del_text) =
        delete_json_status(&client, &format!("{base_url}/applications/{created_id}"), &json!({})).await;
    asserts::status(status, StatusCode::OK);
    let del_val: Value = serde_json::from_str(&del_text).expect("DELETE body is JSON");
    asserts::field(&del_val, "/status", &json!("deleted"));
}

#[tokio::test]
async fn applications_missing_id_404s_raw() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let missing = uuid::Uuid::new_v4().to_string();
    let url = format!("{base_url}/applications/{missing}");

    let (status, text) = get_json_status(&client, &url).await;
    asserts::status(status, StatusCode::NOT_FOUND);
    assert!(text.contains(&missing), "the 404 must name the missing id: {text}");

    let (status, text) = put_json_status(&client, &url, &json!({ "verdict_score": 1.0 })).await;
    asserts::status(status, StatusCode::NOT_FOUND);
    assert!(text.contains(&missing), "the 404 must name the missing id: {text}");

    let (status, text) = delete_json_status(&client, &url, &json!({})).await;
    asserts::status(status, StatusCode::NOT_FOUND);
    assert!(text.contains(&missing), "the 404 must name the missing id: {text}");
}

#[tokio::test]
async fn applications_delete_unlinks_conversations() {
    let client = Client::new();
    let base_url = get_backend_url();
    let app_id = uuid::Uuid::new_v4().to_string();

    let forest = Forest::fresh()
        .await
        .grow(TreeSpec::new("Unlink App").application_id(app_id.clone()).root_user("hi").root_assy("mock: hi"))
        .await;

    let conv_id = forest.first_conv_id();

    let (status, before) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    asserts::status(status, StatusCode::OK);
    assert!(
        !before["messages"].as_array().unwrap_or(&Vec::new()).is_empty(),
        "the conversation must carry its messages: {before}"
    );
    assert_eq!(
        conv_link_app_ids(&client, &base_url, &conv_id).await,
        vec![json!(app_id)],
        "the conversation must be job-linked before the delete"
    );

    let (status, text) = delete_json_status(&client, &format!("{base_url}/applications/{app_id}"), &json!({})).await;
    asserts::status(status, StatusCode::OK);
    let val: Value = serde_json::from_str(&text).expect("DELETE body is JSON");
    asserts::field(&val, "/links_removed", &json!(1));

    assert_eq!(
        conv_link_app_ids(&client, &base_url, &conv_id).await,
        Vec::<Value>::new(),
        "the conversation_applications link row must be removed by the delete"
    );

    let (status, after) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    asserts::status(status, StatusCode::OK);
    assert!(
        !after["messages"].as_array().unwrap_or(&Vec::new()).is_empty(),
        "the conversation's messages must survive the job delete: {after}"
    );

    let _ = forest;
}

#[tokio::test]
async fn fork_does_not_inherit_untouched_parent_link() {
    let client = Client::new();
    let base_url = get_backend_url();
    let app_id = uuid::Uuid::new_v4().to_string();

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

    let src_id = forest.first_conv_id();
    let (status, src) = get_parsed(&client, &format!("{base_url}/conversations/{src_id}")).await;
    asserts::status(status, StatusCode::OK);
    assert_eq!(
        conv_link_app_ids(&client, &base_url, &src_id).await,
        vec![json!(app_id)],
        "the source conversation must be job-linked to the app: {src}"
    );

    let fork_id =
        forest.name_to_id.get("Forked Job Link").expect("the forked conversation is registered under its name");
    let (status, forked) = get_parsed(&client, &format!("{base_url}/conversations/{fork_id}")).await;
    asserts::status(status, StatusCode::OK);
    assert_eq!(
        conv_link_app_ids(&client, &base_url, fork_id).await,
        Vec::<Value>::new(),
        "the fork must not inherit a parent link the viewed path never touched (plan 0045 path-derived fork): {forked}"
    );

    let _ = forest;
}
