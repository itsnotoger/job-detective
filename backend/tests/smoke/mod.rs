//! Endpoint smoke tests: pin the zero-coverage routes (plan 0025) —
//!
//! - `POST /applications`: minimal `{"company": …}` body → 200 with `{"id": …}`;
//!   the created row is verified through the testkit DB pool (there is NO
//!   GET /applications route — POST only);
//! - `GET /models`: 200 with the mock provider's exact hardcoded list;
//! - `GET /tools`: 200 with the exact canonical tool bag tree (plan 0047) —
//!   `{"bags": [...]}`, every tool pinned field-for-field;
//! - `PUT`/`GET /user-background`: round-trip the stored content verbatim
//!   (no LLM involvement — pins the contract the /analyze system-prompt
//!   path relies on).
//!
//! Four plain `#[tokio::test]`s against a running backend (mock provider),
//! mirroring the suite's no-cleanup pattern: markers are fresh UUIDs, so
//! parallel tests never collide.

use reqwest::StatusCode;

use crate::testkit::{check_backend, get_backend_url, get_db_pool, post_json_status, put_json_status};

/// `POST /applications` with a minimal `{"company": …}` body (`company` is
/// the only required field — every other `ApplicationInput` field is
/// `Option`): 200 returning `{"id": …}`, and the created row carries the
/// sent `company` marker. Verified via the testkit DB pool because there is
/// no GET /applications route.
#[tokio::test]
async fn post_applications_200() {
    let client = reqwest::Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let marker = format!("smoke-app-{}", uuid::Uuid::new_v4());
    let (status, body) =
        post_json_status(&client, &format!("{base_url}/applications"), &serde_json::json!({ "company": marker })).await;

    assert_eq!(status, StatusCode::OK, "body: {body}");
    let value: serde_json::Value =
        serde_json::from_str(&body).unwrap_or_else(|_| panic!("response body is valid JSON: {body}"));
    let id = value["id"].as_str().expect("response contains an id field").to_string();

    let pool = get_db_pool().await;
    let company = sqlx::query_scalar!("SELECT company FROM applications WHERE id = ?", id)
        .fetch_one(&pool)
        .await
        .expect("created application row exists in the database");
    assert_eq!(company, marker, "stored company must be the sent marker");

    // Stop the DB leak: delete the created row. The fresh-UUID company marker
    // is unique to this run, so the delete is precise and cannot touch any
    // other row. A failed cleanup surfaces rather than being swallowed.
    sqlx::query!("DELETE FROM applications WHERE company = ?", &marker)
        .execute(&pool)
        .await
        .expect("cleanup: failed to delete the smoke-app row");
}

/// `GET /models`: 200 with the mock provider's exact hardcoded list — an
/// object `{"models": [...]}` (NOT a bare array) with exactly the two mock
/// entries, pinned field-for-field.
#[tokio::test]
async fn get_models_200() {
    let client = reqwest::Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let resp = client.get(format!("{base_url}/models")).send().await.expect("GET /models transport error");

    assert_eq!(resp.status(), StatusCode::OK);
    let value: serde_json::Value = resp.json().await.expect("models response body is valid JSON");

    let models = value["models"].as_array().expect("response is an object with a 'models' array");
    assert_eq!(models.len(), 2, "the mock list has exactly 2 entries: {value}");
    assert_eq!(
        models[0],
        serde_json::json!({ "id": "mock-chat-v1", "name": "Mock Chat", "provider": "Mock" }),
        "first entry is mock-chat-v1: {value}"
    );
    assert_eq!(
        models[1],
        serde_json::json!({ "id": "mock-insights-v1", "name": "Mock Insights", "provider": "Mock" }),
        "second entry is mock-insights-v1: {value}"
    );
}

/// `GET /tools`: 200 with the exact canonical tool bag tree (plan 0047
/// D2) — an object `{"bags": [...]}`: the named bag **Applications** first
/// (its four application tools in registry order), then the named bag
/// **Insights** (plan 0046 D8 — the `query_sql` read-only SQL tool), then
/// the named bag **Calibration** (plan 0048 inc 3 — the `ask_calibration`
/// in-chat Q&A tool, extended by plan 0109 D3 with the scoped `get_question`
/// library getter), then the registry-last default bag **Miscellaneous**
/// (collecting every tool not named in a named bag — today EMPTY: every
/// registered tool is named in a named bag). Pinned: bag
/// names/descriptions, bag order, in-bag tool order, and every tool
/// field-for-field (name, description, and the full JSON-schema
/// `input_schema`, including the `filters.properties` sub-schema). The
/// flattened bag tool names are asserted unique (no tool in two bags). This
/// is the endpoint the frontend's top-bar bag toggle renders from.
#[tokio::test]
async fn get_tools_200() {
    let client = reqwest::Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let resp = client.get(format!("{base_url}/tools")).send().await.expect("GET /tools transport error");

    assert_eq!(resp.status(), StatusCode::OK);
    let value: serde_json::Value = resp.json().await.expect("tools response body is valid JSON");

    let bags = value["bags"].as_array().expect("response is an object with a 'bags' array");
    assert_eq!(bags.len(), 4, "the registry has exactly 4 bags: {value}");

    // Bag 0: the named **Applications** bag (first in registry order),
    // holding the four application tools in registry order.
    let applications = &bags[0];
    assert_eq!(applications["name"].as_str(), Some("Applications"), "first bag is the named Applications bag: {value}");
    assert_eq!(
        applications["description"].as_str(),
        Some("Work with the job applications you're tracking: look them up, create new ones, and record updates (stage, scores, notes)."),
        "bag 0 pins the user-facing description: {value}"
    );
    let app_tools = applications["tools"].as_array().expect("the Applications bag carries a tools array: {value}");
    assert_eq!(app_tools.len(), 4, "the Applications bag holds exactly 4 tools: {value}");
    assert_eq!(
        app_tools[0],
        serde_json::json!({
            "name": "get_application",
            "continues": false,
            "records_calibration": false,
            "description": "Fetches the full record of a single application by id: company, role, every score, the pipeline stage, and extra stats. Call this to reason about the current state of one application.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The application id (UUID) to fetch." },
                    "take_ownership": {
                        "type": "boolean",
                        "description": "When true, also links this application to this conversation."
                    }
                },
                "required": ["id"]
            }
        }),
        "the Applications bag's first tool is get_application: {value}"
    );
    assert_eq!(
        app_tools[1],
        serde_json::json!({
            "name": "update_application",
            "continues": false,
            "records_calibration": false,
            "description": "Partially updates an existing application. Only the fields present in `fields` are changed: an absent field is untouched, a value sets the column, and an explicit null on a numeric field clears the column to NULL (on the other fields, null behaves like absent). Any real change — including a clear — bumps the application's revision, a no-op does not. Returns the updated record. Updating an application also links it to this conversation.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The application id (UUID) to update." },
                    "fields": {
                        "type": "object",
                        "description": "The fields to set; only listed fields are changed.",
                        "properties": {
                            "company": { "type": "string" },
                            "company_score": { "type": ["integer", "null"] },
                            "llm_score": { "type": ["integer", "null"] },
                            "source": { "type": "string" },
                            "resume_version": { "type": "string" },
                            "job_title": { "type": "string" },
                            "job_description": { "type": "string" },
                            "applicants": { "type": ["integer", "null"] },
                            "cover_letter": { "type": "string" },
                            "response_delay": { "type": ["integer", "null"] },
                            "initial_response": { "type": "string" },
                            "interview_invite": { "type": "boolean" },
                            "code_challenge": { "type": "boolean" },
                            "first_interview": { "type": "boolean" },
                            "tech_interview": { "type": "boolean" },
                            "declined_referred": { "type": "boolean" },
                            "score": { "type": ["integer", "null"] },
                            "reasons": { "type": "string" },
                            "job_type": { "type": "string" },
                            "extra_stats": { "type": "string" }
                        }
                    }
                },
                "required": ["id", "fields"]
            }
        }),
        "the Applications bag's second tool is update_application: {value}"
    );
    assert_eq!(
        app_tools[2],
        serde_json::json!({
            "name": "create_application",
            "continues": false,
            "records_calibration": false,
            "description": "Creates a new application record from the given fields, links it to this conversation, and returns the created record. Linking is a user convenience: it lets the user find, from an application, the conversations about it (a conversation's links are listed by query_applications with linked_only). Linking is non-authoritative — it does not track the application or deliver updates; the application's revision and your own observations govern. Links can also be removed by the user from the UI at any time; a missing link is not an error.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "fields": {
                        "type": "object",
                        "description": "The application fields to create.",
                        "properties": {
                            "company": { "type": "string" },
                            "company_score": { "type": "integer" },
                            "llm_score": { "type": "integer" },
                            "source": { "type": "string" },
                            "resume_version": { "type": "string" },
                            "job_title": { "type": "string" },
                            "job_description": { "type": "string" },
                            "applicants": { "type": "integer" },
                            "cover_letter": { "type": "string" },
                            "response_delay": { "type": "integer" },
                            "initial_response": { "type": "string" },
                            "interview_invite": { "type": "boolean" },
                            "code_challenge": { "type": "boolean" },
                            "first_interview": { "type": "boolean" },
                            "tech_interview": { "type": "boolean" },
                            "declined_referred": { "type": "boolean" },
                            "score": { "type": "integer" },
                            "reasons": { "type": "string" },
                            "job_type": { "type": "string" },
                            "extra_stats": { "type": "string" }
                        },
                        "required": ["company"]
                    }
                },
                "required": ["fields"]
            }
        }),
        "the Applications bag's third tool is create_application: {value}"
    );
    assert_eq!(
        app_tools[3],
        serde_json::json!({
            "name": "query_applications",
            "continues": false,
            "records_calibration": false,
            "description": "Searches applications by structured property filters (NOT raw SQL): case-insensitive substring matches on company / job_title / job_type / source, a score range, an apply_date range, and exact matches on the pipeline-stage booleans. Returns up to 10 matching records in id order (the result is flagged truncated if more match) and stamps each returned one as read at its current revision — narrow your filters to page in. At least one filter is required unless linked_only is true.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "linked_only": {
                        "type": "boolean",
                        "description": "When true, limit results to the applications this conversation is linked to. Filters are optional in this mode."
                    },
                    "filters": {
                        "type": "object",
                        "description": "The property filters; every field is optional, at least one is required unless linked_only is true.",
                        "properties": {
                            "company": { "type": "string", "description": "Case-insensitive substring match on company." },
                            "job_title": { "type": "string", "description": "Case-insensitive substring match on job_title." },
                            "job_type": { "type": "string", "description": "Case-insensitive substring match on job_type." },
                            "source": { "type": "string", "description": "Case-insensitive substring match on source." },
                            "score_min": { "type": "integer", "description": "Inclusive lower bound on score (score >= value)." },
                            "score_max": { "type": "integer", "description": "Inclusive upper bound on score (score <= value)." },
                            "apply_date_from": { "type": "string", "description": "Inclusive lower bound on apply_date (YYYY-MM-DD, optionally with HH:MM:SS, UTC)." },
                            "apply_date_to": { "type": "string", "description": "Inclusive upper bound on apply_date (YYYY-MM-DD, optionally with HH:MM:SS, UTC)." },
                            "interview_invite": { "type": "boolean", "description": "Exact match on interview_invite." },
                            "code_challenge": { "type": "boolean", "description": "Exact match on code_challenge." },
                            "first_interview": { "type": "boolean", "description": "Exact match on first_interview." },
                            "tech_interview": { "type": "boolean", "description": "Exact match on tech_interview." },
                            "declined_referred": { "type": "boolean", "description": "Exact match on declined_referred." }
                        }
                    }
                }
            }
        }),
        "the Applications bag's fourth tool is query_applications: {value}"
    );

    // Bag 1: the named **Insights** bag (plan 0046 D8) — the single
    // `query_sql` read-only SQL tool, pinned field-for-field.
    let insights = &bags[1];
    assert_eq!(insights["name"].as_str(), Some("Insights"), "second bag is the named Insights bag: {value}");
    assert_eq!(
        insights["description"].as_str(),
        Some("Query your Job Detective database directly with read-only SQL to mine patterns and statistics across your applications and conversations."),
        "bag 1 pins the user-facing description: {value}"
    );
    let insight_tools = insights["tools"].as_array().expect("the Insights bag carries a tools array: {value}");
    assert_eq!(insight_tools.len(), 1, "the Insights bag holds exactly 1 tool: {value}");
    assert_eq!(
        insight_tools[0],
        serde_json::json!({
            "name": "query_sql",
            "continues": false,
            "records_calibration": false,
            "description": "Runs a read-only SQL SELECT against the Job Detective database (the applications, calibration_questions, conversations, conversation_messages, conversation_applications, and user_background tables) and returns the matching rows as a JSON array (capped at 100 rows, with a truncation marker when more match). Use it to mine insights — patterns and statistics — across your applications and conversations — e.g. counts, distributions, and recent activity. Only SELECT statements are allowed; any write is rejected and the rejection message is returned for you to read.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "A single read-only SQL SELECT statement (no trailing semicolons). Must target the applications, calibration_questions, conversations, conversation_messages, conversation_applications, or user_background tables." }
                },
                "required": ["query"]
            }
        }),
        "the Insights bag's only tool is the query_sql spec: {value}"
    );

    // Bag 2: the named **Calibration** bag (plan 0048 inc 3, extended by
    // plan 0109 D3 and plan 0116 D3) — the `ask_calibration` in-chat Q&A
    // tool, the scoped `get_question` library getter, and the
    // `query_questions` library search, pinned field-for-field, in bag
    // member-list order.
    let calibration = &bags[2];
    assert_eq!(calibration["name"].as_str(), Some("Calibration"), "third bag is the named Calibration bag: {value}");
    assert_eq!(
        calibration["description"].as_str(),
        Some("Learn about the user's preferences and priorities through embedded in-chat Q&A — the recorded answers build the durable calibration library."),
        "bag 2 pins the user-facing description: {value}"
    );
    let calibration_tools =
        calibration["tools"].as_array().expect("the Calibration bag carries a tools array: {value}");
    assert_eq!(calibration_tools.len(), 3, "the Calibration bag holds exactly 3 tools: {value}");
    assert_eq!(
        calibration_tools[0],
        serde_json::json!({
            "name": "ask_calibration",
            "continues": true,
            "records_calibration": true,
            "description": "Asks the user a calibration question to learn about their preferences and priorities. Provide the `question` to pose and a `choices` list of option labels the user can pick from (you compose the labels). Optionally provide a `preamble` (the conversational lead-in shown in chat before the question) and a `tab_name` (the input tab's label when several questions are asked at once) — neither is saved to the questions library. The run pauses until the user answers; the tool result is the user's answer verbatim — either the label of the choice they picked, their free-form text, or the skip signal `[skipped]` if they chose to skip. A `[skipped]` result means the user declined to answer: proceed without that information. Use this to calibrate your advice to the user's stated preferences.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "preamble": {
                        "type": "string",
                        "description": "An optional conversational lead-in shown in chat before the question (why you're asking, a transition). Kept out of `question` so the questions library stays clean; not saved to the library."
                    },
                    "question": { "type": "string", "description": "The calibration question to pose to the user." },
                    "choices": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "The option labels the user can pick from (you compose these)."
                    },
                    "tab_name": {
                        "type": "string",
                        "description": "A label for the input tab; useful only when several questions are asked at once. Not saved to the questions library."
                    }
                },
                "required": ["question", "choices"]
            }
        }),
        "the Calibration bag's first tool is the ask_calibration spec: {value}"
    );
    assert_eq!(
        calibration_tools[1],
        serde_json::json!({
            "name": "get_question",
            "continues": false,
            "records_calibration": false,
            "description": "Fetches the recorded answer of a single calibration question by id: the current answer (latest state — any edit the user has made since it was asked is reflected) and its metadata (created_at, background_included, created_by — the provenance: 'user' for a manual record, the model id for a model-derived row, null when unknown). The question text is not repeated — you already have it from `query_questions` (id + question). Use the question id from the `(question_id: ...)` line stamped into the tool result of a recorded calibration answer. Call this to recall exactly what the user answered before reasoning about it.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The calibration question id (UUID) to fetch." }
                },
                "required": ["id"]
            }
        }),
        "the Calibration bag's second tool is the get_question spec: {value}"
    );
    assert_eq!(
        calibration_tools[2],
        serde_json::json!({
            "name": "query_questions",
            "continues": false,
            "records_calibration": false,
            "description": "Run it parameterless to list the calibration questions the user has answered that are not included in the saved user background yet — that is its main purpose. Returns {\"truncated\": bool, \"limit\": 10, \"questions\": [{\"id\": string, \"question\": string}]}: at most 10 questions in insertion order, truncated: true when more matched. No answer is returned (call get_question with an id for the full record) and there is no staleness marker (the question text is static). A row is not-included (background_included = 0) when the LLM inclusion pass judged it so — the pass rewrites the flag wholesale on every validating save, judging each recorded answer against the saved background. A search query is an optional case-insensitive substring filter over the question text only (answers are not searched). search_deep: true is a secondary capability: it lifts the not-included restriction to the whole library, but questions already included are already reflected in the user background (visible in the system prompt), so a deep search probably duplicates what you already know.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Optional case-insensitive substring to match against the question text (answers are not searched)."
                    },
                    "search_deep": {
                        "type": "boolean",
                        "description": "When true, include questions already included in the saved background. The default (false) is restricted to questions not included in the saved background. Defaults to false."
                    }
                }
            }
        }),
        "the Calibration bag's third tool is the query_questions spec (plan 0116 D3): {value}"
    );

    // Bag 3: the **Miscellaneous** default bag (registry-last), collecting
    // every tool not named in a named bag — today EMPTY: every registered
    // tool is named in a named bag (the test-only `puzzle` and `mock_calibrate`
    // were removed from the registry).
    let miscellaneous = &bags[3];
    assert_eq!(
        miscellaneous["name"].as_str(),
        Some("Miscellaneous"),
        "fourth bag is the Miscellaneous default bag: {value}"
    );
    assert_eq!(
        miscellaneous["description"].as_str(),
        Some("Uncategorized tools: demos and tools not yet in a named bag."),
        "bag 3 pins the user-facing description: {value}"
    );
    let misc_tools = miscellaneous["tools"].as_array().expect("the Miscellaneous bag carries a tools array: {value}");
    assert_eq!(
        misc_tools.len(),
        0,
        "the Miscellaneous bag holds no tools (every registered tool is named in a bag): {value}"
    );

    // Flattened uniqueness: no tool in two bags (the wire's `tools` array
    // is rebuilt from this flattened order, so a duplicate would break it).
    let names: Vec<&str> = bags
        .iter()
        .flat_map(|bag| {
            bag["tools"]
                .as_array()
                .expect("every bag carries a tools array")
                .iter()
                .map(|tool| tool["name"].as_str().expect("every tool carries a name"))
        })
        .collect();
    let mut unique = names.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(names.len(), unique.len(), "flattened bag tool names are unique (no tool in two bags): {names:?}");
}

/// `PUT`/`GET /user-background`: store distinctive content, then read it
/// back — the GET returns the stored content VERBATIM (field name
/// `content`, no LLM involvement).
///
/// The roundtrip save is a D8 assume-all save (`validate: false`, plan
/// 0128): it skips the inclusion pass entirely, so no LLM call is made and
/// the "no LLM involvement" claim holds. The roundtrip runs on `key=test`, a
/// structurally isolated row — it can never touch the real `key='default'`
/// background the frontend reads. The test key is deleted on the way out so
/// the run leaves no row behind.
#[tokio::test]
async fn user_background_roundtrip() {
    let client = reqwest::Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let url = format!("{base_url}/user-background?key=test");
    let content = format!("smoke user background {}", uuid::Uuid::new_v4());

    let (status, body) = put_json_status(
        &client,
        &url,
        &serde_json::json!({ "content": content, "validate": false, "created_by": "test" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "body: {body}");
    let put_value: serde_json::Value =
        serde_json::from_str(&body).unwrap_or_else(|_| panic!("PUT body is valid JSON: {body}"));
    assert_eq!(put_value["content"].as_str(), Some(content.as_str()), "PUT returns the stored content: {put_value}");

    let resp = client.get(&url).send().await.expect("GET /user-background transport error");

    assert_eq!(resp.status(), StatusCode::OK);
    let get_value: serde_json::Value = resp.json().await.expect("GET body is valid JSON");
    assert_eq!(
        get_value["content"].as_str(),
        Some(content.as_str()),
        "GET returns the stored content verbatim: {get_value}"
    );

    // Clean the test key so the run leaves no row behind (direct SQL, like the
    // other guards; a failed cleanup surfaces rather than being swallowed).
    let pool = get_db_pool().await;
    sqlx::query!("DELETE FROM user_background WHERE key = ?", "test")
        .execute(&pool)
        .await
        .expect("cleanup: failed to delete the test user_background key");
}
