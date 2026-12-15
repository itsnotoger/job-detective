use super::*;
use crate::db::{AppState, ProviderType};
use sqlx::sqlite::SqliteTransaction;

async fn test_state() -> AppState {
    let in_memory = || sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:");
    let db = in_memory().await.expect("failed to open in-memory sqlite pool");
    let db_ro = in_memory().await.expect("failed to open in-memory sqlite pool");
    AppState {
        db,
        db_ro,
        api_key: "test".to_string(),
        api_url: "http://localhost:1234".to_string(),
        provider_type: ProviderType::Mock,
        max_completion_tokens: crate::llm::DEFAULT_MAX_COMPLETION_TOKENS,
        thinking_budget_tokens: crate::llm::anthropic::DEFAULT_THINKING_BUDGET_TOKENS,
        client: reqwest::Client::new(),
        system_prompt: String::new(),
        derive_prompt: String::new(),
        inclusion_prompt: String::new(),
        generations: std::sync::Arc::new(crate::generation::GenerationRegistry::new()),
        tools: Vec::new(),
    }
}

fn loaded_registry() -> Vec<ToolBagSpec> {
    load_tools(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".config"))
}

async fn tool_tx<'a>(state: &'a AppState) -> SqliteTransaction<'a> {
    state.db.begin().await.expect("failed to begin the tool test transaction")
}

#[test]
fn specs_for_resolves_in_order_and_rejects_unknown() {
    let registry = loaded_registry();
    let ok = specs_for(&registry, &["get_application".to_string()]).unwrap();
    assert_eq!(ok.len(), 1);
    assert_eq!(ok[0].name, "get_application");

    let err = specs_for(&registry, &["get_application".to_string(), "nope".to_string()]).unwrap_err();
    assert!(err.to_string().contains("nope"));
    assert!(specs_for(&registry, &["nope".to_string()]).is_err());
}

#[test]
fn all_bags_flatten_to_the_registry_exactly_once() {
    let loaded = loaded_registry();
    let mut flattened: Vec<String> =
        all_bags(&loaded).iter().flat_map(|bag| bag.tools.iter().map(|tool| tool.name.clone())).collect();
    let mut registry: Vec<String> = all_specs(&loaded).iter().map(|spec| spec.name.clone()).collect();
    flattened.sort();
    registry.sort();
    assert_eq!(
        flattened, registry,
        "flattened bag tree must equal the registry: no omissions, no phantoms, no tool in two bags"
    );
}

#[tokio::test]
async fn execute_tool_validation_guards_reject_malformed_inputs() {
    let state = test_state().await;
    let mut tx = tool_tx(&state).await;
    let cases: [(&str, serde_json::Value, &str); 10] = [
        ("get_application", serde_json::json!({}), "get_application requires a string `id`"),
        ("get_application", serde_json::json!({"id": 42}), "get_application requires a string `id`"),
        ("update_application", serde_json::json!({"fields": {}}), "update_application requires a string `id`"),
        (
            "update_application",
            serde_json::json!({"id": 42, "fields": {}}),
            "update_application requires a string `id`",
        ),
        ("create_application", serde_json::json!({}), "create_application requires an object `fields`"),
        ("create_application", serde_json::json!({"fields": "acme"}), "create_application requires an object `fields`"),
        ("query_applications", serde_json::json!({}), "query_applications requires at least one filter"),
        (
            "query_applications",
            serde_json::json!({"filters": "acme"}),
            "query_applications requires an object `filters`",
        ),
        ("get_question", serde_json::json!({}), "get_question requires a string `id`"),
        ("get_question", serde_json::json!({"id": 42}), "get_question requires a string `id`"),
    ];
    for (tool, input, expected) in cases {
        let err = execute_tool(&mut tx, &state.db_ro, tool, &input, &[], "conv-test").await.unwrap_err();
        assert!(matches!(err, AppError::ValidationError(_)), "{tool} {input}");
        assert!(err.to_string().contains(expected), "{tool} {input}");
    }
}

#[tokio::test]
async fn execute_tool_get_question_unknown_id_is_a_404_validation_error() {
    let state = test_state().await;
    sqlx::query(
            "CREATE TABLE calibration_questions (id TEXT PRIMARY KEY, question TEXT NOT NULL, answer TEXT NOT NULL, created_at TEXT NOT NULL DEFAULT (datetime('now')), background_included BOOLEAN NOT NULL DEFAULT 0, created_by TEXT)",
        )
        .execute(&state.db_ro)
        .await
        .expect("create the calibration_questions table in the in-memory pool");
    let mut tx = tool_tx(&state).await;
    let id = "00000000-0000-0000-0000-000000000000";
    let err = execute_tool(&mut tx, &state.db_ro, "get_question", &serde_json::json!({ "id": id }), &[], "conv-test")
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::ValidationError(_)), "{err}");
    assert!(
        err.to_string().contains(&format!("no calibration question with id {id} — it may have been deleted")),
        "{err}"
    );
}

#[tokio::test]
async fn get_question_returns_the_answer_without_the_question() {
    let state = seeded_query_questions_state(&[("q-not-1", "0116 unit not-derived one")], &[]).await;
    let mut tx = tool_tx(&state).await;
    let out =
        execute_tool(&mut tx, &state.db_ro, "get_question", &serde_json::json!({ "id": "q-not-1" }), &[], "conv-test")
            .await
            .expect("the lookup of a seeded row succeeds");
    let row: serde_json::Value = serde_json::from_str(&out).expect("the output is a JSON object: {out}");
    let mut keys: Vec<&str> =
        row.as_object().expect("the output is a JSON object: {out}").keys().map(|s| s.as_str()).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec!["answer", "background_included", "created_at", "created_by", "id"],
        "the output carries exactly {{id, answer, created_at, background_included, created_by}} — no question: {out}"
    );
    assert_eq!(row["id"], serde_json::json!("q-not-1"), "{out}");
    assert_eq!(row["answer"], serde_json::json!("ANSWER-ONLY-TOKEN"), "{out}");
    assert_eq!(row["background_included"], serde_json::json!(false), "a freshly recorded row is not derived: {out}");
    assert_eq!(row["created_by"], serde_json::json!(null), "the pre-column-shaped seeded row has no provenance: {out}");
    assert!(!row["created_at"].as_str().unwrap_or_default().is_empty(), "created_at is a non-empty string: {out}");
}

async fn seeded_query_questions_state(not_derived: &[(&str, &str)], derived: &[(&str, &str)]) -> AppState {
    let state = test_state().await;
    sqlx::query(
            "CREATE TABLE calibration_questions (id TEXT PRIMARY KEY, question TEXT NOT NULL, answer TEXT NOT NULL, created_at TEXT NOT NULL DEFAULT (datetime('now')), background_included BOOLEAN NOT NULL DEFAULT 0, created_by TEXT)",
        )
        .execute(&state.db_ro)
        .await
        .expect("create the calibration_questions table in the in-memory pool");
    for (id, question) in not_derived {
        sqlx::query(
            "INSERT INTO calibration_questions (id, question, answer, background_included) VALUES (?, ?, 'ANSWER-ONLY-TOKEN', 0)",
        )
        .bind(id)
        .bind(question)
        .execute(&state.db_ro)
        .await
        .expect("seed a not-derived row");
    }
    for (id, question) in derived {
        sqlx::query(
            "INSERT INTO calibration_questions (id, question, answer, background_included) VALUES (?, ?, 'ANSWER-ONLY-TOKEN', 1)",
        )
        .bind(id)
        .bind(question)
        .execute(&state.db_ro)
        .await
        .expect("seed a derived row");
    }
    state
}

/// An (id, question) seed row.
type SeedRow = (&'static str, &'static str);

fn five_rows() -> (Vec<SeedRow>, Vec<SeedRow>) {
    (
        vec![
            ("q-not-1", "0116 unit not-derived one"),
            ("q-not-2", "0116 unit not-derived two"),
            ("q-not-3", "0116 unit not-derived three"),
        ],
        vec![("q-der-1", "0116 unit derived one"), ("q-der-2", "0116 unit derived two")],
    )
}

async fn run_query_questions(state: &AppState, input: &serde_json::Value) -> serde_json::Value {
    let mut tx = tool_tx(state).await;
    let out = execute_tool(&mut tx, &state.db_ro, "query_questions", input, &[], "conv-test")
        .await
        .expect("query_questions succeeds on the seeded fixture");
    serde_json::from_str(&out).expect("the query_questions output is a JSON object")
}

#[tokio::test]
async fn query_questions_defaults_to_not_derived_only() {
    let (not_derived, derived) = five_rows();
    let state = seeded_query_questions_state(&not_derived, &derived).await;
    let result = run_query_questions(&state, &serde_json::json!({})).await;
    let keys: Vec<&str> = result.as_object().expect("the output is a JSON object").keys().map(|s| s.as_str()).collect();
    let mut sorted_keys = keys.clone();
    sorted_keys.sort();
    assert_eq!(sorted_keys, vec!["limit", "questions", "truncated"], "{result}");
    assert_eq!(result["truncated"], false, "{result}");
    assert_eq!(result["limit"], 10, "{result}");
    let ids: Vec<&str> = result["questions"]
        .as_array()
        .expect("questions is an array")
        .iter()
        .map(|q| q["id"].as_str().expect("each question carries an id"))
        .collect();
    assert_eq!(ids, vec!["q-not-1", "q-not-2", "q-not-3"], "{result}");
    assert_eq!(
        result["questions"][0],
        serde_json::json!({ "id": "q-not-1", "question": "0116 unit not-derived one" }),
        "{result}"
    );
}

#[tokio::test]
async fn query_questions_search_deep_lifts_the_derived_restriction() {
    let (not_derived, derived) = five_rows();
    let state = seeded_query_questions_state(&not_derived, &derived).await;
    let result = run_query_questions(&state, &serde_json::json!({ "search_deep": true })).await;
    assert_eq!(result["truncated"], false, "{result}");
    let ids: Vec<&str> = result["questions"]
        .as_array()
        .expect("questions is an array")
        .iter()
        .map(|q| q["id"].as_str().expect("each question carries an id"))
        .collect();
    assert_eq!(ids, vec!["q-not-1", "q-not-2", "q-not-3", "q-der-1", "q-der-2"], "{result}");
}

#[tokio::test]
async fn query_questions_query_is_a_case_insensitive_substring_of_question_text_only() {
    let (not_derived, derived) = five_rows();
    let state = seeded_query_questions_state(&not_derived, &derived).await;
    let result = run_query_questions(&state, &serde_json::json!({ "query": "0116 UNIT NOT-DERIVED" })).await;
    let ids: Vec<&str> = result["questions"]
        .as_array()
        .expect("questions is an array")
        .iter()
        .map(|q| q["id"].as_str().expect("each question carries an id"))
        .collect();
    assert_eq!(ids, vec!["q-not-1", "q-not-2", "q-not-3"], "{result}");
    let result = run_query_questions(&state, &serde_json::json!({ "query": "0116 unit", "search_deep": true })).await;
    let ids: Vec<&str> = result["questions"]
        .as_array()
        .expect("questions is an array")
        .iter()
        .map(|q| q["id"].as_str().expect("each question carries an id"))
        .collect();
    assert_eq!(ids, vec!["q-not-1", "q-not-2", "q-not-3", "q-der-1", "q-der-2"], "{result}");
    let result = run_query_questions(&state, &serde_json::json!({ "query": "ANSWER-ONLY-TOKEN" })).await;
    assert_eq!(result["questions"], serde_json::json!([]), "{result}");
    let result =
        run_query_questions(&state, &serde_json::json!({ "query": "ANSWER-ONLY-TOKEN", "search_deep": true })).await;
    assert_eq!(result["questions"], serde_json::json!([]), "{result}");
}

#[tokio::test]
async fn query_questions_query_escapes_like_metacharacters() {
    let (not_derived, derived) = five_rows();
    let state = seeded_query_questions_state(&not_derived, &derived).await;
    for probe in ["%", "_"] {
        let result = run_query_questions(&state, &serde_json::json!({ "query": probe })).await;
        assert_eq!(result["questions"], serde_json::json!([]), "probe {probe}: {result}");
        let result = run_query_questions(&state, &serde_json::json!({ "query": probe, "search_deep": true })).await;
        assert_eq!(result["questions"], serde_json::json!([]), "deep probe {probe}: {result}");
    }
}

#[tokio::test]
async fn query_questions_truncates_at_the_limit_with_the_flag() {
    let questions: Vec<String> = (1..=11).map(|i| format!("0116 unit truncation row {i}")).collect();
    let ids: Vec<String> = (1..=11).map(|i| format!("q-trunc-{i}")).collect();
    let not_derived: Vec<(&str, &str)> =
        ids.iter().zip(questions.iter()).map(|(id, q)| (id.as_str(), q.as_str())).collect();
    let state = seeded_query_questions_state(&not_derived, &[]).await;
    let result = run_query_questions(&state, &serde_json::json!({})).await;
    assert_eq!(result["truncated"], true, "{result}");
    assert_eq!(result["limit"], 10, "{result}");
    let returned: Vec<&str> = result["questions"]
        .as_array()
        .expect("questions is an array")
        .iter()
        .map(|q| q["id"].as_str().expect("each question carries an id"))
        .collect();
    assert_eq!(returned, (1..=10).map(|i| format!("q-trunc-{i}")).collect::<Vec<_>>(), "{result}");
    assert!(!returned.contains(&"q-trunc-11"), "the 11th row is cut: {result}");
}

#[tokio::test]
async fn execute_tool_query_applications_requires_at_least_one_filter() {
    let state = test_state().await;
    let mut tx = tool_tx(&state).await;
    let err = execute_tool(
        &mut tx,
        &state.db_ro,
        "query_applications",
        &serde_json::json!({"filters": {}}),
        &[],
        "conv-test",
    )
    .await
    .unwrap_err();
    assert!(matches!(err, AppError::ValidationError(_)));
    assert!(err.to_string().contains("query_applications requires at least one filter"));
    let err = execute_tool(
        &mut tx,
        &state.db_ro,
        "query_applications",
        &serde_json::json!({
            "filters": {
                "company_name": null, "job_title": null, "employment_type": null,
                "discovery_source": null, "score_min": null, "score_max": null,
                "date_applied_from": null, "date_applied_to": null,
                "stage_screen": null, "stage_interview_1": null, "stage_interview_2": null,
                "stage_interview_3": null, "stage_trial": null, "outcome": null
            }
        }),
        &[],
        "conv-test",
    )
    .await
    .unwrap_err();
    assert!(matches!(err, AppError::ValidationError(_)));
    assert!(err.to_string().contains("query_applications requires at least one filter"));
}

fn sample_app(id: &str, score: i64, revision: i64) -> Application {
    Application {
        id: id.to_string(),
        company_name: format!("company-{id}"),
        company_size: None,
        applicants: None,
        industry: None,
        job_title: format!("role-{id}"),
        normalized_role: None,
        seniority: None,
        work_arrangement: None,
        location: None,
        commute_minutes: None,
        employment_type: None,
        compensation_listed: None,
        job_description_text: None,
        job_posting_url: None,
        date_posted: None,
        date_applied: None,
        date_first_response: None,
        date_last_activity: None,
        discovery_source: None,
        application_method: None,
        referral_contact: None,
        resume_version: None,
        cover_letter_type: None,
        work_sample_sent: None,
        prep_time_minutes: None,
        action_state: "to_apply".to_string(),
        next_action: None,
        nudge_count: None,
        date_last_nudge: None,
        stage_screen: None,
        stage_interview_1: None,
        stage_interview_2: None,
        stage_interview_3: None,
        stage_trial: None,
        trial_effort_minutes: None,
        revision,
        outcome: None,
        rejection_reason_enum: None,
        rejection_wording: None,
        vibe_user_to_company_score: None,
        vibe_company_to_user_score: None,
        interview_key_takeaway: None,
        offer_details: None,
        activity_log: None,
        verdict_score: Some(score as f64),
        company_score: None,
        boilerplate: None,
        integrity: None,
        energy_draw: None,
    }
}

#[test]
fn format_query_result_marks_each_app_then_the_json_object() {
    let apps = vec![sample_app("id-1", 1, 3), sample_app("id-2", 2, 7)];
    let out = format_query_result(&apps, false).expect("known-good sample apps serialize");
    let lines: Vec<&str> = out.split('\n').collect();
    assert_eq!(lines.len(), 3, "{out}");
    assert_eq!(lines[0], "@@jd-app id-1 read observed:3");
    assert_eq!(lines[1], "@@jd-app id-2 read observed:7");
    assert_eq!(
        lines[2],
        r#"{"truncated":false,"limit":10,"apps":[{"id":"id-1","company_name":"company-id-1","company_size":null,"applicants":null,"industry":null,"job_title":"role-id-1","normalized_role":null,"seniority":null,"work_arrangement":null,"location":null,"commute_minutes":null,"employment_type":null,"compensation_listed":null,"job_description_text":null,"job_posting_url":null,"date_posted":null,"date_applied":null,"date_first_response":null,"date_last_activity":null,"discovery_source":null,"application_method":null,"referral_contact":null,"resume_version":null,"cover_letter_type":null,"work_sample_sent":null,"prep_time_minutes":null,"action_state":"to_apply","next_action":null,"nudge_count":null,"date_last_nudge":null,"stage_screen":null,"stage_interview_1":null,"stage_interview_2":null,"stage_interview_3":null,"stage_trial":null,"trial_effort_minutes":null,"revision":3,"outcome":null,"rejection_reason_enum":null,"rejection_wording":null,"vibe_user_to_company_score":null,"vibe_company_to_user_score":null,"interview_key_takeaway":null,"offer_details":null,"activity_log":null,"verdict_score":1.0,"company_score":null,"boilerplate":null,"integrity":null,"energy_draw":null},{"id":"id-2","company_name":"company-id-2","company_size":null,"applicants":null,"industry":null,"job_title":"role-id-2","normalized_role":null,"seniority":null,"work_arrangement":null,"location":null,"commute_minutes":null,"employment_type":null,"compensation_listed":null,"job_description_text":null,"job_posting_url":null,"date_posted":null,"date_applied":null,"date_first_response":null,"date_last_activity":null,"discovery_source":null,"application_method":null,"referral_contact":null,"resume_version":null,"cover_letter_type":null,"work_sample_sent":null,"prep_time_minutes":null,"action_state":"to_apply","next_action":null,"nudge_count":null,"date_last_nudge":null,"stage_screen":null,"stage_interview_1":null,"stage_interview_2":null,"stage_interview_3":null,"stage_trial":null,"trial_effort_minutes":null,"revision":7,"outcome":null,"rejection_reason_enum":null,"rejection_wording":null,"vibe_user_to_company_score":null,"vibe_company_to_user_score":null,"interview_key_takeaway":null,"offer_details":null,"activity_log":null,"verdict_score":2.0,"company_score":null,"boilerplate":null,"integrity":null,"energy_draw":null}]}"#
    );
}

#[test]
fn format_query_result_empty_match_is_the_bare_empty_object() {
    let out = format_query_result(&[], false).expect("empty vec serializes");
    let obj: serde_json::Value = serde_json::from_str(&out).expect("object parses");
    assert_eq!(obj["truncated"].as_bool(), Some(false), "{out}");
    assert_eq!(obj["limit"].as_i64(), Some(QUERY_RESULT_LIMIT as i64), "{out}");
    assert!(obj["apps"].as_array().expect("apps is an array").is_empty(), "{out}");
}

#[test]
fn format_query_result_slices_to_the_cap_and_flags_truncated() {
    let n = QUERY_RESULT_LIMIT;
    let apps: Vec<Application> = (0..(n + 2)).map(|i| sample_app(&format!("id-{i}"), i as i64, i as i64)).collect();
    let out = format_query_result(&apps, true).expect("sample apps serialize");
    let lines: Vec<&str> = out.split('\n').collect();
    assert_eq!(lines.len(), n + 1, "N marker lines + the object line: {out}");
    for (i, line) in lines.iter().take(n).enumerate() {
        assert_eq!(*line, format!("@@jd-app id-{i} read observed:{i}"), "marker {i}: {line}");
    }
    let obj: serde_json::Value = serde_json::from_str(lines[n]).expect("object line parses");
    assert_eq!(obj["truncated"].as_bool(), Some(true), "{obj}");
    assert_eq!(obj["limit"].as_i64(), Some(n as i64), "{obj}");
    let ids: Vec<&str> =
        obj["apps"].as_array().expect("apps array").iter().map(|v| v["id"].as_str().expect("id")).collect();
    assert_eq!(ids, (0..n).map(|i| format!("id-{i}")).collect::<Vec<_>>(), "first N in slice order");
}

/// FK enforcement is ON (sqlx 0.9 default, never overridden here), so the auto-link INSERT into
/// `conversation_applications` fails without the parent tables created below; schema source: 0017.
async fn seeded_applications_state() -> AppState {
    let db = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("failed to open in-memory sqlite pool");
    sqlx::query(
        "CREATE TABLE applications (
                id                      TEXT PRIMARY KEY NOT NULL,
                company_name             TEXT NOT NULL,
                company_size             TEXT CHECK (company_size IN ('1-10', '11-50', '51-250', '251-1000', '1000+', 'unknown')),
                applicants               INTEGER,
                industry                 TEXT,
                job_title               TEXT NOT NULL,
                normalized_role          TEXT,
                seniority                TEXT CHECK (seniority IN ('entry', 'mid', 'senior', 'lead_mgmt', 'general')),
                work_arrangement         TEXT CHECK (work_arrangement IN ('onsite', 'hybrid', 'remote')),
                location                 TEXT,
                commute_minutes          INTEGER,
                employment_type          TEXT CHECK (employment_type IN ('full_time', 'part_time', 'contract', 'shift_temp')),
                compensation_listed      TEXT,
                job_description_text     TEXT,
                job_posting_url          TEXT,
                date_posted              TEXT,
                date_applied             TEXT,
                date_first_response      TEXT,
                date_last_activity       TEXT,
                created_at               TEXT,
                discovery_source          TEXT CHECK (discovery_source IN ('linkedin', 'indeed', 'company_site', 'referral', 'agency', 'walk_in', 'other')),
                application_method        TEXT CHECK (application_method IN ('easy_apply', 'ats_portal', 'direct_email', 'in_person')),
                referral_contact          TEXT,
                resume_version            TEXT,
                cover_letter_type         TEXT CHECK (cover_letter_type IN ('none', 'template', 'light_edit', 'tailored')),
                work_sample_sent          TEXT,
                prep_time_minutes         INTEGER,
                action_state              TEXT NOT NULL CHECK (action_state IN ('to_apply', 'ball_in_our_court', 'awaiting_reply', 'closed', 'reopened')),
                next_action               TEXT,
                nudge_count               INTEGER,
                date_last_nudge           TEXT,
                stage_screen              INTEGER CHECK (stage_screen IN (0, 1, 2, -1)),
                stage_interview_1         INTEGER CHECK (stage_interview_1 IN (0, 1, 2, -1)),
                stage_interview_2         INTEGER CHECK (stage_interview_2 IN (0, 1, 2, -1)),
                stage_interview_3         INTEGER CHECK (stage_interview_3 IN (0, 1, 2, -1)),
                stage_trial               INTEGER CHECK (stage_trial IN (0, 1, 2, -1)),
                trial_effort_minutes      INTEGER,
                revision                  INTEGER NOT NULL,
                outcome                   TEXT CHECK (outcome IN ('offer_accepted', 'offer_declined', 'rejected', 'withdrawn', 'ghosted')),
                rejection_reason_enum     TEXT CHECK (rejection_reason_enum IN ('automated', 'filled_internally', 'underqualified', 'overqualified', 'salary_mismatch', 'location_schedule', 'cancelled', 'unknown')),
                rejection_wording         TEXT,
                vibe_user_to_company_score REAL CHECK (vibe_user_to_company_score BETWEEN 1.0 AND 10.0),
                vibe_company_to_user_score  REAL CHECK (vibe_company_to_user_score BETWEEN 1.0 AND 10.0),
                interview_key_takeaway    TEXT,
                offer_details             TEXT,
                activity_log              TEXT,
                verdict_score             REAL CHECK (verdict_score BETWEEN 1.0 AND 10.0),
                company_score             REAL CHECK (company_score BETWEEN 1.0 AND 10.0),
                boilerplate               TEXT CHECK (boilerplate IN ('low', 'medium', 'high')),
                integrity                 TEXT CHECK (integrity IN ('performed', 'mixed', 'substantiated')),
                energy_draw               TEXT CHECK (energy_draw IN ('low', 'medium', 'high')),
                CHECK ((action_state IN ('closed', 'reopened')) = (outcome IS NOT NULL))
            )",
    )
    .execute(&db)
    .await
    .expect("failed to create the applications table");

    sqlx::query(
        "CREATE TABLE conversations (
                id TEXT NOT NULL PRIMARY KEY,
                title TEXT NOT NULL,
                model_id TEXT,
                created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
            )",
    )
    .execute(&db)
    .await
    .expect("failed to create the conversations table");
    sqlx::query("INSERT INTO conversations (id, title) VALUES (?, ?)")
        .bind("conv-test")
        .bind("Guard test conversation")
        .execute(&db)
        .await
        .expect("failed to seed the test conversation row");

    sqlx::query(
        "CREATE TABLE conversation_applications (
                conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
                application_id  TEXT NOT NULL REFERENCES applications(id) ON DELETE CASCADE,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                PRIMARY KEY (conversation_id, application_id)
            )",
    )
    .execute(&db)
    .await
    .expect("failed to create the conversation_applications table");

    type AppSeedRow<'a> = (&'a str, &'a str, &'a str, f64, i64, &'a str, i64);
    let rows: [AppSeedRow; 4] = [
        ("app-1", "Acme Corp", "full_time", 8.0, 1, "2026-01-15 10:00:00", 1),
        ("app-2", "Acme Widgets", "contract", 5.0, 0, "2026-03-20 09:30:00", 2),
        ("app-3", "Beta Labs", "full_time", 9.0, 2, "2026-05-01 08:00:00", 3),
        ("app-4", "Gamma Systems", "part_time", 3.0, -1, "2026-07-04 12:00:00", 4),
    ];
    for (id, company_name, employment_type, verdict_score, stage_screen, date_applied, revision) in rows {
        sqlx::query(
            "INSERT INTO applications \
                 (id, company_name, job_title, action_state, employment_type, verdict_score, \
                  stage_screen, date_applied, revision) \
                 VALUES (?, ?, ?, 'to_apply', ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(company_name)
        .bind(format!("role-{id}"))
        .bind(employment_type)
        .bind(verdict_score)
        .bind(stage_screen)
        .bind(date_applied)
        .bind(revision)
        .execute(&db)
        .await
        .expect("failed to seed an application row");
    }

    let db_ro = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("failed to open in-memory sqlite pool");
    AppState {
        db,
        db_ro,
        api_key: "test".to_string(),
        api_url: "http://localhost:1234".to_string(),
        provider_type: ProviderType::Mock,
        max_completion_tokens: crate::llm::DEFAULT_MAX_COMPLETION_TOKENS,
        thinking_budget_tokens: crate::llm::anthropic::DEFAULT_THINKING_BUDGET_TOKENS,
        client: reqwest::Client::new(),
        system_prompt: String::new(),
        derive_prompt: String::new(),
        inclusion_prompt: String::new(),
        generations: std::sync::Arc::new(crate::generation::GenerationRegistry::new()),
        tools: Vec::new(),
    }
}

fn input_with_marker(content: &str) -> Vec<Message> {
    vec![Message {
        role: crate::llm::MessageRole::User,
        content: vec![ContentBlock::ToolResult {
            tool_use_id: "tu_guard".to_string(),
            content: serde_json::Value::String(content.to_string()),
            is_error: false,
        }],
        source_id: None,
    }]
}

#[tokio::test]
async fn update_guard_blocks_a_never_observed_application() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let err = execute_tool(
        &mut tx,
        &state.db_ro,
        "update_application",
        &serde_json::json!({ "id": "app-1", "fields": { "verdict_score": 9 } }),
        &[],
        "conv-test",
    )
    .await
    .unwrap_err();
    let msg = err.to_string();
    assert!(matches!(err, AppError::ValidationError(_)));
    assert!(msg.contains("you observed revision 0, live is 1"), "{msg}");
    drop(tx);
    let app = fetch_application(&state.db, "app-1").await.unwrap();
    assert_eq!(app.verdict_score, Some(8.0));
    assert_eq!(app.revision, 1);
}

#[tokio::test]
async fn update_guard_counts_the_create_marker_as_observation() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let created = execute_tool(
        &mut tx,
        &state.db_ro,
        "create_application",
        &serde_json::json!({ "fields": { "company_name": "Delta Inc", "job_title": "Delta Role", "action_state": "to_apply" } }),
        &[],
        "conv-test",
    )
    .await
    .unwrap();
    let created_app: Application = serde_json::from_str(created.lines().last().unwrap()).expect("create result JSON");
    let input = input_with_marker(&created);
    let out = execute_tool(
        &mut tx,
        &state.db_ro,
        "update_application",
        &serde_json::json!({ "id": created_app.id, "fields": { "verdict_score": 4 } }),
        &input,
        "conv-test",
    )
    .await
    .unwrap();
    assert!(out.starts_with(&format!("@@jd-app {} write observed:2\n", created_app.id)), "{out}");
}

#[tokio::test]
async fn update_guard_treats_a_notice_line_as_not_observation() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let input = input_with_marker("@@jd-app app-2 notice observed:1 notified:2");
    let err = execute_tool(
        &mut tx,
        &state.db_ro,
        "update_application",
        &serde_json::json!({ "id": "app-2", "fields": { "verdict_score": 6 } }),
        &input,
        "conv-test",
    )
    .await
    .unwrap_err();
    let msg = err.to_string();
    assert!(matches!(err, AppError::ValidationError(_)));
    assert!(msg.contains("you observed revision 1, live is 2"), "{msg}");
    drop(tx);
    let app = fetch_application(&state.db, "app-2").await.unwrap();
    assert_eq!(app.verdict_score, Some(5.0));
    assert_eq!(app.revision, 2);
}

#[tokio::test]
async fn update_guard_falls_through_for_an_unknown_id() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let err = execute_tool(
        &mut tx,
        &state.db_ro,
        "update_application",
        &serde_json::json!({ "id": "ghost", "fields": { "verdict_score": 1 } }),
        &[],
        "conv-test",
    )
    .await
    .unwrap_err();
    assert!(matches!(err, AppError::NotFound(_)));
    assert!(err.to_string().contains("application ghost not found"));
}
