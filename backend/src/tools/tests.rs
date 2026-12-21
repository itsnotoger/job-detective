use super::*;
use crate::db::{AppState, ProviderType};
use crate::models::Application;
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
        chat_path_override: None,
        models_path_override: None,
        provider_type: ProviderType::Mock,
        max_completion_tokens: crate::llm::DEFAULT_MAX_COMPLETION_TOKENS,
        thinking_budget_tokens: crate::llm::anthropic::DEFAULT_THINKING_BUDGET_TOKENS,
        client: reqwest::Client::new(),
        system_prompt: String::new(),
        derive_prompt: String::new(),
        inclusion_prompt: String::new(),
        fetch_prompt: String::new(),
        round_limit_eval_prompt: String::new(),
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
    let cases: [(&str, serde_json::Value, &str); 24] = [
        ("get_application", serde_json::json!({}), "get_application requires a string `id`"),
        ("get_application", serde_json::json!({"id": 42}), "get_application requires a string `id`"),
        ("update_progress", serde_json::json!({}), "missing field `application_id`"),
        ("update_progress", serde_json::json!({"application_id": "a"}), "missing field `activity_log_entry`"),
        (
            "update_progress",
            serde_json::json!({"application_id": "a", "activity_log_entry": "n", "company_name": "X"}),
            "unknown field `company_name`",
        ),
        ("edit_job_details", serde_json::json!({}), "missing field `application_id`"),
        (
            "edit_job_details",
            serde_json::json!({"application_id": "a", "action_state": "closed"}),
            "unknown field `action_state`",
        ),
        ("create_application", serde_json::json!({}), "missing field `company_name`"),
        ("create_application", serde_json::json!({"fields": {"company_name": "X"}}), "unknown field `fields`"),
        (
            "create_application",
            serde_json::json!({"company_name": "X", "job_title": "Y", "action_state": "to_apply", "discovery_source": "linkedin"}),
            "missing required dossier field(s)",
        ),
        ("import_application", serde_json::json!({"fields": {"company_name": "X"}}), "unknown group 'fields'"),
        ("fetch", serde_json::json!({}), "fetch requires a string `url`"),
        ("fetch", serde_json::json!({"url": "http://x"}), "fetch requires a string `purpose`"),
        (
            "query_applications",
            serde_json::json!({"order_by": {"column": "listing_age"}}),
            "not a stored applications column",
        ),
        ("query_applications", serde_json::json!({"filters": []}), "requires an object `filters`"),
        ("query_applications", serde_json::json!({"order_by": "verdict_score"}), "`order_by` to be an object"),
        ("query_applications", serde_json::json!({"filters": {"company_name": []}}), "empty value list"),
        ("query_applications", serde_json::json!({"filters": {"stage_screen": ["bogus"]}}), "not a valid stage label"),
        (
            "query_applications",
            serde_json::json!({"filters": {"date_last_activity_older_than_days": -1}}),
            "non-negative integer",
        ),
        ("get_question", serde_json::json!({}), "get_question requires a string `id`"),
        ("pop_import_rows", serde_json::json!({}), "`count` is required and must be a positive integer"),
        ("pop_import_rows", serde_json::json!({"count": "5"}), "`count` must be a positive integer, got \"5\""),
        ("pop_import_rows", serde_json::json!({"count": 0}), "`count` must be a positive integer, got 0"),
        ("pop_import_rows", serde_json::json!({"count": -3}), "`count` must be a positive integer, got -3"),
    ];
    for (tool, input, expected) in cases {
        let err = execute_tool(&mut tx, &state, "test-model", tool, &input, &[], "conv-test").await.unwrap_err();
        assert!(matches!(err, AppError::ValidationError(_)), "{tool} {input}");
        assert!(err.to_string().contains(expected), "{tool} {input}");
    }
}

#[tokio::test]
async fn import_application_takes_the_divergent_write_path() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let out = execute_tool(
        &mut tx,
        &state,
        "test-model",
        "import_application",
        &serde_json::json!({
            "identity_class": { "company_name": "Delta Inc", "job_title": "Delta Role" },
            "journey": { "action_state": "to_apply" }
        }),
        &[],
        "conv-test",
    )
    .await
    .expect("import_application accepts a minimal payload");
    assert!(out.starts_with("@@jd-app "), "the import stamps the write-observation marker: {out}");
    let app: Application = serde_json::from_str(out.lines().last().unwrap()).expect("record JSON");
    assert_eq!(app.company_name, "Delta Inc");
    assert_eq!(app.revision, 1);
    assert_eq!(app.activity_log.as_deref(), Some(format!("[{}] imported", today_str()).as_str()));
    assert_eq!(app.date_first_response, None, "import takes values verbatim, no auto-fill");
    assert_eq!(app.nudge_count, Some(0));
    drop(tx);
}

#[tokio::test]
async fn import_application_empty_payload_hits_the_db_not_null_wall() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let err =
        execute_tool(&mut tx, &state, "test-model", "import_application", &serde_json::json!({}), &[], "conv-test")
            .await
            .unwrap_err();
    assert!(matches!(err, AppError::DatabaseError(_)), "{err}");
    assert!(err.to_string().contains("company_name"), "{err}");
    drop(tx);
}

#[tokio::test]
async fn import_application_reports_coalesced_transformations() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let out = execute_tool(
        &mut tx,
        &state,
        "test-model",
        "import_application",
        &serde_json::json!({
            "identity_class": { "company_name": "Delta Inc", "job_title": "Delta Role" },
            "journey": { "action_state": "to_apply" },
            "prep": { "discovery_source": "LinkedIn" }
        }),
        &[],
        "conv-test",
    )
    .await
    .expect("import with one foldable enum value succeeds");
    assert!(out.contains("[coalesced] discovery_source: 'LinkedIn' -> 'linkedin' (enum-fold)"), "{out}");
    let app: Application = serde_json::from_str(out.lines().last().unwrap()).expect("record JSON");
    assert_eq!(app.discovery_source.as_deref(), Some("linkedin"));
    drop(tx);
}

#[tokio::test]
async fn defer_stores_rows_and_pop_consumes_them() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let err = execute_tool(
        &mut tx,
        &state,
        "test-model",
        "defer_import_rows",
        &serde_json::json!({"bogus": 1}),
        &[],
        "conv-test",
    )
    .await
    .unwrap_err();
    assert!(matches!(err, AppError::ValidationError(_)), "{err}");
    assert!(err.to_string().contains("input rejected (3 problem(s))"), "{err}");
    assert!(err.to_string().contains("unknown input key(s): bogus"), "{err}");
    assert!(
        err.to_string().contains("accepted top-level keys: reason, payload"),
        "the push input grammar is pinned: {err}"
    );
    assert!(err.to_string().contains("`reason` is required"), "{err}");
    assert!(err.to_string().contains("`payload` is required for defer"), "{err}");

    let held_row = serde_json::json!({
        "identity_class": { "company_name": "Delta Inc", "job_title": "Delta Role" },
        "journey": { "action_state": "to_apply" }
    });
    let push_input = |reason: &str| serde_json::json!({"reason": reason, "payload": {"row": held_row, "source_row": "sheet row 2", "uncertainties": ["outcome"]}});
    let first = execute_tool(
        &mut tx,
        &state,
        "test-model",
        "defer_import_rows",
        &push_input("missing outcome"),
        &[],
        "conv-test",
    )
    .await
    .expect("first push succeeds");
    let first: serde_json::Value = serde_json::from_str(&first).expect("push result JSON");
    assert_eq!(first, serde_json::json!({"held": 1}), "the push result is the bare held count");
    let second = execute_tool(
        &mut tx,
        &state,
        "test-model",
        "defer_import_rows",
        &push_input("date ambiguous"),
        &[],
        "conv-test",
    )
    .await
    .expect("second push succeeds");
    let second: serde_json::Value = serde_json::from_str(&second).expect("push result JSON");
    assert_eq!(second, serde_json::json!({"held": 2}));

    let first_pop = execute_tool(
        &mut tx,
        &state,
        "test-model",
        "pop_import_rows",
        &serde_json::json!({"count": 1}),
        &[],
        "conv-test",
    )
    .await
    .expect("pop with count 1 succeeds");
    let first_pop: serde_json::Value = serde_json::from_str(&first_pop).expect("pop result JSON");
    let rows = first_pop["rows"].as_array().expect("rows array");
    assert_eq!(rows.len(), 1, "the pop removes at most `count` rows: {first_pop}");
    let first_reason = rows[0]["reason"].as_str().expect("pop rows carry their reason");
    assert!(
        ["date ambiguous", "missing outcome"].contains(&first_reason),
        "the popped row is one of the two held rows: {first_pop}"
    );
    assert!(rows[0].get("id").is_none(), "pop rows carry no id - the model pops the queue, not a row: {:?}", rows[0]);
    assert!(rows[0]["created_at"].as_str().is_some(), "pop rows carry created_at: {:?}", rows[0]);

    let second_pop = execute_tool(
        &mut tx,
        &state,
        "test-model",
        "pop_import_rows",
        &serde_json::json!({"count": 5}),
        &[],
        "conv-test",
    )
    .await
    .expect("pop with a count larger than the queue succeeds");
    let second_pop: serde_json::Value = serde_json::from_str(&second_pop).expect("pop result JSON");
    let rows = second_pop["rows"].as_array().expect("rows array");
    assert_eq!(rows.len(), 1, "a count larger than the queue drains exactly the remainder: {second_pop}");
    let mut reasons =
        vec![first_reason.to_string(), rows[0]["reason"].as_str().expect("pop rows carry their reason").to_string()];
    reasons.sort();
    assert_eq!(reasons, ["date ambiguous", "missing outcome"], "the two pops together return exactly the held rows");

    let empty_pop = execute_tool(
        &mut tx,
        &state,
        "test-model",
        "pop_import_rows",
        &serde_json::json!({"count": 1}),
        &[],
        "conv-test",
    )
    .await
    .expect("pop against an empty queue succeeds");
    let empty_pop: serde_json::Value = serde_json::from_str(&empty_pop).expect("pop result JSON");
    assert_eq!(empty_pop, serde_json::json!({"rows": []}), "the drained queue pops empty");

    let err = execute_tool(
        &mut tx,
        &state,
        "test-model",
        "pop_import_rows",
        &serde_json::json!({"reason": "stray"}),
        &[],
        "conv-test",
    )
    .await
    .unwrap_err();
    assert!(matches!(err, AppError::ValidationError(_)), "{err}");
    assert!(err.to_string().contains("pop_import_rows: input rejected (2 problem(s))"), "{err}");
    assert!(err.to_string().contains("unknown input key(s): reason - accepted top-level keys: count"), "{err}");
    assert!(err.to_string().contains("`count` is required and must be a positive integer"), "{err}");
    drop(tx);
}

#[test]
fn fetch_wall_detection_is_content_based() {
    let wall = "<html><form method=\"POST\" action=\"/cdn-cgi/l/chk_captcha\">recaptcha grecaptcha</form></html>";
    let markers = crate::handlers::apps::import::wall_markers_in(wall);
    assert!(markers.contains(&"grecaptcha"), "{markers:?}");
    assert!(markers.contains(&"chk_captcha"), "{markers:?}");
    let cloudflare = "<html><script src=\"/cdn-cgi/challenge-platform/script\"></script></html>";
    assert!(crate::handlers::apps::import::wall_markers_in(cloudflare).contains(&"challenge-platform"));
    assert!(crate::handlers::apps::import::wall_markers_in("<html><h1>Staff Engineer</h1></html>").is_empty());
}

#[test]
fn fetch_wall_detection_catches_rate_limit_page_served_as_200() {
    let rate_limit = "<html><body><h1>429 - Too Many Requests</h1><p>slow down</p></body></html>";
    let markers = crate::handlers::apps::import::wall_markers_in(rate_limit);
    assert!(markers.contains(&"too many requests"), "the rate-limit body is flagged: {markers:?}");
}

#[test]
fn fetch_wall_detection_ambiguous_marker_requires_corroboration() {
    let bare = "<html><body><p>the service saw too many requests during peak load</p></body></html>";
    assert!(
        crate::handlers::apps::import::wall_markers_in(bare).is_empty(),
        "a bare phrase mention in legitimate content is not a wall"
    );
    let status_corroborated = "<html><body><h1>429 - Too Many Requests</h1><p>slow down</p></body></html>";
    assert!(
        crate::handlers::apps::import::wall_markers_in(status_corroborated).contains(&"too many requests"),
        "the status-token-corroborated rate-limit page is flagged"
    );
    let prose_corroborated = "<html><body><h1>Too Many Requests</h1><p>please slow down</p></body></html>";
    assert!(
        crate::handlers::apps::import::wall_markers_in(prose_corroborated).contains(&"too many requests"),
        "the prose-corroborated rate-limit page is flagged"
    );
    let strong_alone = "<html><body><script src=\"/cdn-cgi/challenge-platform/x\"></script>grecaptcha</body></html>";
    assert!(
        crate::handlers::apps::import::wall_markers_in(strong_alone).contains(&"grecaptcha"),
        "structural markers still fire on their own"
    );
}

#[test]
fn fetch_url_denial_blocks_non_public_targets() {
    let denial = crate::handlers::apps::import::fetch_url_denial;
    for blocked in [
        "http://127.0.0.1:3004/applications",
        "http://localhost:3004/applications",
        "http://localhost./applications",
        "http://10.0.0.5/jobs",
        "http://172.16.0.1/jobs",
        "http://172.31.255.255/jobs",
        "http://192.168.1.1/jobs",
        "http://169.254.169.254/latest/meta-data/",
        "http://0.0.0.0/jobs",
        "http://[::1]/jobs",
        "http://[::]/jobs",
        "http://[fc00::1]/jobs",
        "http://[fe80::1]/jobs",
        "http://[::ffff:127.0.0.1]/jobs",
        "ftp://example.com/jobs",
        "file:///etc/passwd",
        "example.com/jobs",
    ] {
        assert!(denial(blocked, false).is_some(), "{blocked} must be denied");
    }
    for allowed in ["https://example.com/jobs", "http://93.184.216.34/jobs", "http://[2606:4700::64]/jobs"] {
        assert!(denial(allowed, false).is_none(), "{allowed} must be allowed");
    }
    assert!(denial("http://127.0.0.1:3004/jobs", true).is_none(), "the seam lifts the host restriction");
    assert!(denial("ftp://example.com/jobs", true).is_some(), "the seam never lifts the scheme restriction");
}

#[tokio::test]
async fn fetch_body_cap_rejects_oversized_response() {
    use std::io::Write as _;

    let serve = |total: usize| -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind an ephemeral local port");
        let port = listener.local_addr().expect("read the bound port").port();
        std::thread::spawn(move || {
            let Ok((mut stream, _peer)) = listener.accept() else { return };
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
            let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(10)));
            let mut head: Vec<u8> = Vec::new();
            let mut buf = [0u8; 1024];
            while !head.ends_with(b"\r\n\r\n") && head.len() < 64 * 1024 {
                match std::io::Read::read(&mut stream, &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => head.extend_from_slice(&buf[..n]),
                }
            }
            let header = format!("HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n");
            let _ = stream.write_all(header.as_bytes());
            let chunk = vec![b'x'; 64 * 1024];
            let mut written = 0usize;
            while written < total {
                let take = (total - written).min(chunk.len());
                if stream.write_all(&chunk[..take]).is_err() {
                    break;
                }
                written += take;
            }
            let _ = stream.flush();
        });
        port
    };

    let huge_port = serve(crate::handlers::apps::import::FETCH_BODY_CAP * 2);
    let huge_url = format!("http://127.0.0.1:{huge_port}/huge");
    let client = reqwest::Client::new();
    let response = client.get(&huge_url).send().await.expect("the canned server answers");
    let err = crate::handlers::apps::import::read_body_bounded(response, &huge_url).await.unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains(&format!("{}-byte cap", crate::handlers::apps::import::FETCH_BODY_CAP)),
        "the cap error states the cap: {msg}"
    );
    assert!(msg.contains("buffered "), "the cap error states the size read before aborting: {msg}");

    let small_port = serve(64);
    let small_url = format!("http://127.0.0.1:{small_port}/small");
    let response = client.get(&small_url).send().await.expect("the canned server answers");
    let body = crate::handlers::apps::import::read_body_bounded(response, &small_url)
        .await
        .expect("under the cap passes through");
    assert_eq!(body.len(), 64, "the under-cap body arrives intact");
}

#[test]
fn fetch_wall_declaration_is_first_json_key_only() {
    let declaration = r#"{"wall_detected":true,"note":"the page was a rate-limit interstitial"}"#;
    assert!(
        crate::handlers::apps::import::declares_extractor_wall(declaration),
        "the first-key declaration fires: {declaration}"
    );

    let mention_in_prompt = r#"mock fetch extract: {"note":"ok"} | system: make "wall_detected": true the first field"#;
    assert!(
        !crate::handlers::apps::import::declares_extractor_wall(mention_in_prompt),
        "an echoed system prompt is a mention, not a declaration: {mention_in_prompt}"
    );

    let mention_later_key = r#"{"note":"ok","wall_detected":true}"#;
    assert!(
        !crate::handlers::apps::import::declares_extractor_wall(mention_later_key),
        "a mention after another key is not the declaration: {mention_later_key}"
    );

    assert!(
        !crate::handlers::apps::import::declares_extractor_wall("no token here"),
        "absent token is not a declaration"
    );
}

#[test]
fn fetch_wall_declaration_requires_true_value() {
    let false_value = r#"{"wall_detected":false,"note":"the page was a rate-limit interstitial"}"#;
    assert!(
        !crate::handlers::apps::import::declares_extractor_wall(false_value),
        "a false first-key value is not a wall declaration: {false_value}"
    );

    let spaced_false = r#"{"wall_detected" : false}"#;
    assert!(
        !crate::handlers::apps::import::declares_extractor_wall(spaced_false),
        "whitespace around a false value does not turn it into a declaration: {spaced_false}"
    );

    let string_value = r#"{"wall_detected":"true"}"#;
    assert!(
        !crate::handlers::apps::import::declares_extractor_wall(string_value),
        "a string value is not the JSON literal true: {string_value}"
    );

    let spaced_true = r#"{"wall_detected": true,"note":"the page was a rate-limit interstitial"}"#;
    assert!(
        crate::handlers::apps::import::declares_extractor_wall(spaced_true),
        "whitespace around the true value does not hide the declaration: {spaced_true}"
    );
}

#[test]
fn fetch_wall_error_surface_is_uniform_and_concise() {
    use crate::handlers::apps::import::{extractor_reported_status, wall_error};

    assert_eq!(wall_error(None).to_string(), "Bad gateway: fetch: wall hit");
    assert_eq!(wall_error(Some(429)).to_string(), "Bad gateway: fetch: wall hit (HTTP 429)");

    let noisy = r#"{"wall_detected":true,"note":"the page was a rate-limit interstitial"}"#;
    assert_eq!(wall_error(extractor_reported_status(noisy)).to_string(), "Bad gateway: fetch: wall hit");

    assert_eq!(extractor_reported_status(noisy), None, "no status in the output");
    assert_eq!(extractor_reported_status(r#"{"wall_detected":true,"status":429}"#), Some(429));
    assert_eq!(extractor_reported_status(r#"{"wall_detected":true,"status_code":503}"#), Some(503));
    assert_eq!(extractor_reported_status("Too Many Requests"), Some(429), "the phrase maps to its common equivalent");
    assert_eq!(extractor_reported_status("the page says too many requests right now"), Some(429));
    assert_eq!(extractor_reported_status("a 2024 timestamp is not a status"), None, "4-digit runs are skipped");
    assert_eq!(extractor_reported_status("order 7 of 7"), None, "runs outside 100-599 are skipped");
}

#[test]
fn fetch_extraction_outer_fence_is_stripped() {
    let fenced_json = "```json\n{\"company\": \"Fenced Co\"}\n```";
    assert_eq!(
        crate::handlers::apps::import::strip_outer_code_fence(fenced_json),
        "{\"company\": \"Fenced Co\"}",
        "the opener (with language tag) and the closer are stripped"
    );
    let bare = "```\nplain body\n```";
    assert_eq!(
        crate::handlers::apps::import::strip_outer_code_fence(bare),
        "plain body",
        "a bare fence (no language tag) is stripped too"
    );
    let trailing_newline = "```json\n{\"a\":1}\n```\n";
    assert_eq!(
        crate::handlers::apps::import::strip_outer_code_fence(trailing_newline),
        "{\"a\":1}",
        "a trailing newline after the closer does not defeat detection"
    );
}

#[test]
fn fetch_extraction_inner_content_is_byte_preserved() {
    let mid_fence_mention = "```json\nfirst\n```\nsecond\n```";
    assert_eq!(
        crate::handlers::apps::import::strip_outer_code_fence(mid_fence_mention),
        "first\n```\nsecond",
        "only the outer fence lines go; a ``` line in the middle of the body stays"
    );
    let multiline = "```json\n{\"a\": \"x\",\n \"b\": [1, 2, 3]}\n```";
    assert_eq!(
        crate::handlers::apps::import::strip_outer_code_fence(multiline),
        "{\"a\": \"x\",\n \"b\": [1, 2, 3]}",
        "inner formatting (line breaks, indentation) is preserved exactly"
    );
}

#[test]
fn fetch_extraction_unfenced_or_half_fenced_is_unchanged() {
    for text in ["plain extraction output", "```json\n{\"a\":1}", "text\n```", "", "```", "```json"] {
        assert_eq!(
            crate::handlers::apps::import::strip_outer_code_fence(text),
            text,
            "no partial stripping - left as-is: {text:?}"
        );
    }
}

#[test]
fn only_the_onboarding_bag_is_default_off() {
    let registry = loaded_registry();
    let onboarding = registry.iter().find(|bag| bag.name == "Onboarding").expect("the Onboarding bag loads");
    assert!(onboarding.default_off, "the Onboarding bag carries the default-off marker file");
    let mut names: Vec<&str> = onboarding.tools.iter().map(|t| t.name.as_str()).collect();
    names.sort();
    assert_eq!(
        names,
        ["defer_import_rows", "discuss_import", "fetch", "import_application", "pop_import_rows"],
        "the Onboarding bag holds exactly the 0171 import toolset"
    );
    for bag in registry.iter().filter(|bag| bag.name != "Onboarding") {
        assert!(!bag.default_off, "bag {} ships all-on by default", bag.name);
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
    let err =
        execute_tool(&mut tx, &state, "test-model", "get_question", &serde_json::json!({ "id": id }), &[], "conv-test")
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
    let out = execute_tool(
        &mut tx,
        &state,
        "test-model",
        "get_question",
        &serde_json::json!({ "id": "q-not-1" }),
        &[],
        "conv-test",
    )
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
    let out = execute_tool(&mut tx, state, "test-model", "query_questions", input, &[], "conv-test")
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
async fn execute_tool_query_applications_zero_filters_is_a_top_n_query() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let out =
        execute_tool(&mut tx, &state, "test-model", "query_applications", &serde_json::json!({}), &[], "conv-test")
            .await
            .expect("zero filters is a valid top-N query");
    let obj: serde_json::Value =
        serde_json::from_str(out.lines().last().unwrap()).expect("the detail line parses as JSON");
    assert_eq!(obj["truncated"].as_bool(), Some(false), "{out}");
    assert_eq!(obj["limit"].as_i64(), Some(QUERY_RESULT_LIMIT as i64), "{out}");
    let ids: Vec<&str> = obj["apps"]
        .as_array()
        .expect("apps is an array")
        .iter()
        .map(|v| v["id"].as_str().expect("each row carries an id"))
        .collect();
    assert_eq!(ids, vec!["app-1", "app-2", "app-3", "app-4"], "default ordering is id ascending: {out}");
}

#[tokio::test]
async fn execute_tool_query_applications_null_filters_are_absent_not_zero_match() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let out = execute_tool(
        &mut tx,
        &state,
        "test-model",
        "query_applications",
        &serde_json::json!({
            "filters": {
                "company_name": null, "job_title": null, "employment_type": null,
                "discovery_source": null, "score_min": null, "score_max": null,
                "date_applied_from": null, "date_applied_to": null,
                "stage_screen": null, "stage_interview_1": null, "stage_interview_2": null,
                "stage_interview_3": null, "stage_trial": null, "outcome": null,
                "action_state": null, "date_last_activity_older_than_days": null
            }
        }),
        &[],
        "conv-test",
    )
    .await
    .expect("explicit-null filters deserialize to absent — the query is a valid top-N");
    let obj: serde_json::Value =
        serde_json::from_str(out.lines().last().unwrap()).expect("the detail line parses as JSON");
    assert_eq!(obj["truncated"].as_bool(), Some(false), "{out}");
    let ids: Vec<&str> = obj["apps"]
        .as_array()
        .expect("apps is an array")
        .iter()
        .map(|v| v["id"].as_str().expect("each row carries an id"))
        .collect();
    assert_eq!(ids, vec!["app-1", "app-2", "app-3", "app-4"], "null filters constrain nothing: {out}");
}

#[tokio::test]
async fn execute_tool_query_applications_rejects_unknown_top_level_keys() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;

    let err = execute_tool(
        &mut tx,
        &state,
        "test-model",
        "query_applications",
        &serde_json::json!({"fliters": {"company_name": "Acme"}}),
        &[],
        "conv-test",
    )
    .await
    .expect_err("unknown top-level keys must be rejected");
    assert!(matches!(err, AppError::ValidationError(_)), "{err}");
    let msg = err.to_string();
    assert!(msg.contains("fliters"), "the error names the offending key: {msg}");
    assert!(msg.contains("accepted top-level keys"), "the error lists accepted keys: {msg}");
    for key in ["filters", "linked_only", "order_by"] {
        assert!(msg.contains(key), "the accepted-key list includes `{key}`: {msg}");
    }

    let err = execute_tool(
        &mut tx,
        &state,
        "test-model",
        "query_applications",
        &serde_json::json!({"top_n": 5, "fliters": {}}),
        &[],
        "conv-test",
    )
    .await
    .expect_err("unknown top-level keys must be rejected");
    let msg = err.to_string();
    assert!(msg.contains("fliters") && msg.contains("top_n"), "all unknown keys are named: {msg}");

    let out = execute_tool(
        &mut tx,
        &state,
        "test-model",
        "query_applications",
        &serde_json::json!({"filters": {"company_name": "Acme"}}),
        &[],
        "conv-test",
    )
    .await
    .expect("valid input still succeeds");
    assert!(out.contains("app-1"), "valid queries still return rows: {out}");
}

fn sample_query_row(id: &str, score: i64, revision: i64) -> ApplicationQueryRow {
    ApplicationQueryRow {
        id: id.to_string(),
        company_name: format!("company-{id}"),
        job_title: format!("role-{id}"),
        action_state: "to_apply".to_string(),
        outcome: None,
        next_action: None,
        verdict_score: Some(score as f64),
        company_score: None,
        stage_screen: None,
        stage_interview_1: None,
        stage_interview_2: None,
        stage_interview_3: None,
        stage_trial: None,
        date_posted: None,
        date_applied: None,
        date_first_response: None,
        date_last_activity: None,
        revision,
    }
}

#[test]
fn format_query_result_marks_each_app_then_the_json_object() {
    let apps = vec![sample_query_row("id-1", 1, 3), sample_query_row("id-2", 2, 7)];
    let out = format_query_result(&apps, false).expect("known-good sample rows serialize");
    let lines: Vec<&str> = out.split('\n').collect();
    assert_eq!(lines.len(), 3, "{out}");
    assert_eq!(lines[0], "@@jd-app id-1 read observed:3");
    assert_eq!(lines[1], "@@jd-app id-2 read observed:7");
    assert_eq!(
        lines[2],
        r#"{"truncated":false,"limit":10,"apps":[{"id":"id-1","company_name":"company-id-1","job_title":"role-id-1","action_state":"to_apply","outcome":null,"next_action":null,"verdict_score":1.0,"company_score":null,"stage_screen":null,"stage_interview_1":null,"stage_interview_2":null,"stage_interview_3":null,"stage_trial":null,"date_posted":null,"date_applied":null,"date_first_response":null,"date_last_activity":null,"revision":3},{"id":"id-2","company_name":"company-id-2","job_title":"role-id-2","action_state":"to_apply","outcome":null,"next_action":null,"verdict_score":2.0,"company_score":null,"stage_screen":null,"stage_interview_1":null,"stage_interview_2":null,"stage_interview_3":null,"stage_trial":null,"date_posted":null,"date_applied":null,"date_first_response":null,"date_last_activity":null,"revision":7}]}"#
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
    let apps: Vec<ApplicationQueryRow> =
        (0..(n + 2)).map(|i| sample_query_row(&format!("id-{i}"), i as i64, i as i64)).collect();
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
                action_state              TEXT NOT NULL CHECK (action_state IN ('to_apply', 'our_turn', 'their_turn', 'closed', 'reopened')),
                next_action               TEXT,
                nudge_count               INTEGER,
                date_last_nudge           TEXT,
                stage_screen              TEXT CHECK (stage_screen IN ('not_applicable', 'scheduled', 'passed', 'failed')),
                stage_interview_1         TEXT CHECK (stage_interview_1 IN ('not_applicable', 'scheduled', 'passed', 'failed')),
                stage_interview_2         TEXT CHECK (stage_interview_2 IN ('not_applicable', 'scheduled', 'passed', 'failed')),
                stage_interview_3         TEXT CHECK (stage_interview_3 IN ('not_applicable', 'scheduled', 'passed', 'failed')),
                stage_trial               TEXT CHECK (stage_trial IN ('not_applicable', 'scheduled', 'passed', 'failed')),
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

    sqlx::query(
        "CREATE TABLE import_deferred_rows (
                id TEXT PRIMARY KEY NOT NULL,
                conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
                created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
                reason TEXT NOT NULL,
                payload TEXT NOT NULL
            )",
    )
    .execute(&db)
    .await
    .expect("failed to create the import_deferred_rows table");

    type AppSeedRow<'a> = (&'a str, &'a str, &'a str, f64, &'a str, &'a str, i64);
    let rows: [AppSeedRow; 4] = [
        ("app-1", "Acme Corp", "full_time", 8.0, "scheduled", "2026-01-15 10:00:00", 1),
        ("app-2", "Acme Widgets", "contract", 5.0, "not_applicable", "2026-03-20 09:30:00", 2),
        ("app-3", "Beta Labs", "full_time", 9.0, "passed", "2026-05-01 08:00:00", 3),
        ("app-4", "Gamma Systems", "part_time", 3.0, "failed", "2026-07-04 12:00:00", 4),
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
        chat_path_override: None,
        models_path_override: None,
        provider_type: ProviderType::Mock,
        max_completion_tokens: crate::llm::DEFAULT_MAX_COMPLETION_TOKENS,
        thinking_budget_tokens: crate::llm::anthropic::DEFAULT_THINKING_BUDGET_TOKENS,
        client: reqwest::Client::new(),
        system_prompt: String::new(),
        derive_prompt: String::new(),
        inclusion_prompt: String::new(),
        fetch_prompt: String::new(),
        round_limit_eval_prompt: String::new(),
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

fn dossier_payload() -> serde_json::Value {
    serde_json::json!({
        "company_name": "Delta Inc",
        "job_title": "Delta Role",
        "action_state": "to_apply",
        "verdict_score": 5.0,
        "company_score": 5.0,
        "boilerplate": "medium",
        "integrity": "mixed",
        "energy_draw": "medium",
        "normalized_role": "delta role",
        "seniority": "general",
        "work_arrangement": "remote",
        "employment_type": "full_time",
        "location": "Delta City",
        "job_description_text": "Delta JD text",
        "discovery_source": "other"
    })
}

#[tokio::test]
async fn update_guard_blocks_a_never_observed_application() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let err = execute_tool(
        &mut tx,
        &state,
        "test-model",
        "update_progress",
        &serde_json::json!({ "application_id": "app-1", "activity_log_entry": "guard probe", "verdict_score": 9 }),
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
    let created =
        execute_tool(&mut tx, &state, "test-model", "create_application", &dossier_payload(), &[], "conv-test")
            .await
            .unwrap();
    let created_app: Application = serde_json::from_str(created.lines().last().unwrap()).expect("create result JSON");
    let input = input_with_marker(&created);
    let out = execute_tool(
        &mut tx,
        &state,
        "test-model",
        "update_progress",
        &serde_json::json!({ "application_id": created_app.id, "activity_log_entry": "guard probe", "verdict_score": 4 }),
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
        &state,
        "test-model",
        "update_progress",
        &serde_json::json!({ "application_id": "app-2", "activity_log_entry": "guard probe", "verdict_score": 6 }),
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
async fn update_guard_rejects_an_observed_revision_above_live() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let input = input_with_marker("@@jd-app app-1 read observed:99");
    let err = execute_tool(
        &mut tx,
        &state,
        "test-model",
        "update_progress",
        &serde_json::json!({ "application_id": "app-1", "activity_log_entry": "guard probe", "verdict_score": 9 }),
        &input,
        "conv-test",
    )
    .await
    .unwrap_err();
    let msg = err.to_string();
    assert!(matches!(err, AppError::ValidationError(_)));
    assert!(msg.contains("you observed revision 99, live is 1"), "{msg}");
    drop(tx);
    let app = fetch_application(&state.db, "app-1").await.unwrap();
    assert_eq!(app.verdict_score, Some(8.0));
    assert_eq!(app.revision, 1);
}

#[tokio::test]
async fn update_guard_falls_through_for_an_unknown_id() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let err = execute_tool(
        &mut tx,
        &state,
        "test-model",
        "update_progress",
        &serde_json::json!({ "application_id": "ghost", "activity_log_entry": "guard probe" }),
        &[],
        "conv-test",
    )
    .await
    .unwrap_err();
    assert!(matches!(err, AppError::NotFound(_)));
    assert!(err.to_string().contains("application ghost not found"));
}

fn today_str() -> String {
    chrono::Utc::now().format("%Y-%m-%d").to_string()
}

async fn write_tool_record(
    state: &AppState,
    tx: &mut SqliteTransaction<'_>,
    tool: &str,
    app_id: &str,
    observed_rev: i64,
    payload: serde_json::Value,
) -> Result<Application, AppError> {
    let input = input_with_marker(&format!("@@jd-app {app_id} read observed:{observed_rev}"));
    let out = execute_tool(tx, state, "test-model", tool, &payload, &input, "conv-test").await?;
    Ok(serde_json::from_str(out.lines().last().unwrap()).expect("tool output ends with the record JSON"))
}

#[tokio::test]
async fn progress_outcome_forces_closed_and_clears_next_action() {
    let state = seeded_applications_state().await;
    sqlx::query(
        "UPDATE applications SET action_state = 'our_turn', next_action = 'Reply with availability' WHERE id = 'app-1'",
    )
    .execute(&state.db)
    .await
    .expect("failed to seed the live-state row");
    let mut tx = tool_tx(&state).await;
    let today = today_str();
    let app = write_tool_record(
        &state,
        &mut tx,
        "update_progress",
        "app-1",
        1,
        serde_json::json!({
            "application_id": "app-1",
            "activity_log_entry": "Rejection arrived",
            "action_state": "our_turn",
            "outcome": "rejected",
            "rejection_reason_enum": "automated"
        }),
    )
    .await
    .expect("valid progress call");
    assert_eq!(app.action_state, "closed");
    assert_eq!(app.outcome.as_deref(), Some("rejected"));
    assert_eq!(app.next_action, None);
    assert_eq!(app.date_first_response.as_deref(), Some(today.as_str()));
    assert_eq!(app.revision, 2);
    let log = app.activity_log.expect("the required note appended a dated line");
    assert!(log.contains(&format!("[{today}] Rejection arrived")), "{log}");
    drop(tx);
}

#[tokio::test]
async fn progress_next_action_clear_is_loud_in_the_result() {
    let state = seeded_applications_state().await;
    sqlx::query(
        "UPDATE applications SET action_state = 'our_turn', next_action = 'Reply with availability' WHERE id = 'app-1'",
    )
    .execute(&state.db)
    .await
    .expect("failed to seed the live-state row");
    let mut tx = tool_tx(&state).await;
    let input = input_with_marker("@@jd-app app-1 read observed:1");
    let out = execute_tool(
        &mut tx,
        &state,
        "test-model",
        "update_progress",
        &serde_json::json!({
            "application_id": "app-1",
            "activity_log_entry": "Waiting on them now",
            "action_state": "their_turn",
            "next_action": "Check back Friday"
        }),
        &input,
        "conv-test",
    )
    .await
    .expect("valid progress call");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 3, "marker, the clear note, then the record JSON: {out}");
    assert_eq!(lines[0], "@@jd-app app-1 write observed:2", "{out}");
    assert!(lines[1].contains("next_action cleared"), "the cleared field is named: {out}");
    assert!(lines[1].contains("their_turn"), "the resulting state is named: {out}");
    let app: Application = serde_json::from_str(lines[2]).expect("the last line is the record JSON: {out}");
    assert_eq!(app.action_state, "their_turn");
    assert_eq!(app.next_action, None, "the passed next_action did not persist");
    assert_eq!(app.revision, 2);
    drop(tx);
}

#[tokio::test]
async fn progress_next_action_clear_is_loud_when_only_the_row_carries_one() {
    let state = seeded_applications_state().await;
    sqlx::query(
        "UPDATE applications SET action_state = 'our_turn', next_action = 'Reply with availability' WHERE id = 'app-1'",
    )
    .execute(&state.db)
    .await
    .expect("failed to seed the live-state row");
    let mut tx = tool_tx(&state).await;
    let input = input_with_marker("@@jd-app app-1 read observed:1");
    let out = execute_tool(
        &mut tx,
        &state,
        "test-model",
        "update_progress",
        &serde_json::json!({
            "application_id": "app-1",
            "activity_log_entry": "Ghosted, moving on",
            "outcome": "ghosted"
        }),
        &input,
        "conv-test",
    )
    .await
    .expect("valid close");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 3, "the row's next_action was cleared, so the note is present: {out}");
    assert_eq!(lines[0], "@@jd-app app-1 write observed:2", "{out}");
    assert!(lines[1].contains("next_action cleared"), "{out}");
    assert!(lines[1].contains("closed"), "the resulting state is named: {out}");
    let app: Application = serde_json::from_str(lines[2]).expect("the last line is the record JSON: {out}");
    assert_eq!(app.action_state, "closed");
    assert_eq!(app.next_action, None, "the row's next_action did not persist");
    drop(tx);
}

#[tokio::test]
async fn progress_close_without_any_next_action_is_quiet() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let input = input_with_marker("@@jd-app app-1 read observed:1");
    let out = execute_tool(
        &mut tx,
        &state,
        "test-model",
        "update_progress",
        &serde_json::json!({
            "application_id": "app-1",
            "activity_log_entry": "Ghosted, moving on",
            "action_state": "closed",
            "outcome": "ghosted"
        }),
        &input,
        "conv-test",
    )
    .await
    .expect("valid close");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 2, "nothing was cleared, so no note: {out}");
    assert_eq!(lines[0], "@@jd-app app-1 write observed:2", "{out}");
    let app: Application = serde_json::from_str(lines[1]).expect("the last line is the record JSON: {out}");
    assert_eq!(app.action_state, "closed");
    assert_eq!(app.next_action, None);
    drop(tx);
}

#[tokio::test]
async fn progress_next_action_persistence_is_quiet() {
    let state = seeded_applications_state().await;
    sqlx::query(
        "UPDATE applications SET action_state = 'our_turn', next_action = 'Reply with availability' WHERE id = 'app-1'",
    )
    .execute(&state.db)
    .await
    .expect("failed to seed the live-state row");
    let mut tx = tool_tx(&state).await;
    let input = input_with_marker("@@jd-app app-1 read observed:1");
    let out = execute_tool(
        &mut tx,
        &state,
        "test-model",
        "update_progress",
        &serde_json::json!({
            "application_id": "app-1",
            "activity_log_entry": "Still on us",
            "action_state": "our_turn",
            "next_action": "Send follow-up draft"
        }),
        &input,
        "conv-test",
    )
    .await
    .expect("valid progress call");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 2, "next_action persisted, so no clear note: {out}");
    assert_eq!(lines[0], "@@jd-app app-1 write observed:2", "{out}");
    let app: Application = serde_json::from_str(lines[1]).expect("the last line is the record JSON: {out}");
    assert_eq!(app.action_state, "our_turn");
    assert_eq!(app.next_action.as_deref(), Some("Send follow-up draft"));
    drop(tx);
}

#[tokio::test]
async fn progress_reopen_preserves_prior_outcome() {
    let state = seeded_applications_state().await;
    sqlx::query("UPDATE applications SET action_state = 'closed', outcome = 'rejected' WHERE id = 'app-1'")
        .execute(&state.db)
        .await
        .expect("failed to seed the closed row");
    let mut tx = tool_tx(&state).await;
    let app = write_tool_record(
        &state,
        &mut tx,
        "update_progress",
        "app-1",
        1,
        serde_json::json!({ "application_id": "app-1", "activity_log_entry": "They actually replied", "action_state": "reopened" }),
    )
    .await
    .expect("reopen of a row with an outcome on record");
    assert_eq!(app.action_state, "reopened");
    assert_eq!(app.outcome.as_deref(), Some("rejected"));
    assert_eq!(app.date_first_response, None);
    assert_eq!(app.revision, 2);
    drop(tx);
}

#[tokio::test]
async fn progress_reopen_without_outcome_is_a_loud_error() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let err = write_tool_record(
        &state,
        &mut tx,
        "update_progress",
        "app-1",
        1,
        serde_json::json!({ "application_id": "app-1", "activity_log_entry": "Reopen probe", "action_state": "reopened" }),
    )
    .await
    .unwrap_err();
    let msg = err.to_string();
    assert!(matches!(err, AppError::ValidationError(_)));
    assert!(msg.contains("cannot be reopened"), "{msg}");
    assert!(msg.contains("outcome is NULL"), "{msg}");
    drop(tx);
    let app = fetch_application(&state.db, "app-1").await.unwrap();
    assert_eq!(app.revision, 1);
    assert_eq!(app.action_state, "to_apply");
}

#[tokio::test]
async fn progress_close_without_outcome_is_a_loud_error() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let err = write_tool_record(
        &state,
        &mut tx,
        "update_progress",
        "app-1",
        1,
        serde_json::json!({ "application_id": "app-1", "activity_log_entry": "Close probe", "action_state": "closed" }),
    )
    .await
    .unwrap_err();
    let msg = err.to_string();
    assert!(matches!(err, AppError::ValidationError(_)));
    assert!(msg.contains("no terminal outcome on record"), "{msg}");
    drop(tx);
    let app = fetch_application(&state.db, "app-1").await.unwrap();
    assert_eq!(app.revision, 1);
    assert_eq!(app.action_state, "to_apply");
}

#[tokio::test]
async fn progress_live_state_forces_outcome_null() {
    let state = seeded_applications_state().await;
    sqlx::query("UPDATE applications SET action_state = 'closed', outcome = 'rejected' WHERE id = 'app-1'")
        .execute(&state.db)
        .await
        .expect("failed to seed the closed row");
    let mut tx = tool_tx(&state).await;
    let app = write_tool_record(
        &state,
        &mut tx,
        "update_progress",
        "app-1",
        1,
        serde_json::json!({ "application_id": "app-1", "activity_log_entry": "They replied after all", "action_state": "our_turn" }),
    )
    .await
    .expect("live-state transition");
    assert_eq!(app.action_state, "our_turn");
    assert_eq!(app.outcome, None);
    assert_eq!(app.revision, 2);
    drop(tx);
}

#[tokio::test]
async fn progress_call_without_evidence_does_not_auto_set_first_response() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let today = today_str();
    let app = write_tool_record(
        &state,
        &mut tx,
        "update_progress",
        "app-1",
        1,
        serde_json::json!({ "application_id": "app-1", "activity_log_entry": "Applied today", "date_applied": "2026-12-15" }),
    )
    .await
    .expect("valid progress call");
    assert_eq!(app.date_first_response, None);
    assert_eq!(app.date_applied.as_deref(), Some("2026-12-15"));
    assert_eq!(app.date_last_activity.as_deref(), Some(today.as_str()));
    assert_eq!(app.revision, 2);
    drop(tx);
}

#[tokio::test]
async fn progress_stage_updates_store_labels_directly_with_last_wins() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let today = today_str();
    let app = write_tool_record(
        &state,
        &mut tx,
        "update_progress",
        "app-1",
        1,
        serde_json::json!({
            "application_id": "app-1",
            "activity_log_entry": "Stages updated",
            "stage_updates": [
                { "stage": "screen", "status": "scheduled" },
                { "stage": "interview_1", "status": "passed" },
                { "stage": "trial", "status": "not_applicable" },
                { "stage": "screen", "status": "failed" }
            ]
        }),
    )
    .await
    .expect("valid stage update");
    assert_eq!(app.stage_screen.as_deref(), Some("failed"));
    assert_eq!(app.stage_interview_1.as_deref(), Some("passed"));
    assert_eq!(app.stage_trial.as_deref(), Some("not_applicable"));
    assert_eq!(app.date_first_response.as_deref(), Some(today.as_str()));
    drop(tx);
}

#[tokio::test]
async fn progress_unknown_stage_label_is_a_loud_error() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let err = write_tool_record(
        &state,
        &mut tx,
        "update_progress",
        "app-1",
        1,
        serde_json::json!({
            "application_id": "app-1",
            "activity_log_entry": "Bad stage probe",
            "stage_updates": [{ "stage": "phone_screen", "status": "scheduled" }]
        }),
    )
    .await
    .unwrap_err();
    let msg = err.to_string();
    assert!(matches!(err, AppError::ValidationError(_)));
    assert!(msg.contains("unknown stage `phone_screen`"), "{msg}");
    drop(tx);
    let app = fetch_application(&state.db, "app-1").await.unwrap();
    assert_eq!(app.revision, 1);
}

#[tokio::test]
async fn progress_explicit_date_first_response_wins_over_the_predicate() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let app = write_tool_record(
        &state,
        &mut tx,
        "update_progress",
        "app-1",
        1,
        serde_json::json!({
            "application_id": "app-1",
            "activity_log_entry": "Recruiter replied last week",
            "stage_updates": [{ "stage": "screen", "status": "scheduled" }],
            "date_first_response": "2026-12-14"
        }),
    )
    .await
    .expect("valid progress call");
    assert_eq!(app.date_first_response.as_deref(), Some("2026-12-14"));
    assert_ne!(app.date_first_response.as_deref(), Some(today_str().as_str()));
    drop(tx);
}

#[tokio::test]
async fn progress_note_appends_chronologically_across_calls() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let today = today_str();
    write_tool_record(
        &state,
        &mut tx,
        "update_progress",
        "app-1",
        1,
        serde_json::json!({ "application_id": "app-1", "activity_log_entry": "first" }),
    )
    .await
    .expect("first call");
    let app = write_tool_record(
        &state,
        &mut tx,
        "update_progress",
        "app-1",
        2,
        serde_json::json!({ "application_id": "app-1", "activity_log_entry": "second" }),
    )
    .await
    .expect("second call");
    assert_eq!(app.activity_log.as_deref(), Some(format!("[{today}] first\n[{today}] second").as_str()));
    assert_eq!(app.revision, 3);
    drop(tx);
}

#[tokio::test]
async fn progress_sent_nudge_and_trial_increment_are_paired_counters() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let today = today_str();
    let app = write_tool_record(
        &state,
        &mut tx,
        "update_progress",
        "app-1",
        1,
        serde_json::json!({
            "application_id": "app-1",
            "activity_log_entry": "Nudged the recruiter",
            "sent_nudge": true,
            "trial_minutes_spent": 30
        }),
    )
    .await
    .expect("valid counter call");
    assert_eq!(app.nudge_count, Some(1));
    assert_eq!(app.date_last_nudge.as_deref(), Some(today.as_str()));
    assert_eq!(app.trial_effort_minutes, Some(30));
    assert_eq!(app.revision, 2);
    drop(tx);
}

#[tokio::test]
async fn progress_pre_write_validation_rejections_leave_the_row_untouched() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let err = write_tool_record(
        &state,
        &mut tx,
        "update_progress",
        "app-1",
        1,
        serde_json::json!({ "application_id": "app-1", "activity_log_entry": "   " }),
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("non-empty `activity_log_entry`"), "{err}");
    let err = write_tool_record(
        &state,
        &mut tx,
        "update_progress",
        "app-1",
        1,
        serde_json::json!({ "application_id": "app-1", "activity_log_entry": "probe", "trial_minutes_spent": -5 }),
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("positive increment"), "{err}");
    drop(tx);
    let app = fetch_application(&state.db, "app-1").await.unwrap();
    assert_eq!(app.revision, 1);
    assert_eq!(app.activity_log, None);
}

#[tokio::test]
async fn edit_job_details_sparse_patch_sets_and_clears() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let app = write_tool_record(
        &state,
        &mut tx,
        "edit_job_details",
        "app-1",
        1,
        serde_json::json!({ "application_id": "app-1", "location": "Berlin", "seniority": "mid" }),
    )
    .await
    .expect("valid sparse patch");
    assert_eq!(app.location.as_deref(), Some("Berlin"));
    assert_eq!(app.seniority.as_deref(), Some("mid"));
    assert_eq!(app.activity_log, None);
    assert_eq!(app.date_last_activity, None);
    assert_eq!(app.revision, 2);
    let app = write_tool_record(
        &state,
        &mut tx,
        "edit_job_details",
        "app-1",
        2,
        serde_json::json!({ "application_id": "app-1", "employment_type": null }),
    )
    .await
    .expect("explicit-null clear");
    assert_eq!(app.employment_type, None);
    assert_eq!(app.revision, 3);
    drop(tx);
}

#[tokio::test]
async fn edit_job_details_no_op_does_not_bump_revision() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let app = write_tool_record(
        &state,
        &mut tx,
        "edit_job_details",
        "app-1",
        1,
        serde_json::json!({ "application_id": "app-1" }),
    )
    .await
    .expect("no-op edit still returns the record");
    assert_eq!(app.revision, 1);
    drop(tx);
}

#[tokio::test]
async fn edit_job_details_note_appends_and_stamps_activity() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let today = today_str();
    let app = write_tool_record(
        &state,
        &mut tx,
        "edit_job_details",
        "app-1",
        1,
        serde_json::json!({ "application_id": "app-1", "activity_log_entry": "corrected the location" }),
    )
    .await
    .expect("note-only edit");
    let log = app.activity_log.expect("the note appended a dated line");
    assert!(log.contains(&format!("[{today}] corrected the location")), "{log}");
    assert_eq!(app.date_last_activity.as_deref(), Some(today.as_str()));
    assert_eq!(app.revision, 2);
    drop(tx);
}

#[tokio::test]
async fn edit_job_details_date_posted_set_clear_and_absent() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let app = write_tool_record(
        &state,
        &mut tx,
        "edit_job_details",
        "app-1",
        1,
        serde_json::json!({ "application_id": "app-1", "location": "Berlin" }),
    )
    .await
    .expect("edit without a date_posted param");
    assert_eq!(app.date_posted, None, "absent param leaves date_posted untouched");
    assert_eq!(app.revision, 2);
    let app = write_tool_record(
        &state,
        &mut tx,
        "edit_job_details",
        "app-1",
        2,
        serde_json::json!({ "application_id": "app-1", "date_posted": "2026-01-02" }),
    )
    .await
    .expect("set date_posted");
    assert_eq!(app.date_posted.as_deref(), Some("2026-01-02"));
    assert_eq!(app.revision, 3);
    let app = write_tool_record(
        &state,
        &mut tx,
        "edit_job_details",
        "app-1",
        3,
        serde_json::json!({ "application_id": "app-1", "date_posted": null }),
    )
    .await
    .expect("explicit-null clear of date_posted");
    assert_eq!(app.date_posted, None);
    assert_eq!(app.revision, 4);
    drop(tx);
}

#[tokio::test]
async fn create_closed_without_outcome_surfaces_the_raw_check_error() {
    let state = seeded_applications_state().await;
    let mut tx = tool_tx(&state).await;
    let mut payload = dossier_payload();
    payload["action_state"] = serde_json::json!("closed");
    let err = execute_tool(&mut tx, &state, "test-model", "create_application", &payload, &[], "conv-test")
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::DatabaseError(_)));
    assert!(err.to_string().contains("CHECK constraint failed"), "{err}");

    let mut payload = dossier_payload();
    payload["action_state"] = serde_json::json!("closed");
    payload["outcome"] = serde_json::json!("ghosted");
    let out = execute_tool(&mut tx, &state, "test-model", "create_application", &payload, &[], "conv-test")
        .await
        .expect("closed create with an outcome satisfies the CHECK");
    let app: Application = serde_json::from_str(out.lines().last().unwrap()).expect("record JSON");
    assert_eq!(app.action_state, "closed");
    assert_eq!(app.outcome.as_deref(), Some("ghosted"));
    assert_eq!(app.revision, 1);
    drop(tx);
}
