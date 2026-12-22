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
        "identity_class": {
            "company_name": company_name,
            "job_title": "Imported Role",
            "normalized_role": "imported role",
            "seniority": "general",
            "work_arrangement": "remote",
            "employment_type": "full_time",
        },
        "posting": {
            "location": "Import City",
            "job_description_text": "Imported JD text",
        },
        "prep": {
            "discovery_source": "other",
        },
        "journey": {
            "action_state": "to_apply",
        },
        "assessment": {
            "verdict_score": 5.0,
            "company_score": 5.0,
            "boilerplate": "medium",
            "integrity": "mixed",
            "energy_draw": "medium",
        },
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

async fn list_app_row(forest: &Forest, app_id: &str) -> Value {
    let (status, list) = get_parsed(&forest.client, &format!("{}/applications", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    list.as_array()
        .expect("the applications list is an array")
        .iter()
        .find(|item| item["id"].as_str() == Some(app_id))
        .cloned()
        .unwrap_or(Value::Null)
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

async fn application_ids(forest: &Forest) -> std::collections::BTreeSet<String> {
    let (status, list) = get_parsed(&forest.client, &format!("{}/applications", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    list.as_array()
        .expect("the applications list is an array")
        .iter()
        .filter_map(|item| item["id"].as_str().map(str::to_string))
        .collect()
}

/// The integration suite runs with --test-threads=1, so this id-set diff is
/// race-free; the company-name filter keeps other writers' rows out.
async fn grown_rows(before: &std::collections::BTreeSet<String>, forest: &Forest, company_name: &str) -> Vec<String> {
    let after = application_ids(forest).await;
    let mut fresh: Vec<String> = after.into_iter().filter(|id| !before.contains(id)).collect();
    fresh.sort();
    let mut mine = Vec::new();
    for id in fresh {
        let row = app_row(forest, &id).await;
        if row["company_name"] == json!(company_name) {
            mine.push(id);
        }
    }
    mine
}

#[tokio::test]
async fn test_import_application_dispatch_creates_one_row_per_call() {
    // "One row per call" is exercised across two conversations: the mock seam
    // echoes (rather than re-emits a ToolUse) once a run already carries tool
    // results, so a single conversation cannot script two import calls.
    let forest = Forest::fresh().await;
    let pre_one = application_ids(&forest).await;
    let forest = forest
        .grow(
            TreeSpec::new("Import Dispatch One")
                .root_user(mock::app_import(&valid_import_input("Import One Co")))
                .root_assy("mock app import: run ended")
                .root_tools(["import_application"]),
        )
        .await;
    let pre_two = application_ids(&forest).await;
    let mut forest = forest
        .grow(
            TreeSpec::new("Import Dispatch Two")
                .root_user(mock::app_import(&valid_import_input("Import Two Co")))
                .root_assy("mock app import: run ended")
                .root_tools(["import_application"]),
        )
        .await;

    let linked_one = forest.linked_apps("Import Dispatch One").await;
    let linked_two = forest.linked_apps("Import Dispatch Two").await;
    assert!(linked_one.is_empty(), "the bulk import writes no conversation link, got: {linked_one:?}");
    assert!(linked_two.is_empty(), "the bulk import writes no conversation link, got: {linked_two:?}");

    let one = grown_rows(&pre_one, &forest, "Import One Co").await;
    let two = grown_rows(&pre_two, &forest, "Import Two Co").await;
    assert_eq!(one.len(), 1, "the first import call creates exactly one application row: {one:?}");
    assert_eq!(two.len(), 1, "the second import call creates exactly one application row: {two:?}");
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
async fn test_import_application_empty_payload_hits_the_db_not_null_wall() {
    let forest = Forest::fresh().await;
    let pre = application_ids(&forest).await;
    let forest = forest
        .grow(
            TreeSpec::new("Import Invalid Input")
                .root_user(mock::app_import("{}"))
                .root_assy("mock app import: run ended")
                .root_tools(["import_application"]),
        )
        .await;

    let conv = conv_value(&forest).await;
    assert_loud_error(&conv, "Database error");
    assert_loud_error(&conv, "company_name");

    let linked = forest.linked_apps("Import Invalid Input").await;
    assert!(linked.is_empty(), "a DB-wall-rejected import must not create a row, got: {linked:?}");
    let post = application_ids(&forest).await;
    assert!(post.is_subset(&pre), "a DB-wall-rejected import must not create a row: {post:?}");
}

fn group(pairs: &[(&str, Value)]) -> Value {
    let mut map = serde_json::Map::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value.clone());
    }
    Value::Object(map)
}

fn full_wire_input(company_name: &str) -> Value {
    // A single `json!` literal for the whole wire object exhausts the macro's
    // recursion limit, so build each group object from a pair list instead.
    let mut wire = serde_json::Map::new();
    let groups: [(&str, &[(&str, Value)]); 8] = [
        (
            "identity_class",
            &[
                ("company_name", json!(company_name)),
                ("job_title", json!("Full Wire Role")),
                ("normalized_role", json!("full wire role")),
                ("seniority", json!("mid")),
                ("work_arrangement", json!("hybrid")),
                ("employment_type", json!("contract")),
                ("industry", json!("widgets")),
                ("company_size", json!("11-50")),
            ],
        ),
        (
            "posting",
            &[
                ("job_description_text", json!("full wire JD text")),
                ("job_posting_url", json!("https://example.com/job/full-wire-1")),
                ("date_posted", json!("2024-03-05")),
                ("applicants", json!(42)),
                ("commute_minutes", json!(30)),
                ("compensation_listed", json!("yes")),
                ("location", json!("Wire City")),
            ],
        ),
        (
            "prep",
            &[
                ("discovery_source", json!("indeed")),
                ("application_method", json!("ats_portal")),
                ("referral_contact", json!("wired ref")),
                ("resume_version", json!("v3")),
                ("cover_letter_type", json!("tailored")),
                ("work_sample_sent", json!("yes")),
                ("prep_time_minutes", json!(15)),
                ("trial_minutes_spent", json!(90)),
            ],
        ),
        (
            "journey",
            &[
                ("action_state", json!("their_turn")),
                ("next_action", json!("await their turn")),
                ("date_applied", json!("2024-03-10")),
                ("date_first_response", json!("2024-03-12")),
            ],
        ),
        (
            "stages",
            &[
                ("stage_screen", json!("scheduled")),
                ("stage_interview_1", json!("passed")),
                ("stage_interview_2", json!("not_applicable")),
                ("stage_interview_3", json!("not_applicable")),
                ("stage_trial", json!("scheduled")),
            ],
        ),
        (
            "ending_vibe",
            &[
                ("rejection_reason_enum", json!("salary_mismatch")),
                ("rejection_wording", json!("polite no")),
                ("offer_details", json!("none yet")),
                ("interview_key_takeaway", json!("clear comp story")),
                ("vibe_user_to_company_score", json!(7.5)),
                ("vibe_company_to_user_score", json!(6.5)),
            ],
        ),
        (
            "assessment",
            &[
                ("verdict_score", json!(8.0)),
                ("company_score", json!(7.0)),
                ("boilerplate", json!("low")),
                ("integrity", json!("performed")),
                ("energy_draw", json!("high")),
            ],
        ),
        (
            "stamps",
            &[
                ("created_at", json!("2020-01-02")),
                ("date_last_activity", json!("2024-03-15")),
                ("nudge_count", json!(2)),
                ("date_last_nudge", json!("2024-03-14")),
            ],
        ),
    ];
    for (group_name, pairs) in groups {
        wire.insert(group_name.to_string(), group(pairs));
    }
    Value::Object(wire)
}

#[tokio::test]
async fn test_import_application_full_wire_shape_lands_verbatim() {
    let forest = Forest::fresh().await;
    let pre = application_ids(&forest).await;
    let forest = forest
        .grow(
            TreeSpec::new("Import Full Wire")
                .root_user(mock::app_import(&full_wire_input("Full Wire Co").to_string()))
                .root_assy("mock app import: run ended")
                .root_tools(["import_application"]),
        )
        .await;

    let linked = forest.linked_apps("Import Full Wire").await;
    assert!(linked.is_empty(), "the bulk import writes no conversation link, got: {linked:?}");
    let created = grown_rows(&pre, &forest, "Full Wire Co").await;
    assert_eq!(created.len(), 1, "the import creates exactly one row: {created:?}");
    let mut forest = forest;
    forest.push_cleanup_app(created[0].clone());

    let row = app_row(&forest, &created[0]).await;
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();

    for (pointer, expected) in [
        ("/company_name", json!("Full Wire Co")),
        ("/job_title", json!("Full Wire Role")),
        ("/normalized_role", json!("full wire role")),
        ("/seniority", json!("mid")),
        ("/work_arrangement", json!("hybrid")),
        ("/employment_type", json!("contract")),
        ("/industry", json!("widgets")),
        ("/company_size", json!("11-50")),
        ("/job_description_text", json!("full wire JD text")),
        ("/job_posting_url", json!("https://example.com/job/full-wire-1")),
        ("/date_posted", json!("2024-03-05")),
        ("/applicants", json!(42)),
        ("/commute_minutes", json!(30)),
        ("/compensation_listed", json!("yes")),
        ("/location", json!("Wire City")),
        ("/discovery_source", json!("indeed")),
        ("/application_method", json!("ats_portal")),
        ("/referral_contact", json!("wired ref")),
        ("/resume_version", json!("v3")),
        ("/cover_letter_type", json!("tailored")),
        ("/work_sample_sent", json!("yes")),
        ("/prep_time_minutes", json!(15)),
        ("/trial_effort_minutes", json!(90)),
        ("/action_state", json!("their_turn")),
        ("/next_action", json!("await their turn")),
        ("/date_applied", json!("2024-03-10")),
        ("/date_first_response", json!("2024-03-12")),
        ("/stage_screen", json!("scheduled")),
        ("/stage_interview_1", json!("passed")),
        ("/stage_interview_2", json!("not_applicable")),
        ("/stage_interview_3", json!("not_applicable")),
        ("/stage_trial", json!("scheduled")),
        ("/rejection_reason_enum", json!("salary_mismatch")),
        ("/rejection_wording", json!("polite no")),
        ("/offer_details", json!("none yet")),
        ("/interview_key_takeaway", json!("clear comp story")),
        ("/vibe_user_to_company_score", json!(7.5)),
        ("/vibe_company_to_user_score", json!(6.5)),
        ("/verdict_score", json!(8.0)),
        ("/company_score", json!(7.0)),
        ("/boilerplate", json!("low")),
        ("/integrity", json!("performed")),
        ("/energy_draw", json!("high")),
        ("/date_last_activity", json!("2024-03-15")),
        ("/nudge_count", json!(2)),
        ("/date_last_nudge", json!("2024-03-14")),
        ("/activity_log", json!(format!("[{today}] imported"))),
        ("/revision", json!(1)),
        ("/outcome", Value::Null),
    ] {
        asserts::field(&row, pointer, &expected);
    }

    let (status, list) = get_parsed(&forest.client, &format!("{}/applications", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    let list_item = list
        .as_array()
        .expect("the applications list is an array")
        .iter()
        .find(|item| item["id"].as_str() == Some(created[0].as_str()))
        .expect("the imported row appears in the application list");
    let created_at = list_item["created_at"].as_str().expect("the list item carries created_at");
    assert!(created_at.contains("2020-01-02"), "the backdated created_at lands verbatim: {created_at:?}");
    assert!(
        row.get("trial_minutes_spent").is_none(),
        "the wire name trial_minutes_spent maps to the trial_effort_minutes column, not a same-named one"
    );

    let results = tool_result_blocks(&conv_value(&forest).await);
    assert_eq!(results.len(), 1, "exactly one tool_result: {results:?}");
    let content = results[0]["content"].as_str().expect("the tool result content");
    let lines: Vec<&str> = content.split('\n').collect();
    assert_eq!(lines.len(), 2, "a clean import produces exactly 2 result lines (header + record JSON): {content:?}");
    assert_eq!(
        lines[0],
        format!("@@jd-app {} write observed:1", created[0]),
        "the header names the row and revision: {content:?}"
    );
    let record: Value = serde_json::from_str(lines[1]).expect("the last line is the record JSON");
    assert_eq!(record["id"], json!(created[0]), "the record JSON is the written row");
    assert_eq!(record["company_name"], json!("Full Wire Co"));
}

#[tokio::test]
async fn test_import_application_coalescer_reports_each_transformation() {
    let forest = Forest::fresh().await;
    let pre = application_ids(&forest).await;
    let forest = forest
        .grow(
            TreeSpec::new("Import Coalesce")
                .root_user(mock::app_import(
                    &json!({
                        "identity_class": {
                            "company_name": "Coalesce Co",
                            "job_title": "Coalesce Role",
                            "company_size": "9 billion",
                            "seniority": "  Mid ",
                        },
                        "journey": {
                            "action_state": "to_apply",
                        },
                        "prep": {
                            "discovery_source": "LinkedIn",
                        },
                        "posting": {
                            "date_posted": "2024/03/05",
                            "applicants": "42",
                        },
                    })
                    .to_string(),
                ))
                .root_assy("mock app import: run ended")
                .root_tools(["import_application"]),
        )
        .await;

    let linked = forest.linked_apps("Import Coalesce").await;
    assert!(linked.is_empty(), "the bulk import writes no conversation link, got: {linked:?}");
    let created = grown_rows(&pre, &forest, "Coalesce Co").await;
    assert_eq!(created.len(), 1, "the coalesced import creates exactly one row: {created:?}");
    let mut forest = forest;
    forest.push_cleanup_app(created[0].clone());

    let results = tool_result_blocks(&conv_value(&forest).await);
    assert_eq!(results.len(), 1, "exactly one tool_result: {results:?}");
    let content = results[0]["content"].as_str().expect("the tool result content");
    let coalesced: std::collections::BTreeSet<&str> =
        content.split('\n').filter(|l| l.starts_with("[coalesced]")).collect();
    for expected in [
        "[coalesced] discovery_source: 'LinkedIn' -> 'linkedin' (enum-fold)",
        "[coalesced] company_size: '9 billion' -> 'unknown' (enum-catch-all)",
        "[coalesced] date_posted: '2024/03/05' -> '2024-03-05' (date-normalized)",
        "[coalesced] applicants: '42' -> '42' (numeric-coerced)",
        "[coalesced] seniority: '  Mid ' -> 'mid' (enum-fold)",
    ] {
        assert!(coalesced.contains(expected), "expected the coalesced line {expected:?}, got: {coalesced:?}");
    }
    assert_eq!(coalesced.len(), 5, "exactly five transformations are reported: {coalesced:?}");

    let row = app_row(&forest, &created[0]).await;
    asserts::field(&row, "/discovery_source", &json!("linkedin"));
    asserts::field(&row, "/company_size", &json!("unknown"));
    asserts::field(&row, "/date_posted", &json!("2024-03-05"));
    asserts::field(&row, "/applicants", &json!(42));
    asserts::field(&row, "/seniority", &json!("mid"));
}

#[tokio::test]
async fn test_import_application_coalescer_hard_rejects_ambiguity() {
    let forest = Forest::fresh().await;
    let pre = application_ids(&forest).await;
    let forest = forest
        .grow(
            TreeSpec::new("Import Coalesce Reject")
                .root_user(mock::app_import(
                    &json!({
                        "identity_class": {
                            "company_name": "Reject Co",
                            "job_title": "Reject Role",
                            "seniority": "wizard",
                            "bogus_leaf": 1,
                        },
                        "journey": {
                            "action_state": "to_apply",
                        },
                        "posting": {
                            "date_posted": "12/11/26",
                        },
                        "bogus_field": "x",
                    })
                    .to_string(),
                ))
                .root_assy("mock app import: run ended")
                .root_tools(["import_application"]),
        )
        .await;

    let conv = conv_value(&forest).await;
    assert_loud_error(&conv, "import_application: input rejected (4 problem(s)):");
    assert_loud_error(&conv, "field 'seniority': value 'wizard' is not one of");
    assert_loud_error(&conv, "this enum has no catch-all, so the value is refused rather than guessed");
    assert_loud_error(&conv, "field 'date_posted': date '12/11/26' is an ambiguous numeric date");
    assert_loud_error(&conv, "unknown group 'bogus_field': the import wire shape is eight group objects");
    assert_loud_error(&conv, "unknown field 'bogus_leaf' in group 'identity_class'");

    let linked = forest.linked_apps("Import Coalesce Reject").await;
    assert!(linked.is_empty(), "a hard-rejected import must not create a row, got: {linked:?}");
    let post = application_ids(&forest).await;
    assert!(post.is_subset(&pre), "a hard-rejected import must not create a row: {post:?}");
}

#[tokio::test]
async fn test_import_application_closed_state_requires_outcome_db_check_wall() {
    let forest = Forest::fresh().await;
    let pre = application_ids(&forest).await;
    let forest = forest
        .grow(
            TreeSpec::new("Import Closed No Outcome")
                .root_user(mock::app_import(
                    &json!({
                        "identity_class": {
                            "company_name": "Closed Wall Co",
                            "job_title": "Closed Wall Role",
                        },
                        "journey": {
                            "action_state": "closed",
                        },
                    })
                    .to_string(),
                ))
                .root_assy("mock app import: run ended")
                .root_tools(["import_application"]),
        )
        .await;
    let forest = forest
        .grow(
            TreeSpec::new("Import Closed With Outcome")
                .root_user(mock::app_import(
                    &json!({
                        "identity_class": {
                            "company_name": "Closed Pass Co",
                            "job_title": "Closed Pass Role",
                        },
                        "journey": {
                            "action_state": "closed",
                            "outcome": "rejected",
                        },
                    })
                    .to_string(),
                ))
                .root_assy("mock app import: run ended")
                .root_tools(["import_application"]),
        )
        .await;

    let wall_conv = conv_value(&forest).await;
    assert_loud_error(&wall_conv, "CHECK constraint failed");

    let wall_linked = forest.linked_apps("Import Closed No Outcome").await;
    assert!(wall_linked.is_empty(), "the CHECK-walled import must not create a row, got: {wall_linked:?}");

    let pass_linked = forest.linked_apps("Import Closed With Outcome").await;
    assert!(pass_linked.is_empty(), "the bulk import writes no conversation link, got: {pass_linked:?}");
    let pass_created = grown_rows(&pre, &forest, "Closed Pass Co").await;
    assert_eq!(pass_created.len(), 1, "closed-with-outcome passes the CHECK and creates one row: {pass_created:?}");
    let mut forest = forest;
    forest.push_cleanup_app(pass_created[0].clone());
    let row = app_row(&forest, &pass_created[0]).await;
    asserts::field(&row, "/action_state", &json!("closed"));
    asserts::field(&row, "/outcome", &json!("rejected"));
}

#[tokio::test]
async fn test_import_dedup_rejects_second_identical_identity() {
    let forest = Forest::fresh().await;
    let pre = application_ids(&forest).await;
    let forest = forest
        .grow(
            TreeSpec::new("Dedup Import First")
                .root_user(mock::app_import(&valid_import_input("Dedup Co")))
                .root_assy("mock app import: run ended")
                .root_tools(["import_application"]),
        )
        .await;
    let forest = forest
        .grow(
            TreeSpec::new("Dedup Import Second")
                .root_user(mock::app_import(&valid_import_input("Dedup Co")))
                .root_assy("mock app import: run ended")
                .root_tools(["import_application"]),
        )
        .await;

    let created = grown_rows(&pre, &forest, "Dedup Co").await;
    assert_eq!(created.len(), 1, "the duplicate-identity import is rejected; exactly one row exists: {created:?}");
    let mut forest = forest;
    forest.push_cleanup_app(created[0].clone());

    let (status, dup_conv) = get_parsed(
        &forest.client,
        &format!("{}/conversations/{}", forest.base_url, forest.name_to_id["Dedup Import Second"]),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    assert_loud_error(&dup_conv, "already exists");
}

#[tokio::test]
async fn test_import_dedup_is_case_sensitive_exact_match() {
    let forest = Forest::fresh().await;
    let pre = application_ids(&forest).await;
    let forest = forest
        .grow(
            TreeSpec::new("Dedup Case Upper")
                .root_user(mock::app_import(&valid_import_input("Case Dedup Co")))
                .root_assy("mock app import: run ended")
                .root_tools(["import_application"]),
        )
        .await;
    let forest = forest
        .grow(
            TreeSpec::new("Dedup Case Lower")
                .root_user(mock::app_import(&valid_import_input("case dedup co")))
                .root_assy("mock app import: run ended")
                .root_tools(["import_application"]),
        )
        .await;

    let upper = grown_rows(&pre, &forest, "Case Dedup Co").await;
    let lower = grown_rows(&pre, &forest, "case dedup co").await;
    assert_eq!(upper.len(), 1, "the differently-cased identity creates its own row: {upper:?}");
    assert_eq!(lower.len(), 1, "the differently-cased identity creates its own row: {lower:?}");
    let mut forest = forest;
    forest.push_cleanup_app(upper[0].clone());
    forest.push_cleanup_app(lower[0].clone());
}

#[tokio::test]
async fn test_import_created_at_clamps_to_applied_and_falls_back_to_it() {
    let forest = Forest::fresh().await;
    let pre = application_ids(&forest).await;
    let forest = forest
        .grow(
            TreeSpec::new("Clamp Coalesce")
                .root_user(mock::app_import(
                    &json!({
                        "identity_class": {
                            "company_name": "Clamp Co",
                            "job_title": "Clamp Role",
                        },
                        "journey": {
                            "action_state": "to_apply",
                            "date_applied": "2024-03-10",
                        },
                        "stamps": {
                            "created_at": "2024-03-20",
                        },
                    })
                    .to_string(),
                ))
                .root_assy("mock app import: run ended")
                .root_tools(["import_application"]),
        )
        .await;
    let forest = forest
        .grow(
            TreeSpec::new("Fallback Coalesce")
                .root_user(mock::app_import(
                    &json!({
                        "identity_class": {
                            "company_name": "Fallback Co",
                            "job_title": "Fallback Role",
                        },
                        "journey": {
                            "action_state": "to_apply",
                            "date_applied": "2024-03-10",
                        },
                    })
                    .to_string(),
                ))
                .root_assy("mock app import: run ended")
                .root_tools(["import_application"]),
        )
        .await;

    let clamped = grown_rows(&pre, &forest, "Clamp Co").await;
    assert_eq!(clamped.len(), 1, "the clamped import creates exactly one row: {clamped:?}");
    let fallback = grown_rows(&pre, &forest, "Fallback Co").await;
    assert_eq!(fallback.len(), 1, "the fallback import creates exactly one row: {fallback:?}");
    let mut forest = forest;
    forest.push_cleanup_app(clamped[0].clone());
    forest.push_cleanup_app(fallback[0].clone());

    let clamp_row = list_app_row(&forest, &clamped[0]).await;
    assert!(
        clamp_row["created_at"].as_str().expect("created_at").starts_with("2024-03-10"),
        "created_at is clamped to date_applied: {}",
        clamp_row["created_at"]
    );
    let fallback_row = list_app_row(&forest, &fallback[0]).await;
    assert!(
        fallback_row["created_at"].as_str().expect("created_at").starts_with("2024-03-10"),
        "an omitted created_at falls back to date_applied: {}",
        fallback_row["created_at"]
    );

    let clamp_conv = conv_value(&forest).await;
    let clamp_results = tool_result_blocks(&clamp_conv);
    assert_eq!(clamp_results.len(), 1, "exactly one tool_result: {clamp_results:?}");
    let content = clamp_results[0]["content"].as_str().expect("the tool result content");
    assert!(
        content.contains("[coalesced] created_at: '2024-03-20' -> '2024-03-10' (date-clamped)"),
        "the clamp reports through the coalescer: {content:?}"
    );
}

#[tokio::test]
async fn test_import_created_at_without_applied_falls_back_to_now() {
    let forest = Forest::fresh().await;
    let pre = application_ids(&forest).await;
    let forest = forest
        .grow(
            TreeSpec::new("Stamp Now Coalesce")
                .root_user(mock::app_import(
                    &json!({
                        "identity_class": {
                            "company_name": "Stamp Now Co",
                            "job_title": "Stamp Now Role",
                        },
                        "journey": {
                            "action_state": "to_apply",
                        },
                    })
                    .to_string(),
                ))
                .root_assy("mock app import: run ended")
                .root_tools(["import_application"]),
        )
        .await;

    let created = grown_rows(&pre, &forest, "Stamp Now Co").await;
    assert_eq!(created.len(), 1, "the stamp-now import creates exactly one row: {created:?}");
    let mut forest = forest;
    forest.push_cleanup_app(created[0].clone());

    let row = list_app_row(&forest, &created[0]).await;
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    assert!(
        row["created_at"].as_str().expect("created_at").starts_with(&today),
        "with no date_applied, created_at falls back to now: {}",
        row["created_at"]
    );
}

#[tokio::test]
async fn test_import_activity_log_entry_lands_dated_below_the_import_seed() {
    let forest = Forest::fresh().await;
    let pre = application_ids(&forest).await;
    let wire = json!({
        "identity_class": {
            "company_name": "Note Co",
            "job_title": "Note Role",
        },
        "journey": {
            "action_state": "to_apply",
        },
        "stamps": {
            "activity_log_entry": "referred by a colleague",
        },
    });
    let forest = forest
        .grow(
            TreeSpec::new("Note Import")
                .root_user(mock::app_import(&wire.to_string()))
                .root_assy("mock app import: run ended")
                .root_tools(["import_application"]),
        )
        .await;

    let created = grown_rows(&pre, &forest, "Note Co").await;
    assert_eq!(created.len(), 1, "the noted import creates exactly one row: {created:?}");
    let mut forest = forest;
    forest.push_cleanup_app(created[0].clone());

    let row = app_row(&forest, &created[0]).await;
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    asserts::field(&row, "/activity_log", &json!(format!("[{today}] imported\n[{today}] referred by a colleague")));
}

#[tokio::test]
async fn test_import_row_is_indistinguishable_from_create_row() {
    // import_application shares create_application's write path, so birth rows must be identical.
    let forest = Forest::fresh().await;
    let pre = application_ids(&forest).await;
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

    let unlinked_import = forest.linked_apps("Import Provenance Import").await;
    assert!(unlinked_import.is_empty(), "the bulk import writes no conversation link, got: {unlinked_import:?}");
    let created = forest.linked_apps("Import Provenance Create").await;
    assert_eq!(created.len(), 1, "the create call links exactly one row: {created:?}");
    let imported = grown_rows(&pre, &forest, "Prov Import Co").await;
    assert_eq!(imported.len(), 1, "the import call creates exactly one row: {imported:?}");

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

#[tokio::test]
async fn test_import_application_partial_payload_lands_a_real_row() {
    let forest = Forest::fresh().await;
    let pre = application_ids(&forest).await;
    let forest = forest
        .grow(
            TreeSpec::new("Partial Ingest")
                .root_user(mock::app_import(
                    &json!({
                        "identity_class": {
                            "company_name": "Partial Co",
                            "job_title": "Partial Role",
                        },
                        "journey": {
                            "action_state": "to_apply",
                        },
                    })
                    .to_string(),
                ))
                .root_assy("mock app import: run ended")
                .root_tools(["import_application"]),
        )
        .await;

    let created = grown_rows(&pre, &forest, "Partial Co").await;
    assert_eq!(created.len(), 1, "the partial-payload ingest creates exactly one real row: {created:?}");
    let mut forest = forest;
    forest.push_cleanup_app(created[0].clone());

    let conv = conv_value(&forest).await;
    let results = tool_result_blocks(&conv);
    assert_eq!(results.len(), 1, "exactly one tool_result: {results:?}");
    let content = results[0]["content"].as_str().expect("the tool result carries its content string");
    assert!(
        content.starts_with(&format!("@@jd-app {} write observed:1", created[0])),
        "the tool result returns the created id in its write-observation marker: {content}"
    );

    let row = app_row(&forest, &created[0]).await;
    asserts::field(&row, "/company_name", &json!("Partial Co"));
    asserts::field(&row, "/job_title", &json!("Partial Role"));
    asserts::field(&row, "/action_state", &json!("to_apply"));
    asserts::field(&row, "/revision", &json!(1));
    asserts::field(&row, "/nudge_count", &json!(0));
    assert_eq!(row["discovery_source"], Value::Null, "omitted groups stay NULL until enrichment");
    assert_eq!(row["location"], Value::Null);
    assert_eq!(row["verdict_score"], Value::Null);
    assert_eq!(row["stage_screen"], Value::Null);
}

#[tokio::test]
async fn test_import_application_created_ids_address_enrichment() {
    let forest = Forest::fresh().await;
    let pre = application_ids(&forest).await;
    let forest = forest
        .grow(
            TreeSpec::new("Enrich Ingest")
                .root_user(mock::app_import(
                    &json!({
                        "identity_class": {
                            "company_name": "Enrich Co",
                            "job_title": "Enrich Role",
                        },
                        "journey": {
                            "action_state": "to_apply",
                        },
                    })
                    .to_string(),
                ))
                .root_assy("mock app import: run ended")
                .root_tools(["import_application"]),
        )
        .await;

    let created = grown_rows(&pre, &forest, "Enrich Co").await;
    assert_eq!(created.len(), 1, "the ingest creates exactly one row: {created:?}");
    let app_id = created[0].clone();

    let forest = forest
        .grow(
            TreeSpec::new("Enrich Progress")
                .root_user(mock::app_write(
                    "update_progress",
                    &json!({
                        "application_id": app_id.clone(),
                        "activity_log_entry": "heard back from enrich co",
                    }),
                ))
                .root_assy("mock app write: run ended")
                .root_tools(["get_application", "update_progress"]),
        )
        .await;

    let row = app_row(&forest, &app_id).await;
    asserts::field(&row, "/revision", &json!(2));
    let activity_log = row["activity_log"].as_str().expect("the activity_log trail");
    assert!(
        activity_log.contains("heard back from enrich co"),
        "update_progress appended the entry addressed by the created id: {activity_log}"
    );

    let forest = forest
        .grow(
            TreeSpec::new("Enrich Details")
                .root_user(mock::app_write(
                    "edit_job_details",
                    &json!({
                        "application_id": app_id.clone(),
                        "location": "Enrich City",
                    }),
                ))
                .root_assy("mock app write: run ended")
                .root_tools(["get_application", "edit_job_details"]),
        )
        .await;

    let row = app_row(&forest, &app_id).await;
    asserts::field(&row, "/revision", &json!(3));
    asserts::field(&row, "/location", &json!("Enrich City"));

    let mut forest = forest;
    forest.push_cleanup_app(app_id);
}
