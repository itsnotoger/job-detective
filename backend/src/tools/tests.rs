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
        client: reqwest::Client::new(),
        system_prompt: String::new(),
        derive_prompt: String::new(),
        inclusion_prompt: String::new(),
        default_model: None,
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

/// The D1 invariant, asserted against the LIVE registry:
/// flattening the bag tree yields exactly the registry's tool names,
/// both directions — a tool missing from the tree would be silently
/// un-toggleable (omission); a bag entry naming a tool the registry
/// does not know is a phantom; a tool in two bags would duplicate a
/// name. Sorted-multiset equality catches all three at once.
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
                "company": null, "job_title": null, "job_type": null, "source": null,
                "score_min": null, "score_max": null,
                "apply_date_from": null, "apply_date_to": null,
                "interview_invite": null, "code_challenge": null,
                "first_interview": null, "tech_interview": null, "declined_referred": null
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
        company: format!("company-{id}"),
        company_score: None,
        llm_score: None,
        source: None,
        resume_version: None,
        job_title: None,
        job_description: None,
        applicants: None,
        cover_letter: None,
        response_delay: None,
        initial_response: None,
        interview_invite: Some(false),
        code_challenge: Some(false),
        first_interview: Some(false),
        tech_interview: Some(false),
        declined_referred: Some(false),
        score: Some(score),
        reasons: None,
        job_type: None,
        extra_stats: Some("{}".to_string()),
        revision,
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
        r#"{"truncated":false,"limit":10,"apps":[{"id":"id-1","company":"company-id-1","company_score":null,"llm_score":null,"source":null,"resume_version":null,"job_title":null,"job_description":null,"applicants":null,"cover_letter":null,"response_delay":null,"initial_response":null,"interview_invite":false,"code_challenge":false,"first_interview":false,"tech_interview":false,"declined_referred":false,"score":1,"reasons":null,"job_type":null,"extra_stats":"{}","revision":3},{"id":"id-2","company":"company-id-2","company_score":null,"llm_score":null,"source":null,"resume_version":null,"job_title":null,"job_description":null,"applicants":null,"cover_letter":null,"response_delay":null,"initial_response":null,"interview_invite":false,"code_challenge":false,"first_interview":false,"tech_interview":false,"declined_referred":false,"score":2,"reasons":null,"job_type":null,"extra_stats":"{}","revision":7}]}"#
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

/// A functional in-memory `AppState` with the real `applications` schema
/// (migrations 0001 + 0018, verbatim) seeded with four rows, plus the
/// `conversations` (0017) and `conversation_applications` (0017) tables so the
/// auto-link FK is live (sqlx 0.9 runs `PRAGMA foreign_keys` ON, matching
/// production). The `update_guard_*` tests below use it to exercise the
/// write-guard and auto-link path against a real schema (the shared
/// `test_state()` pools are schema-less on purpose). Seed rows:
///
/// | id      | company         | job_type   | score | invite | challenge | apply_date         | rev |
/// |---------|-----------------|------------|-------|--------|-----------|--------------------|-----|
/// | app-1   | Acme Corp       | full_time  | 80    | true   | false     | 2026-01-15 10:00:00 | 1   |
/// | app-2   | Acme Widgets    | contract   | 50    | false  | false     | 2026-03-20 09:30:00 | 2   |
/// | app-3   | Beta Labs       | full_time  | 90    | true   | true      | 2026-05-01 08:00:00 | 3   |
/// | app-4   | Gamma Systems   | internship | 30    | false  | true      | 2026-07-04 12:00:00 | 4   |
async fn seeded_applications_state() -> AppState {
    let db = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("failed to open in-memory sqlite pool");
    sqlx::query(
        "CREATE TABLE applications (
                id TEXT PRIMARY KEY,
                company TEXT NOT NULL,
                company_score INTEGER,
                llm_score INTEGER,
                apply_date DATETIME DEFAULT CURRENT_TIMESTAMP,
                source TEXT,
                resume_version TEXT,
                job_title TEXT,
                job_description TEXT,
                applicants INTEGER,
                cover_letter TEXT,
                response_delay INTEGER,
                initial_response TEXT,
                interview_invite BOOLEAN DEFAULT 0,
                code_challenge BOOLEAN DEFAULT 0,
                first_interview BOOLEAN DEFAULT 0,
                tech_interview BOOLEAN DEFAULT 0,
                declined_referred BOOLEAN DEFAULT 0,
                score INTEGER,
                reasons TEXT,
                job_type TEXT,
                extra_stats TEXT DEFAULT '{}',
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            )",
    )
    .execute(&db)
    .await
    .expect("failed to create the applications table");
    sqlx::query("ALTER TABLE applications ADD COLUMN revision INTEGER NOT NULL DEFAULT 0")
        .execute(&db)
        .await
        .expect("failed to add the revision column");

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

    // The auto-link target: the create/update arms `INSERT OR IGNORE`
    // (conversation_id, application_id) here, so its live `REFERENCES` are
    // exercised (FK ON, both parents above). Migration 0017 verbatim.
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

    // (id, company, job_type, score, interview_invite, code_challenge,
    //  apply_date, revision)
    type AppSeedRow<'a> = (&'a str, &'a str, &'a str, i64, bool, bool, &'a str, i64);
    let rows: [AppSeedRow; 4] = [
        ("app-1", "Acme Corp", "full_time", 80, true, false, "2026-01-15 10:00:00", 1),
        ("app-2", "Acme Widgets", "contract", 50, false, false, "2026-03-20 09:30:00", 2),
        ("app-3", "Beta Labs", "full_time", 90, true, true, "2026-05-01 08:00:00", 3),
        ("app-4", "Gamma Systems", "internship", 30, false, true, "2026-07-04 12:00:00", 4),
    ];
    for (id, company, job_type, score, interview_invite, code_challenge, apply_date, revision) in rows {
        sqlx::query(
            "INSERT INTO applications \
                 (id, company, job_type, score, interview_invite, code_challenge, apply_date, revision) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(company)
        .bind(job_type)
        .bind(score)
        .bind(interview_invite)
        .bind(code_challenge)
        .bind(apply_date)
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
        client: reqwest::Client::new(),
        system_prompt: String::new(),
        derive_prompt: String::new(),
        inclusion_prompt: String::new(),
        default_model: None,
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
        &serde_json::json!({ "id": "app-1", "fields": { "score": 99 } }),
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
    assert_eq!(app.score, Some(80));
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
        &serde_json::json!({ "fields": { "company": "Delta Inc" } }),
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
        &serde_json::json!({ "id": created_app.id, "fields": { "score": 42 } }),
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
        &serde_json::json!({ "id": "app-2", "fields": { "score": 10 } }),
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
    assert_eq!(app.score, Some(50));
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
        &serde_json::json!({ "id": "ghost", "fields": { "score": 1 } }),
        &[],
        "conv-test",
    )
    .await
    .unwrap_err();
    assert!(matches!(err, AppError::NotFound(_)));
    assert!(err.to_string().contains("application ghost not found"));
}
