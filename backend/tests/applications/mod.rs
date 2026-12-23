use reqwest::{Client, StatusCode};
use serde_json::{json, Value};

use crate::testkit::{
    asserts, check_backend, delete_json_status, get_backend_url, get_json_status, get_parsed, post_json_status,
    put_json_status, AppSeed, Forest, ForestGrow, TreeSpec,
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

    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({ "verdict_score": 8.5, "observed_revision": row["revision"] }),
    )
    .await;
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

    let seed = AppSeed::new("FullProj Co")
        .job_title("Senior Engineer")
        .company_score(8.0)
        .verdict_score(7.0)
        .discovery_source("referral");
    let (status, create_text) = post_json_status(&client, &format!("{base_url}/applications"), &seed.body()).await;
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
    let seed = AppSeed::new(company).job_title("Seed Role");
    let (status, create_text) = post_json_status(&client, &format!("{base_url}/applications"), &seed.body()).await;
    asserts::status(status, StatusCode::OK);
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let created_id = created["id"].as_str().expect("the create response carries an id");

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{created_id}")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(1));

    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{created_id}"),
        &json!({ "verdict_score": 8.5, "observed_revision": row["revision"] }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let put_val: Value = serde_json::from_str(&put_text).expect("PUT body is JSON");
    asserts::field(&put_val, "/fields_updated", &json!(1));

    let (status, row2) = get_parsed(&client, &format!("{base_url}/applications/{created_id}")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row2, "/revision", &json!(2));

    let (status, noop_text) =
        put_json_status(&client, &format!("{base_url}/applications/{created_id}"), &json!({ "observed_revision": 2 }))
            .await;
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
    let seed = AppSeed::new(company).job_title("Seed Role").verdict_score(8.5).applicants(12);
    let (status, create_text) = post_json_status(&client, &format!("{base_url}/applications"), &seed.body()).await;
    asserts::status(status, StatusCode::OK);
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let created_id = created["id"].as_str().expect("the create response carries an id");

    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{created_id}"),
        &json!({ "verdict_score": null, "applicants": null, "observed_revision": 1 }),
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

    let (status, _) = put_json_status(
        &client,
        &format!("{base_url}/applications/{created_id}"),
        &json!({ "verdict_score": 9.0, "observed_revision": 2 }),
    )
    .await;
    asserts::status(status, StatusCode::OK);

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{created_id}")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/verdict_score", &json!(9.0));
    assert_eq!(row["applicants"], Value::Null, "the other cleared column stays cleared");

    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{created_id}"),
        &json!({ "applicants": 7, "observed_revision": 3 }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let put_val: Value = serde_json::from_str(&put_text).expect("PUT body is JSON");
    asserts::field(&put_val, "/fields_updated", &json!(1));

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{created_id}")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/applicants", &json!(7));
    asserts::field(&row, "/verdict_score", &json!(9.0));

    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{created_id}"),
        &json!({ "outcome": null, "observed_revision": 4 }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let put_val: Value = serde_json::from_str(&put_text).expect("PUT body is JSON");
    asserts::field(&put_val, "/fields_updated", &json!(1));

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{created_id}")).await;
    asserts::status(status, StatusCode::OK);
    assert_eq!(row["outcome"], Value::Null, "the null patch left outcome NULL");
    asserts::field(&row, "/revision", &json!(5));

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

    let (status, text) = put_json_status(&client, &url, &json!({ "verdict_score": 1.0, "observed_revision": 1 })).await;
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
        "the fork must not inherit a parent link the viewed path never touched (path-derived fork): {forked}"
    );

    let _ = forest;
}

#[tokio::test]
async fn applications_extended_put_roundtrip() {
    let client = Client::new();
    let base_url = get_backend_url();

    let company = format!("Extended Co-{}", uuid::Uuid::new_v4().simple());
    let seed = AppSeed::new(company).job_title("Seed Role");
    let (status, create_text) = post_json_status(&client, &format!("{base_url}/applications"), &seed.body()).await;
    asserts::status(status, StatusCode::OK);
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let app_id = created["id"].as_str().expect("the create response carries an id");

    let patch = json!({
        "observed_revision": 1,
        "normalized_role": "Backend Engineer",
        "industry": "fintech",
        "company_size": "11-50",
        "seniority": "senior",
        "work_arrangement": "hybrid",
        "location": "Lisbon",
        "commute_minutes": 30,
        "employment_type": "full_time",
        "compensation_listed": "120k-140k",
        "job_posting_url": "https://example.com/job/1",
        "date_posted": "2026-11-01",
        "application_method": "ats_portal",
        "referral_contact": "someone@example.com",
        "work_sample_sent": "yes",
        "prep_time_minutes": 90,
        "next_action": "follow up with recruiter",
        "stage_screen": "scheduled",
        "stage_interview_1": "passed",
        "trial_effort_minutes": 45,
        "vibe_user_to_company_score": 7.5,
        "vibe_company_to_user_score": 6.5,
        "boilerplate": "high",
    });
    let (status, put_text) = put_json_status(&client, &format!("{base_url}/applications/{app_id}"), &patch).await;
    asserts::status(status, StatusCode::OK);
    let put_val: Value = serde_json::from_str(&put_text).expect("PUT body is JSON");
    asserts::field(&put_val, "/fields_updated", &json!(22));

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/normalized_role", &json!("Backend Engineer"));
    asserts::field(&row, "/industry", &json!("fintech"));
    asserts::field(&row, "/company_size", &json!("11-50"));
    asserts::field(&row, "/seniority", &json!("senior"));
    asserts::field(&row, "/work_arrangement", &json!("hybrid"));
    asserts::field(&row, "/location", &json!("Lisbon"));
    asserts::field(&row, "/commute_minutes", &json!(30));
    asserts::field(&row, "/employment_type", &json!("full_time"));
    asserts::field(&row, "/compensation_listed", &json!("120k-140k"));
    asserts::field(&row, "/job_posting_url", &json!("https://example.com/job/1"));
    asserts::field(&row, "/date_posted", &json!("2026-11-01"));
    asserts::field(&row, "/application_method", &json!("ats_portal"));
    asserts::field(&row, "/referral_contact", &json!("someone@example.com"));
    asserts::field(&row, "/work_sample_sent", &json!("yes"));
    asserts::field(&row, "/prep_time_minutes", &json!(90));
    asserts::field(&row, "/next_action", &json!("follow up with recruiter"));
    asserts::field(&row, "/stage_screen", &json!("scheduled"));
    asserts::field(&row, "/stage_interview_1", &json!("passed"));
    asserts::field(&row, "/trial_effort_minutes", &json!(45));
    asserts::field(&row, "/vibe_user_to_company_score", &json!(7.5));
    asserts::field(&row, "/vibe_company_to_user_score", &json!(6.5));
    asserts::field(&row, "/boilerplate", &json!("high"));
    asserts::field(&row, "/revision", &json!(2));

    let (status, text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({ "observed_revision": 2, "stage_screen": "bogus" }),
    )
    .await;
    asserts::status(status, StatusCode::BAD_REQUEST);
    assert!(text.contains("not a valid stage label"), "the rejection names the bad label: {text}");

    let (status, del_text) =
        delete_json_status(&client, &format!("{base_url}/applications/{app_id}"), &json!({})).await;
    asserts::status(status, StatusCode::OK);
    let del_val: Value = serde_json::from_str(&del_text).expect("DELETE body is JSON");
    asserts::field(&del_val, "/status", &json!("deleted"));
}

#[tokio::test]
async fn applications_string_tristate_clear_and_omit() {
    let client = Client::new();
    let base_url = get_backend_url();

    let company = format!("TriStateStr Co-{}", uuid::Uuid::new_v4().simple());
    let seed = AppSeed::new(company).job_title("Seed Role");
    let (status, create_text) = post_json_status(&client, &format!("{base_url}/applications"), &seed.body()).await;
    asserts::status(status, StatusCode::OK);
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let app_id = created["id"].as_str().expect("the create response carries an id");

    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({ "observed_revision": 1, "industry": "fintech", "date_last_activity": "2026-01-01" }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let put_val: Value = serde_json::from_str(&put_text).expect("PUT body is JSON");
    asserts::field(&put_val, "/fields_updated", &json!(2));

    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({ "observed_revision": 2, "industry": null }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let put_val: Value = serde_json::from_str(&put_text).expect("PUT body is JSON");
    asserts::field(&put_val, "/fields_updated", &json!(1));

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    asserts::status(status, StatusCode::OK);
    assert_eq!(row["industry"], Value::Null, "an explicit null clears the string column");
    asserts::field(&row, "/date_last_activity", &json!("2026-01-01"));
    assert_eq!(row["normalized_role"], json!("seed role"), "an absent field keeps its stored value");
    asserts::field(&row, "/revision", &json!(3));

    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({ "observed_revision": 3, "industry": "healthtech", "date_last_activity": null }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let put_val: Value = serde_json::from_str(&put_text).expect("PUT body is JSON");
    asserts::field(&put_val, "/fields_updated", &json!(2));

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/industry", &json!("healthtech"));
    assert_eq!(row["date_last_activity"], Value::Null, "an explicit null clears date_last_activity");
    asserts::field(&row, "/revision", &json!(4));

    let (status, del_text) =
        delete_json_status(&client, &format!("{base_url}/applications/{app_id}"), &json!({})).await;
    asserts::status(status, StatusCode::OK);
    let del_val: Value = serde_json::from_str(&del_text).expect("DELETE body is JSON");
    asserts::field(&del_val, "/status", &json!("deleted"));
}

#[tokio::test]
async fn applications_write_guard_rejects_stale_revision() {
    let client = Client::new();
    let base_url = get_backend_url();

    let company = format!("Guard Co-{}", uuid::Uuid::new_v4().simple());
    let seed = AppSeed::new(company).job_title("Seed Role");
    let (status, create_text) = post_json_status(&client, &format!("{base_url}/applications"), &seed.body()).await;
    asserts::status(status, StatusCode::OK);
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let app_id = created["id"].as_str().expect("the create response carries an id");

    let (status, text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({ "observed_revision": 0, "job_title": "Stale Title" }),
    )
    .await;
    asserts::status(status, StatusCode::BAD_REQUEST);
    assert!(text.contains("you observed revision 0"), "the rejection names the observed value: {text}");
    assert!(text.contains("live is 1"), "the rejection names the live value: {text}");

    let (status, text) =
        put_json_status(&client, &format!("{base_url}/applications/{app_id}"), &json!({ "job_title": "No Guard" }))
            .await;
    asserts::status(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(status.is_client_error(), "a guard-less payload is a client error, not a silent pass: {text}");

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/job_title", &json!("Seed Role"));
    asserts::field(&row, "/revision", &json!(1));

    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({ "observed_revision": 1, "job_title": "Fresh Title" }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let put_val: Value = serde_json::from_str(&put_text).expect("PUT body is JSON");
    asserts::field(&put_val, "/fields_updated", &json!(1));

    let (status, text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({ "observed_revision": 1, "job_title": "Stale Again" }),
    )
    .await;
    asserts::status(status, StatusCode::BAD_REQUEST);
    assert!(text.contains("you observed revision 1"), "the rejection names the observed value: {text}");
    assert!(text.contains("live is 2"), "the rejection names the live value: {text}");

    let (status, text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({ "observed_revision": 99, "job_title": "Future Title" }),
    )
    .await;
    asserts::status(status, StatusCode::BAD_REQUEST);
    assert!(text.contains("you observed revision 99"), "the rejection names the observed value: {text}");
    assert!(text.contains("live is 2"), "the rejection names the live value: {text}");

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/job_title", &json!("Fresh Title"));
    asserts::field(&row, "/revision", &json!(2));

    let (status, del_text) =
        delete_json_status(&client, &format!("{base_url}/applications/{app_id}"), &json!({})).await;
    asserts::status(status, StatusCode::OK);
    let del_val: Value = serde_json::from_str(&del_text).expect("DELETE body is JSON");
    asserts::field(&del_val, "/status", &json!("deleted"));
}

#[tokio::test]
async fn applications_lifecycle_check_rejected_by_db() {
    let client = Client::new();
    let base_url = get_backend_url();

    let company = format!("Lifecycle Co-{}", uuid::Uuid::new_v4().simple());
    let seed = AppSeed::new(company).job_title("Seed Role");
    let (status, create_text) = post_json_status(&client, &format!("{base_url}/applications"), &seed.body()).await;
    asserts::status(status, StatusCode::OK);
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let app_id = created["id"].as_str().expect("the create response carries an id");

    let (status, text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({ "observed_revision": 1, "action_state": "closed" }),
    )
    .await;
    asserts::status(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(text.contains("CHECK"), "the raw DB CHECK violation surfaces in the error body: {text}");

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/action_state", &json!("to_apply"));
    asserts::field(&row, "/revision", &json!(1));

    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({ "observed_revision": 1, "action_state": "closed", "outcome": "rejected" }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let put_val: Value = serde_json::from_str(&put_text).expect("PUT body is JSON");
    asserts::field(&put_val, "/fields_updated", &json!(2));

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/action_state", &json!("closed"));
    asserts::field(&row, "/outcome", &json!("rejected"));
    asserts::field(&row, "/revision", &json!(2));

    let (status, del_text) =
        delete_json_status(&client, &format!("{base_url}/applications/{app_id}"), &json!({})).await;
    asserts::status(status, StatusCode::OK);
    let del_val: Value = serde_json::from_str(&del_text).expect("DELETE body is JSON");
    asserts::field(&del_val, "/status", &json!("deleted"));
}

#[tokio::test]
async fn applications_manual_put_persists_created_at_nudge_count_date_last_nudge() {
    let client = Client::new();
    let base_url = get_backend_url();

    let company = format!("ClientStamps Co-{}", uuid::Uuid::new_v4().simple());
    let seed = AppSeed::new(company).job_title("Seed Role");
    let (status, create_text) = post_json_status(&client, &format!("{base_url}/applications"), &seed.body()).await;
    asserts::status(status, StatusCode::OK);
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let app_id = created["id"].as_str().expect("the create response carries an id");

    // The frontend edit view sends these three fields on PUT; the manual PUT
    // stores exactly what the client sends (date_last_activity precedent).
    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({
            "observed_revision": 1,
            "created_at": "2026-01-15",
            "date_last_nudge": "2026-02-01",
            "nudge_count": 3,
        }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let put_val: Value = serde_json::from_str(&put_text).expect("PUT body is JSON");
    asserts::field(&put_val, "/fields_updated", &json!(3));

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/created_at", &json!("2026-01-15"));
    asserts::field(&row, "/date_last_nudge", &json!("2026-02-01"));
    asserts::field(&row, "/nudge_count", &json!(3));
    asserts::field(&row, "/revision", &json!(2));

    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({ "observed_revision": 2, "date_last_nudge": null }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let put_val: Value = serde_json::from_str(&put_text).expect("PUT body is JSON");
    asserts::field(&put_val, "/fields_updated", &json!(1));

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    asserts::status(status, StatusCode::OK);
    assert_eq!(row["date_last_nudge"], Value::Null, "an explicit null clears date_last_nudge");
    asserts::field(&row, "/created_at", &json!("2026-01-15"));
    asserts::field(&row, "/nudge_count", &json!(3));
    asserts::field(&row, "/revision", &json!(3));

    let (status, del_text) =
        delete_json_status(&client, &format!("{base_url}/applications/{app_id}"), &json!({})).await;
    asserts::status(status, StatusCode::OK);
    let del_val: Value = serde_json::from_str(&del_text).expect("DELETE body is JSON");
    asserts::field(&del_val, "/status", &json!("deleted"));
}
