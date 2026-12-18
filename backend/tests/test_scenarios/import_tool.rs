//! The `import_application` tool dispatches through the public API: mock-scripted
//! conversation -> tool loop -> HTTP row state. The mock seam (testkit
//! `mock::app_import`, `[MOCK_APP_IMPORT:{json}]`) is balanced-brace scanned,
//! so the input object survives verbatim. Import and create share one write
//! path (tools.rs): birth rows must be indistinguishable.

use reqwest::StatusCode;
use serde_json::{json, Value};

use crate::testkit::{asserts, get_parsed, mock, Forest, ForestGrow, TreeSpec};

/// Complete `import_application` input: every field the tool layer presence-checks.
fn valid_import_input(company_name: &str) -> String {
    json!({
        "company_name": company_name,
        "job_title": "Imported Role",
        "action_state": "to_apply",
        "discovery_source": "other",
        "verdict_score": 5.0,
        "company_score": 5.0,
        "boilerplate": "medium",
        "integrity": "mixed",
        "energy_draw": "medium",
        "normalized_role": "imported role",
        "seniority": "general",
        "work_arrangement": "remote",
        "employment_type": "full_time",
        "location": "Import City",
        "job_description_text": "Imported JD text",
    })
    .to_string()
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

fn key_set(row: &Value) -> std::collections::BTreeSet<String> {
    row.as_object().unwrap_or_else(|| panic!("the application row is a JSON object: {row}")).keys().cloned().collect()
}

#[tokio::test]
async fn test_import_application_dispatch_creates_one_row_per_call() {
    // "One row per call" is exercised across two conversations: the mock seam
    // echoes (rather than re-emits a ToolUse) once a run already carries tool
    // results, so a single conversation cannot script two import calls.
    let forest = Forest::fresh().await;
    let forest = forest
        .grow(
            TreeSpec::new("Import Dispatch One")
                .root_user(mock::app_import(&valid_import_input("Import One Co")))
                .root_assy("mock app import: run ended")
                .root_tools(["import_application"]),
        )
        .await;
    let mut forest = forest
        .grow(
            TreeSpec::new("Import Dispatch Two")
                .root_user(mock::app_import(&valid_import_input("Import Two Co")))
                .root_assy("mock app import: run ended")
                .root_tools(["import_application"]),
        )
        .await;

    let one = forest.linked_apps("Import Dispatch One").await;
    let two = forest.linked_apps("Import Dispatch Two").await;
    assert_eq!(one.len(), 1, "the first import call links exactly one application row: {one:?}");
    assert_eq!(two.len(), 1, "the second import call links exactly one application row: {two:?}");
    assert_ne!(one[0], two[0], "the two calls must create distinct rows");

    for (app_ids, company) in [(&one, "Import One Co"), (&two, "Import Two Co")] {
        forest.push_cleanup_app(app_ids[0].clone());
        let row = app_row(&forest, &app_ids[0]).await;
        asserts::field(&row, "/company_name", &json!(company));
        asserts::field(&row, "/job_title", &json!("Imported Role"));
        asserts::field(&row, "/action_state", &json!("to_apply"));
        asserts::field(&row, "/revision", &json!(1));
        asserts::field(&row, "/nudge_count", &json!(0));
        assert_eq!(row["stage_screen"], Value::Null, "stages start NULL ('not yet reached')");
        assert_eq!(row["outcome"], Value::Null, "a live birth row carries no outcome");
    }
}

#[tokio::test]
async fn test_import_application_invalid_input_surfaces_raw_validation_error() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Import Invalid Input")
                .root_user(mock::app_import("{}"))
                .root_assy("mock app import: run ended")
                .root_tools(["import_application"]),
        )
        .await;

    let conv = conv_value(&forest).await;
    assert_loud_error(&conv, "import_application: invalid input: missing field `company_name`");

    let linked = forest.linked_apps("Import Invalid Input").await;
    assert!(linked.is_empty(), "a validation-rejected import must not create a row, got: {linked:?}");
}

#[tokio::test]
async fn test_import_row_is_indistinguishable_from_create_row() {
    // import_application shares create_application's write path, so birth rows must be identical.
    let forest = Forest::fresh().await;
    let forest = forest
        .grow(
            TreeSpec::new("Import Provenance Import")
                .root_user(mock::app_import(&valid_import_input("Prov Import Co")))
                .root_assy("mock app import: run ended")
                .root_tools(["import_application"]),
        )
        .await;
    let mut forest = forest
        .grow(
            TreeSpec::new("Import Provenance Create")
                .root_user(mock::app_create())
                .root_assy("mock app create: run ended")
                .root_tools(["create_application"]),
        )
        .await;

    let imported = forest.linked_apps("Import Provenance Import").await;
    let created = forest.linked_apps("Import Provenance Create").await;
    assert_eq!(imported.len(), 1, "the import call links exactly one row: {imported:?}");
    assert_eq!(created.len(), 1, "the create call links exactly one row: {created:?}");

    for app_id in imported.iter().chain(created.iter()) {
        forest.push_cleanup_app(app_id.clone());
    }

    let import_row = app_row(&forest, &imported[0]).await;
    let create_row = app_row(&forest, &created[0]).await;

    assert_eq!(
        key_set(&import_row),
        key_set(&create_row),
        "the import row must carry exactly the create row's column set"
    );
    asserts::field(&import_row, "/revision", &json!(1));
    asserts::field(&create_row, "/revision", &json!(1));
    assert_eq!(import_row["stage_screen"], Value::Null, "stages start NULL on both write paths");
    assert_eq!(create_row["stage_screen"], Value::Null);
    assert_eq!(import_row["outcome"], Value::Null);
    assert_eq!(create_row["outcome"], Value::Null);
}
