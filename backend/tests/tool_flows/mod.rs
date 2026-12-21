//! End-to-end tool-surface flows: mock-scripted conversations drive the app tools; assertions land on HTTP row state and wire errors. State math itself is unit-tested in src/tools/tests.rs.

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};

use crate::testkit::{
    asserts, check_backend, get_backend_url, get_parsed, mock, post_json_status, AppSeed, Forest, ForestGrow, TreeSpec,
};

fn today_str() -> String {
    chrono::Utc::now().format("%Y-%m-%d").to_string()
}

async fn conv_value(forest: &Forest) -> Value {
    let (status, conv) =
        get_parsed(&forest.client, &format!("{}/conversations/{}", forest.base_url, forest.first_conv_id())).await;
    asserts::status(status, StatusCode::OK);
    conv
}

async fn app_row(forest: &Forest, app_id: &str) -> Value {
    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    row
}

async fn application_ids(forest: &Forest) -> std::collections::BTreeSet<String> {
    let (status, list) = get_parsed(&forest.client, &format!("{}/applications", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    list.as_array()
        .expect("the applications list is an array")
        .iter()
        .filter_map(|item| item["id"].as_str().map(str::to_string))
        .collect()
}

fn tool_result_blocks(conv: &Value) -> Vec<Value> {
    let messages = conv["messages"].as_array().expect("the conversation carries its messages");
    messages
        .iter()
        .flat_map(|m| m["content"].as_array().cloned().unwrap_or_default())
        .filter(|b| b["type"] == json!("tool_result"))
        .collect()
}

fn assert_loud_error(conv: &Value, phrase: &str) {
    let errors: Vec<String> = tool_result_blocks(conv)
        .iter()
        .filter(|b| b["is_error"] == json!(true))
        .map(|b| b["content"].as_str().expect("the failed tool_result carries its content string").to_string())
        .collect();
    assert!(
        errors.iter().any(|e| e.contains(phrase)),
        "expected a failed tool_result containing {phrase:?}, got: {errors:?}"
    );
}

#[tokio::test]
async fn create_dossier_flow_stamps_the_birth_row() {
    let mut forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Tool Flow Create Dossier")
                .root_user(mock::app_create())
                .root_assy("mock app create: run ended")
                .root_tools(["create_application"]),
        )
        .await;

    let created = forest.linked_apps("Tool Flow Create Dossier").await;
    assert_eq!(created.len(), 1, "the create arm links exactly the created app: {created:?}");
    let app_id = created[0].clone();
    forest.push_cleanup_app(app_id.clone());

    let row = app_row(&forest, &app_id).await;
    asserts::field(&row, "/company_name", &json!("Mock Co"));
    asserts::field(&row, "/job_title", &json!("Mock Role"));
    asserts::field(&row, "/action_state", &json!("to_apply"));
    asserts::field(&row, "/verdict_score", &json!(5.0));
    asserts::field(&row, "/company_score", &json!(5.0));
    asserts::field(&row, "/revision", &json!(1));
    asserts::field(&row, "/nudge_count", &json!(0));
    asserts::field(&row, "/date_last_activity", &json!(today_str()));
    assert_eq!(row["stage_screen"], Value::Null, "stages start NULL ('not yet reached')");
    assert_eq!(row["outcome"], Value::Null, "a live birth row carries no outcome");
}

#[tokio::test]
async fn create_dossier_dedup_rejects_second_identical_identity() {
    let forest = Forest::fresh().await;
    let pre = application_ids(&forest).await;
    let forest = forest
        .grow(
            TreeSpec::new("Dedup Create First")
                .root_user(mock::app_create())
                .root_assy("mock app create: run ended")
                .root_tools(["create_application"]),
        )
        .await;
    let first = forest.linked_apps("Dedup Create First").await;
    assert_eq!(first.len(), 1, "the first create links exactly one row: {first:?}");
    let forest = forest
        .grow(
            TreeSpec::new("Dedup Create Second")
                .root_user(mock::app_create())
                .root_assy("mock app create: run ended")
                .root_tools(["create_application"]),
        )
        .await;

    let (status, dup_conv) = get_parsed(
        &forest.client,
        &format!("{}/conversations/{}", forest.base_url, forest.name_to_id["Dedup Create Second"]),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    assert_loud_error(&dup_conv, "already exists");
    let dup_linked = forest.linked_apps("Dedup Create Second").await;
    assert!(dup_linked.is_empty(), "the rejected create links no row, got: {dup_linked:?}");

    let mut forest = forest;
    forest.push_cleanup_app(first[0].clone());
    let post = application_ids(&forest).await;
    let fresh: Vec<String> = post.into_iter().filter(|id| !pre.contains(id)).collect();
    assert_eq!(fresh.len(), 1, "exactly one row exists after the rejected duplicate: {fresh:?}");
}

#[tokio::test]
async fn progress_outcome_closes_and_stamps_the_trail() {
    let mut forest = Forest::fresh().await;
    let app_id = forest.seed_app(AppSeed::new("Flow Close Co")).await;
    let marker = mock::app_write(
        "update_progress",
        &json!({ "application_id": app_id, "activity_log_entry": "Rejection arrived", "outcome": "rejected" }),
    );
    let forest = forest
        .grow(
            TreeSpec::new("Tool Flow Outcome Closes")
                .root_user(marker)
                .root_assy("mock app write: run ended")
                .root_tools(["get_application", "update_progress"]),
        )
        .await;

    let row = app_row(&forest, &app_id).await;
    asserts::field(&row, "/action_state", &json!("closed"));
    asserts::field(&row, "/outcome", &json!("rejected"));
    assert_eq!(row["next_action"], Value::Null, "a terminal state carries no pending task");
    asserts::field(&row, "/revision", &json!(2));
    asserts::field(&row, "/date_first_response", &json!(today_str()));
    assert_eq!(
        row["activity_log"].as_str().expect("the required note stamped the activity log"),
        format!("[{}] Rejection arrived", today_str()),
        "the log reads oldest-first with a dated line"
    );

    let linked = forest.linked_apps("Tool Flow Outcome Closes").await;
    assert_eq!(linked, vec![app_id], "the progress arm links the touched app to this conversation");
}

#[tokio::test]
async fn progress_reopen_preserves_the_prior_outcome() {
    let mut forest = Forest::fresh().await;
    let app_id = forest.seed_app(AppSeed::new("Flow Reopen Co").action_state("closed").outcome("rejected")).await;
    let marker = mock::app_write(
        "update_progress",
        &json!({ "application_id": app_id, "activity_log_entry": "They actually replied", "action_state": "reopened" }),
    );
    let forest = forest
        .grow(
            TreeSpec::new("Tool Flow Reopen Preserves")
                .root_user(marker)
                .root_assy("mock app write: run ended")
                .root_tools(["get_application", "update_progress"]),
        )
        .await;

    let row = app_row(&forest, &app_id).await;
    asserts::field(&row, "/action_state", &json!("reopened"));
    asserts::field(&row, "/outcome", &json!("rejected"));
    asserts::field(&row, "/revision", &json!(2));
    assert_eq!(
        row["date_first_response"],
        Value::Null,
        "the reopen call carries no employer-side evidence params: the LOCKED predicate does not fire"
    );
}

#[tokio::test]
async fn progress_reopen_without_outcome_is_loud() {
    let mut forest = Forest::fresh().await;
    let app_id = forest.seed_app(AppSeed::new("Flow NoOutcome Co")).await;
    let marker = mock::app_write(
        "update_progress",
        &json!({ "application_id": app_id, "activity_log_entry": "Reopen probe", "action_state": "reopened" }),
    );
    let forest = forest
        .grow(
            TreeSpec::new("Tool Flow Reopen Loud")
                .root_user(marker)
                .root_assy("mock app write: run ended")
                .root_tools(["get_application", "update_progress"]),
        )
        .await;

    let conv = conv_value(&forest).await;
    assert_loud_error(&conv, "cannot be reopened");
    let row = app_row(&forest, &app_id).await;
    asserts::field(&row, "/revision", &json!(1));
    asserts::field(&row, "/action_state", &json!("to_apply"));
}

#[tokio::test]
async fn progress_close_without_outcome_is_loud() {
    let mut forest = Forest::fresh().await;
    let app_id = forest.seed_app(AppSeed::new("Flow CloseLoud Co")).await;
    let marker = mock::app_write(
        "update_progress",
        &json!({ "application_id": app_id, "activity_log_entry": "Close probe", "action_state": "closed" }),
    );
    let forest = forest
        .grow(
            TreeSpec::new("Tool Flow Close Loud")
                .root_user(marker)
                .root_assy("mock app write: run ended")
                .root_tools(["get_application", "update_progress"]),
        )
        .await;

    let conv = conv_value(&forest).await;
    assert_loud_error(&conv, "no terminal outcome on record");
    let row = app_row(&forest, &app_id).await;
    asserts::field(&row, "/revision", &json!(1));
    asserts::field(&row, "/action_state", &json!("to_apply"));
}

#[tokio::test]
async fn progress_live_state_forces_outcome_null() {
    let mut forest = Forest::fresh().await;
    let app_id = forest.seed_app(AppSeed::new("Flow Live Co").action_state("closed").outcome("rejected")).await;
    let marker = mock::app_write(
        "update_progress",
        &json!({ "application_id": app_id, "activity_log_entry": "They replied after all", "action_state": "our_turn" }),
    );
    let forest = forest
        .grow(
            TreeSpec::new("Tool Flow Live Forces Null")
                .root_user(marker)
                .root_assy("mock app write: run ended")
                .root_tools(["get_application", "update_progress"]),
        )
        .await;

    let row = app_row(&forest, &app_id).await;
    asserts::field(&row, "/action_state", &json!("our_turn"));
    assert_eq!(row["outcome"], Value::Null, "live states erase the outcome (the CHECK invariant)");
    asserts::field(&row, "/revision", &json!(2));
}

#[tokio::test]
async fn create_closed_without_outcome_surfaces_raw_check_error() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // Direct HTTP path: no tool-layer state math here, so the lifecycle CHECK rejects and raw SQLite text surfaces verbatim.
    let seed = AppSeed::new("Flow Check Co").action_state("closed"); // no outcome
    let (status, text) = post_json_status(&client, &format!("{base_url}/applications"), &seed.body()).await;
    asserts::status(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(text.contains("CHECK constraint failed"), "the raw CHECK violation must surface verbatim: {text}");
}

#[tokio::test]
async fn edit_job_details_sparse_patch_sets_and_clears() {
    let mut forest = Forest::fresh().await;
    let app_id = forest.seed_app(AppSeed::new("Flow Edit Co")).await;
    let marker = mock::app_write(
        "edit_job_details",
        &json!({ "application_id": app_id, "location": "Berlin", "normalized_role": null }),
    );
    let forest = forest
        .grow(
            TreeSpec::new("Tool Flow Edit Sparse")
                .root_user(marker)
                .root_assy("mock app write: run ended")
                .root_tools(["get_application", "edit_job_details"]),
        )
        .await;

    let row = app_row(&forest, &app_id).await;
    asserts::field(&row, "/location", &json!("Berlin"));
    assert_eq!(row["normalized_role"], Value::Null, "an explicit null clears the column");
    asserts::field(&row, "/revision", &json!(2));
    assert_eq!(row["activity_log"], Value::Null, "no note supplied: no log line, no stamp change");

    let linked = forest.linked_apps("Tool Flow Edit Sparse").await;
    assert_eq!(linked, vec![app_id], "the edit arm links the touched app to this conversation");
}

#[tokio::test]
async fn edit_job_details_noop_does_not_bump_revision() {
    let mut forest = Forest::fresh().await;
    let app_id = forest.seed_app(AppSeed::new("Flow Noop Co")).await;
    let marker = mock::app_write("edit_job_details", &json!({ "application_id": app_id }));
    let forest = forest
        .grow(
            TreeSpec::new("Tool Flow Edit Noop")
                .root_user(marker)
                .root_assy("mock app write: run ended")
                .root_tools(["get_application", "edit_job_details"]),
        )
        .await;

    let row = app_row(&forest, &app_id).await;
    asserts::field(&row, "/revision", &json!(1));
    asserts::field(&row, "/location", &json!("Seed City"));
}

#[tokio::test]
async fn update_progress_unknown_field_is_loudly_rejected() {
    let mut forest = Forest::fresh().await;
    let app_id = forest.seed_app(AppSeed::new("Flow Unknown Co")).await;
    let marker = mock::app_write(
        "update_progress",
        &json!({ "application_id": app_id, "activity_log_entry": "probe", "company_name": "Sneaky Co" }),
    );
    let forest = forest
        .grow(
            TreeSpec::new("Tool Flow Unknown Field")
                .root_user(marker)
                .root_assy("mock app write: run ended")
                .root_tools(["get_application", "update_progress"]),
        )
        .await;

    let conv = conv_value(&forest).await;
    assert_loud_error(&conv, "unknown field `company_name`");
    let row = app_row(&forest, &app_id).await;
    asserts::field(&row, "/revision", &json!(1));
}
