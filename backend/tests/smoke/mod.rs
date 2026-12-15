use reqwest::StatusCode;

use crate::testkit::{asserts, check_backend, get_backend_url, get_db_pool, post_json_status, put_json_status};

#[tokio::test]
async fn post_applications_200() {
    let client = reqwest::Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let marker = format!("smoke-app-{}", uuid::Uuid::new_v4());
    let (status, body) = post_json_status(
        &client,
        &format!("{base_url}/applications"),
        &serde_json::json!({ "company_name": marker, "job_title": "Smoke Role", "action_state": "to_apply" }),
    )
    .await;

    asserts::status(status, StatusCode::OK);
    let value: serde_json::Value =
        serde_json::from_str(&body).unwrap_or_else(|_| panic!("response body is valid JSON: {body}"));
    let id = value["id"].as_str().expect("response contains an id field").to_string();

    let pool = get_db_pool().await;
    let company_name = sqlx::query_scalar!("SELECT company_name FROM applications WHERE id = ?", id)
        .fetch_one(&pool)
        .await
        .expect("created application row exists in the database");
    assert_eq!(company_name, marker, "stored company must be the sent marker");

    sqlx::query!("DELETE FROM applications WHERE company_name = ?", &marker)
        .execute(&pool)
        .await
        .expect("cleanup: failed to delete the smoke-app row");
}

#[tokio::test]
async fn get_models_200() {
    let client = reqwest::Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let resp = client.get(format!("{base_url}/models")).send().await.expect("GET /models transport error");

    asserts::status(resp.status(), StatusCode::OK);
    let value: serde_json::Value = resp.json().await.expect("models response body is valid JSON");

    let models = value["models"].as_array().expect("response is an object with a 'models' array");
    assert_eq!(models.len(), 2, "the mock list has exactly 2 entries: {value}");
    asserts::field(
        &value,
        "/models/0",
        &serde_json::json!({ "id": "mock-chat-v1", "name": "Mock Chat", "provider": "Mock" }),
    );
    asserts::field(
        &value,
        "/models/1",
        &serde_json::json!({ "id": "mock-insights-v1", "name": "Mock Insights", "provider": "Mock" }),
    );
}

#[tokio::test]
async fn get_tools_200() {
    let client = reqwest::Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let resp = client.get(format!("{base_url}/tools")).send().await.expect("GET /tools transport error");

    asserts::status(resp.status(), StatusCode::OK);
    let value: serde_json::Value = resp.json().await.expect("tools response body is valid JSON");

    let bags = value["bags"].as_array().expect("response is an object with a 'bags' array");
    assert_eq!(bags.len(), 4, "the registry has exactly 4 bags: {value}");

    let applications = &bags[0];
    asserts::field(&value, "/bags/0/name", &serde_json::json!("Applications"));
    asserts::field(
        &value,
        "/bags/0/description",
        &serde_json::json!(
            "Work with the job applications you're tracking: look them up, create new ones, and record updates (stage, scores, notes)."
        ),
    );
    let app_tools = applications["tools"].as_array().expect("the Applications bag carries a tools array: {value}");
    assert_eq!(app_tools.len(), 4, "the Applications bag holds exactly 4 tools: {value}");
    asserts::field(
        &value,
        "/bags/0/tools/1",
        &serde_json::json!({
            "name": "get_application",
            "continues": false,
            "records_calibration": false,
            "description": "Fetches the full record of a single application by id: company and role context, dates, sourcing, pipeline state, outcome signals, and scores. Call this to reason about the current state of one application.",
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
    );
    asserts::field(
        &value,
        "/bags/0/tools/3",
        &serde_json::json!({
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
                            "company_name": { "type": "string" },
                            "job_title": { "type": "string" },
                            "company_score": { "type": ["number", "null"], "description": "Your score for the company, 1.0-10.0; null clears." },
                            "verdict_score": { "type": ["number", "null"], "description": "LLM verdict score, 1.0-10.0; null clears." },
                            "discovery_source": { "type": ["string", "null"], "enum": ["linkedin", "indeed", "company_site", "referral", "agency", "walk_in", "other", null] },
                            "resume_version": { "type": ["string", "null"] },
                            "job_description_text": { "type": ["string", "null"] },
                            "applicants": { "type": ["integer", "null"] },
                            "cover_letter_type": { "type": ["string", "null"], "enum": ["none", "template", "light_edit", "tailored", null] },
                            "date_applied": { "type": ["string", "null"], "description": "YYYY-MM-DD, optionally with HH:MM:SS, UTC." }
                        }
                    }
                },
                "required": ["id", "fields"]
            }
        }),
    );
    asserts::field(
        &value,
        "/bags/0/tools/0",
        &serde_json::json!({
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
                            "company_name": { "type": "string" },
                            "job_title": { "type": "string" },
                            "action_state": { "type": "string", "enum": ["to_apply", "ball_in_our_court", "awaiting_reply", "closed", "reopened"] },
                            "outcome": { "type": ["string", "null"], "enum": ["offer_accepted", "offer_declined", "rejected", "withdrawn", "ghosted", null] },
                            "company_score": { "type": ["number", "null"], "description": "Your score for the company, 1.0-10.0." },
                            "verdict_score": { "type": ["number", "null"], "description": "LLM verdict score, 1.0-10.0." },
                            "discovery_source": { "type": ["string", "null"], "enum": ["linkedin", "indeed", "company_site", "referral", "agency", "walk_in", "other", null] },
                            "resume_version": { "type": ["string", "null"] },
                            "job_description_text": { "type": ["string", "null"] },
                            "applicants": { "type": ["integer", "null"] },
                            "cover_letter_type": { "type": ["string", "null"], "enum": ["none", "template", "light_edit", "tailored", null] },
                            "date_applied": { "type": ["string", "null"], "description": "YYYY-MM-DD, optionally with HH:MM:SS, UTC." }
                        },
                        "required": ["company_name", "job_title", "action_state"]
                    }
                },
                "required": ["fields"]
            }
        }),
    );
    asserts::field(
        &value,
        "/bags/0/tools/2",
        &serde_json::json!({
            "name": "query_applications",
            "continues": false,
            "records_calibration": false,
            "description": "Searches applications by structured property filters (NOT raw SQL): case-insensitive substring matches on company_name / job_title / employment_type / discovery_source, a verdict_score range, a date_applied range, and exact matches on the tristate stage columns and outcome. Returns up to 10 matching records in id order (the result is flagged truncated if more match) and stamps each returned one as read at its current revision — narrow your filters to page in. At least one filter is required unless linked_only is true.",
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
                            "company_name": { "type": "string", "description": "Case-insensitive substring match on company_name." },
                            "job_title": { "type": "string", "description": "Case-insensitive substring match on job_title." },
                            "employment_type": { "type": "string", "description": "Case-insensitive substring match on employment_type." },
                            "discovery_source": { "type": "string", "description": "Case-insensitive substring match on discovery_source." },
                            "score_min": { "type": "number", "description": "Inclusive lower bound on verdict_score (verdict_score >= value, 1.0-10.0)." },
                            "score_max": { "type": "number", "description": "Inclusive upper bound on verdict_score (verdict_score <= value, 1.0-10.0)." },
                            "date_applied_from": { "type": "string", "description": "Inclusive lower bound on date_applied (YYYY-MM-DD, optionally with HH:MM:SS, UTC)." },
                            "date_applied_to": { "type": "string", "description": "Inclusive upper bound on date_applied (YYYY-MM-DD, optionally with HH:MM:SS, UTC)." },
                            "stage_screen": { "type": "integer", "description": "Exact match on stage_screen: 0 not applicable, 1 scheduled, 2 passed, -1 failed." },
                            "stage_interview_1": { "type": "integer", "description": "Exact match on stage_interview_1: 0 not applicable, 1 scheduled, 2 passed, -1 failed." },
                            "stage_interview_2": { "type": "integer", "description": "Exact match on stage_interview_2: 0 not applicable, 1 scheduled, 2 passed, -1 failed." },
                            "stage_interview_3": { "type": "integer", "description": "Exact match on stage_interview_3: 0 not applicable, 1 scheduled, 2 passed, -1 failed." },
                            "stage_trial": { "type": "integer", "description": "Exact match on stage_trial: 0 not applicable, 1 scheduled, 2 passed, -1 failed." },
                            "outcome": { "type": "string", "enum": ["offer_accepted", "offer_declined", "rejected", "withdrawn", "ghosted"], "description": "Exact match on outcome." }
                        }
                    }
                }
            }
        }),
    );

    let insights = &bags[2];
    asserts::field(&value, "/bags/2/name", &serde_json::json!("Insights"));
    asserts::field(
        &value,
        "/bags/2/description",
        &serde_json::json!(
            "Query your Job Detective database directly with read-only SQL to mine patterns and statistics across your applications and conversations."
        ),
    );
    let insight_tools = insights["tools"].as_array().expect("the Insights bag carries a tools array: {value}");
    assert_eq!(insight_tools.len(), 1, "the Insights bag holds exactly 1 tool: {value}");
    asserts::field(
        &value,
        "/bags/2/tools/0",
        &serde_json::json!({
            "name": "query_sql",
            "continues": false,
            "records_calibration": false,
            "description": "Runs a read-only SQL SELECT against the Job Detective database (the applications, calibration_questions, content_blocks, conversations, conversation_messages, conversation_applications, and user_background tables) and returns the matching rows as a JSON array (capped at 100 rows, with a truncation marker when more match). Use it to mine insights — patterns and statistics — across your applications and conversations — e.g. counts, distributions, and recent activity. The content_blocks columns payload and meta are JSON-encoded TEXT; JSON1 is enabled, so json_extract, json_each, and ->> work on them directly. conversation_messages stores every variant as a separate row (branching and forking add rows; an edit rewrites a node's content in place) — the path the user currently views is derived by walking from the tree root and, wherever a node has multiple children, taking the child whose variant equals that node's branch_viewed_child_variant, so 'what the user saw' stats must filter to that derived path while 'everything ever generated' stats may aggregate all rows. Only SELECT statements are allowed; any write is rejected and the rejection message is returned for you to read.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "A single read-only SQL SELECT statement (no trailing semicolons). Must target the applications, calibration_questions, content_blocks, conversations, conversation_messages, conversation_applications, or user_background tables." }
                },
                "required": ["query"]
            }
        }),
    );

    let calibration = &bags[1];
    asserts::field(&value, "/bags/1/name", &serde_json::json!("Calibration"));
    asserts::field(
        &value,
        "/bags/1/description",
        &serde_json::json!(
            "Learn about the user's preferences and priorities through embedded in-chat Q&A — the recorded answers build the durable calibration library."
        ),
    );
    let calibration_tools =
        calibration["tools"].as_array().expect("the Calibration bag carries a tools array: {value}");
    assert_eq!(calibration_tools.len(), 3, "the Calibration bag holds exactly 3 tools: {value}");
    asserts::field(
        &value,
        "/bags/1/tools/0",
        &serde_json::json!({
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
    );
    asserts::field(
        &value,
        "/bags/1/tools/1",
        &serde_json::json!({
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
    );
    asserts::field(
        &value,
        "/bags/1/tools/2",
        &serde_json::json!({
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
    );

    let miscellaneous = &bags[3];
    asserts::field(&value, "/bags/3/name", &serde_json::json!("Miscellaneous"));
    asserts::field(
        &value,
        "/bags/3/description",
        &serde_json::json!("Uncategorized tools: demos and tools not yet in a named bag."),
    );
    let misc_tools = miscellaneous["tools"].as_array().expect("the Miscellaneous bag carries a tools array: {value}");
    assert_eq!(
        misc_tools.len(),
        0,
        "the Miscellaneous bag holds no tools (every registered tool is named in a bag): {value}"
    );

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
        &serde_json::json!({ "content": content, "validate": false, "created_by": "test", "generate_reasoning": true }),
    )
    .await;

    asserts::status(status, StatusCode::OK);
    let put_value: serde_json::Value =
        serde_json::from_str(&body).unwrap_or_else(|_| panic!("PUT body is valid JSON: {body}"));
    asserts::field(&put_value, "/content", &serde_json::json!(content));

    let resp = client.get(&url).send().await.expect("GET /user-background transport error");

    asserts::status(resp.status(), StatusCode::OK);
    let get_value: serde_json::Value = resp.json().await.expect("GET body is valid JSON");
    asserts::field(&get_value, "/content", &serde_json::json!(content));

    let pool = get_db_pool().await;
    sqlx::query!("DELETE FROM user_background WHERE key = ?", "test")
        .execute(&pool)
        .await
        .expect("cleanup: failed to delete the test user_background key");
}
