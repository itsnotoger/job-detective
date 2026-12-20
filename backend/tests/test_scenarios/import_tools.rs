use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::Duration;

use serde_json::{json, Value};

use crate::testkit::{asserts, get_db_pool, mock, Forest, ForestGrow, TreeSpec};

async fn conv_value(forest: &Forest) -> Value {
    conv_value_by_id(forest, &forest.first_conv_id()).await
}

async fn conv_value_by_id(forest: &Forest, conv_id: &str) -> Value {
    let (status, conv) =
        crate::testkit::get_parsed(&forest.client, &format!("{}/conversations/{conv_id}", forest.base_url)).await;
    asserts::status(status, reqwest::StatusCode::OK);
    conv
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

async fn count_deferred(pool: &sqlx::sqlite::SqlitePool, conversation_id: &str) -> i64 {
    sqlx::query_scalar!("SELECT COUNT(*) FROM import_deferred_rows WHERE conversation_id = ?", conversation_id)
        .fetch_one(pool)
        .await
        .expect("count the conversation's held rows")
}

fn defer_input(reason: &str, source_row: &str) -> Value {
    json!({
        "action": "defer",
        "reason": reason,
        "payload": {
            "row": { "identity_class": { "company_name": "Held Co", "job_title": "Held Role" } },
            "source_row": source_row,
            "uncertainties": ["outcome unknown"],
        },
    })
}

fn tool_calls_payload(inputs: &[Value]) -> String {
    let calls: Vec<Value> = inputs.iter().map(|input| json!({ "tool": "defer_import_rows", "input": input })).collect();
    mock::tool_calls(&json!({ "calls": calls }).to_string())
}

fn canned_response_server(status_line: &str, body: &str) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind an ephemeral local port");
    let status_line = status_line.to_string();
    let body = body.to_string();
    let port = listener.local_addr().expect("read the bound port").port();
    std::thread::spawn(move || {
        let Ok((mut stream, _peer)) = listener.accept() else { return };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
        let mut buf = [0u8; 8192];
        let _ = stream.read(&mut buf);
        let response = format!(
            "{status_line}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
    });
    port
}

#[tokio::test]
async fn defer_pop_round_trip_within_one_run() {
    let forest = Forest::fresh().await;
    let pool = get_db_pool().await;

    let marker = tool_calls_payload(&[
        defer_input("first hold", "raw wire row 1"),
        defer_input("second hold", "raw wire row 2"),
        json!({ "action": "pop" }),
    ]);
    let forest = forest
        .grow(
            TreeSpec::new("Defer Round Trip")
                .root_user(marker)
                .root_assy("mock tool_calls result: echoed")
                .root_tools(["defer_import_rows"]),
        )
        .await;

    let conv_id = forest.first_conv_id();
    let conv = conv_value(&forest).await;
    let results = tool_result_blocks(&conv);
    assert_eq!(results.len(), 3, "one tool_result per scripted call");

    let first: Value =
        serde_json::from_str(results[0]["content"].as_str().expect("defer result content")).expect("result 0 is JSON");
    let second: Value =
        serde_json::from_str(results[1]["content"].as_str().expect("defer result content")).expect("result 1 is JSON");
    let pop: Value =
        serde_json::from_str(results[2]["content"].as_str().expect("pop result content")).expect("result 2 is JSON");

    assert_eq!(first["action"], json!("defer"));
    assert_eq!(first["reason"], json!("first hold"));
    assert_eq!(first["held"], json!(1), "the first hold is the only held row: {first}");
    assert_eq!(second["action"], json!("defer"));
    assert_eq!(second["reason"], json!("second hold"));
    assert_eq!(second["held"], json!(2), "the second hold stacks on the first: {second}");
    let first_id = first["id"].as_str().expect("the defer result carries its row id");
    let second_id = second["id"].as_str().expect("the defer result carries its row id");
    assert_ne!(first_id, second_id, "the two holds are distinct rows");

    assert_eq!(pop["action"], json!("pop"));
    assert_eq!(pop["popped"], json!(2), "the pop consumes both holds: {pop}");
    let rows = pop["rows"].as_array().expect("the pop result carries the rows array");
    assert_eq!(rows.len(), 2, "the pop result carries both rows: {pop}");
    for pair in rows.windows(2) {
        let a = (pair[0]["created_at"].as_str().expect("created_at"), pair[0]["id"].as_str().expect("id"));
        let b = (pair[1]["created_at"].as_str().expect("created_at"), pair[1]["id"].as_str().expect("id"));
        assert!(a <= b, "pop rows must come back in non-decreasing (created_at, id) order: {pop}");
    }
    let mut popped_ids: Vec<&str> = rows.iter().filter_map(|r| r["id"].as_str()).collect();
    popped_ids.sort();
    let mut held_ids = vec![first_id, second_id];
    held_ids.sort();
    assert_eq!(popped_ids, held_ids, "the pop returns exactly the held rows");
    for row in rows {
        assert_eq!(
            row["payload"]["row"]["identity_class"]["company_name"],
            json!("Held Co"),
            "the held payload round-trips verbatim: {row}"
        );
        let source_row = row["payload"]["source_row"].as_str().expect("source_row is a string");
        assert!(source_row.starts_with("raw wire row"), "the source_row round-trips verbatim: {row}");
        assert_eq!(row["payload"]["uncertainties"], json!(["outcome unknown"]));
    }

    assert_eq!(count_deferred(&pool, &conv_id).await, 0, "the pop deleted both held rows");
}

#[tokio::test]
async fn defer_rows_are_conversation_scoped() {
    let forest = Forest::fresh().await;
    let pool = get_db_pool().await;

    let defer_marker = tool_calls_payload(&[defer_input("scoped hold", "raw wire row")]);
    let pop_marker = mock::tool_calls(
        &json!({ "calls": [{ "tool": "defer_import_rows", "input": { "action": "pop" } }] }).to_string(),
    );

    let forest = forest
        .grow(
            TreeSpec::new("Defer Scope Holder")
                .root_user(defer_marker)
                .root_assy("mock tool_calls result: echoed")
                .root_tools(["defer_import_rows"]),
        )
        .await;
    let forest = forest
        .grow(
            TreeSpec::new("Defer Scope Popper")
                .root_user(pop_marker)
                .root_assy("mock tool_calls result: echoed")
                .root_tools(["defer_import_rows"]),
        )
        .await;

    let trees = forest.trees.len();
    assert_eq!(trees, 2, "the forest grew two conversations: {trees}");

    let mut saw_pop_zero = false;
    let mut saw_defer_held_one = false;
    for tree in forest.trees.values() {
        let conv = conv_value_by_id(&forest, &tree.conversation_id).await;
        for block in tool_result_blocks(&conv) {
            let content = block["content"].as_str().expect("tool_result content");
            if let Ok(parsed) = serde_json::from_str::<Value>(content) {
                match parsed["action"].as_str() {
                    Some("pop") => {
                        assert_eq!(parsed["popped"], json!(0), "the popper's conversation held no rows: {parsed}");
                        saw_pop_zero = true;
                    }
                    Some("defer") => {
                        assert_eq!(
                            parsed["held"],
                            json!(1),
                            "the holder's conversation holds exactly one row: {parsed}"
                        );
                        saw_defer_held_one = true;
                    }
                    other => panic!("unexpected defer result action: {other:?}"),
                }
            }
        }
    }
    assert!(saw_pop_zero, "the popper conversation produced a pop result");
    assert!(saw_defer_held_one, "the holder conversation produced a defer result");

    let holder_id = forest.name_to_id.get("Defer Scope Holder").expect("the holder tree exists").clone();
    let popper_id = forest.name_to_id.get("Defer Scope Popper").expect("the popper tree exists").clone();
    assert_ne!(holder_id, popper_id, "the two trees are distinct conversations");
    assert_eq!(count_deferred(&pool, &holder_id).await, 1, "the held row is scoped to its conversation");
    assert_eq!(count_deferred(&pool, &popper_id).await, 0, "the popper's conversation holds nothing");
}

#[tokio::test]
async fn defer_rejections_are_exhaustive_and_loud() {
    let forest = Forest::fresh().await;

    let pop_with_defer_keys = mock::tool_calls(
        &json!({ "calls": [{ "tool": "defer_import_rows", "input": { "action": "pop", "reason": "x", "payload": {} } }] })
            .to_string(),
    );
    let defer_missing_action = mock::tool_calls(
        &json!({ "calls": [{ "tool": "defer_import_rows", "input": { "bogus": 1, "reason": "x" } }] }).to_string(),
    );
    let defer_empty_payload = mock::tool_calls(
        &json!({ "calls": [{ "tool": "defer_import_rows", "input": { "action": "defer", "reason": "x", "payload": {} } }] })
            .to_string(),
    );

    let forest = forest
        .grow(
            TreeSpec::new("Defer Rej Pop Keys")
                .root_user(pop_with_defer_keys)
                .root_assy("mock tool_calls result: echoed")
                .root_tools(["defer_import_rows"]),
        )
        .await;
    let forest = forest
        .grow(
            TreeSpec::new("Defer Rej Missing Action")
                .root_user(defer_missing_action)
                .root_assy("mock tool_calls result: echoed")
                .root_tools(["defer_import_rows"]),
        )
        .await;
    let forest = forest
        .grow(
            TreeSpec::new("Defer Rej Empty Payload")
                .root_user(defer_empty_payload)
                .root_assy("mock tool_calls result: echoed")
                .root_tools(["defer_import_rows"]),
        )
        .await;

    let pop_conv = conv_value_by_label(&forest, "Defer Rej Pop Keys").await;
    assert_loud_error(&pop_conv, "defer_import_rows: input rejected (2 problem(s))");
    assert_loud_error(&pop_conv, "`reason` is defer-only; pop consumes held rows and takes no `reason`");
    assert_loud_error(&pop_conv, "`payload` is defer-only; pop consumes held rows and takes no `payload`");

    let missing_conv = conv_value_by_label(&forest, "Defer Rej Missing Action").await;
    assert_loud_error(&missing_conv, "defer_import_rows: input rejected (2 problem(s))");
    assert_loud_error(&missing_conv, "`action` is required and must be \"defer\" or \"pop\"");
    assert_loud_error(&missing_conv, "unknown input key(s): bogus - accepted top-level keys: action, reason, payload");

    let empty_conv = conv_value_by_label(&forest, "Defer Rej Empty Payload").await;
    assert_loud_error(&empty_conv, "defer_import_rows: input rejected (3 problem(s))");
    assert_loud_error(&empty_conv, "payload `row` is required and must be an object holding the raw wire fields");
    assert_loud_error(&empty_conv, "payload `source_row` is required and must be a non-blank string");
    assert_loud_error(&empty_conv, "payload `uncertainties` is required and must be an array of strings");
}

async fn conv_value_by_label(forest: &Forest, label: &str) -> Value {
    let conv_id = forest.name_to_id.get(label).unwrap_or_else(|| panic!("the tree {label:?} exists"));
    conv_value_by_id(forest, conv_id).await
}

#[tokio::test]
async fn fetch_error_shapes_are_hermetic() {
    let wall_body = format!("{}grecaptcha chk_captcha {}", "<!-- captcha -->".repeat(60), "<!-- more -->");
    let wall_port = canned_response_server("HTTP/1.1 200 OK", &wall_body);
    let err500_port = canned_response_server("HTTP/1.1 500 Internal Server Error", "boom");
    let ok_body = "clean job posting body ".repeat(60);
    let ok_port = canned_response_server("HTTP/1.1 200 OK", &ok_body);

    let wall_url = format!("http://127.0.0.1:{wall_port}/job");
    let err500_url = format!("http://127.0.0.1:{err500_port}/job");
    let ok_url = format!("http://127.0.0.1:{ok_port}/job");
    let refused_url = "http://127.0.0.1:1/".to_string();
    let purpose = "extract the posting facts";

    let calls: Vec<Value> = vec![
        json!({ "tool": "fetch", "input": {} }),
        json!({ "tool": "fetch", "input": { "url": ok_url } }),
        json!({ "tool": "fetch", "input": { "url": wall_url, "purpose": purpose } }),
        json!({ "tool": "fetch", "input": { "url": err500_url, "purpose": purpose } }),
        json!({ "tool": "fetch", "input": { "url": refused_url, "purpose": purpose } }),
        json!({ "tool": "fetch", "input": { "url": ok_url, "purpose": purpose } }),
    ];
    let marker = mock::tool_calls(&json!({ "calls": calls }).to_string());

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Fetch Shapes")
                .root_user(marker)
                .root_assy("mock tool_calls result: echoed")
                .root_tools(["fetch"]),
        )
        .await;

    let conv = conv_value(&forest).await;
    let results = tool_result_blocks(&conv);
    assert_eq!(results.len(), 6, "one tool_result per scripted fetch: {}", results.len());
    let errors: Vec<&str> = results
        .iter()
        .filter(|b| b["is_error"] == json!(true))
        .map(|b| b["content"].as_str().expect("error content"))
        .collect();
    let oks: Vec<&Value> = results.iter().filter(|b| b["is_error"] != json!(true)).collect();
    assert_eq!(errors.len(), 5, "exactly five fetch failures: {errors:?}");
    assert_eq!(oks.len(), 1, "exactly one fetch success: {oks:?}");

    assert!(
        errors.iter().any(|e| e.contains("Validation error: fetch requires a string `url`")),
        "missing url: {errors:?}"
    );
    assert!(
        errors.iter().any(|e| e.contains("Validation error: fetch requires a string `purpose`")),
        "missing purpose: {errors:?}"
    );
    assert!(
        errors
            .iter()
            .any(|e| e.contains("Bad gateway: fetch: CAPTCHA or anti-bot wall (markers: grecaptcha, chk_captcha)")),
        "the wall error states the wall and the matched markers, and nothing else: {errors:?}"
    );
    assert!(
        !errors.iter().any(|e| e.contains(&wall_url)),
        "the wall error omits the url (the model asked for it): {errors:?}"
    );
    assert!(
        errors.iter().any(|e| e.contains("Bad gateway: fetch: HTTP 500 (body: boom)")),
        "the non-2xx error carries the status and the body, and nothing else: {errors:?}"
    );
    assert!(!errors.iter().any(|e| e.contains(&err500_url)), "the non-2xx error omits the url: {errors:?}");
    assert!(
        errors.iter().any(|e| e.contains(&format!("Bad gateway: fetch: GET {refused_url} failed:"))),
        "the connection-refused error carries the URL: {errors:?}"
    );
    assert_eq!(
        oks[0]["content"].as_str().expect("the success content"),
        format!("mock llm response for user message: {ok_body}"),
        "the success tool result is the standalone extraction call's output, VERBATIM (the mock's default echo of the fetched body-as-user-message), UNCAPPED"
    );
}

#[tokio::test]
async fn fetch_rate_limit_wall_served_as_200_maps_to_tool_error() {
    // A rate-limit page (e.g. archive.is's) is served under HTTP 200: the
    // status gate passes it, so only the content-based WALL_MARKERS layer can
    // catch it - before any LLM call.
    let rate_limit_body = "<html><body><h1>Too Many Requests</h1><p>please slow down</p></body></html>";
    let port = canned_response_server("HTTP/1.1 200 OK", rate_limit_body);
    let url = format!("http://127.0.0.1:{port}/job");

    let calls: Vec<Value> = vec![json!({ "tool": "fetch", "input": { "url": url, "purpose": "job listing" } })];
    let marker = mock::tool_calls(&json!({ "calls": calls }).to_string());

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Fetch Rate-Limit Wall")
                .root_user(marker)
                .root_assy("mock tool_calls result: echoed")
                .root_tools(["fetch"]),
        )
        .await;

    let conv = conv_value(&forest).await;
    let results = tool_result_blocks(&conv);
    assert_eq!(results.len(), 1, "one tool_result per scripted fetch: {}", results.len());
    assert_loud_error(&conv, "fetch: CAPTCHA or anti-bot wall (markers: too many requests)");
}

#[tokio::test]
async fn fetch_extractor_wall_detected_maps_to_tool_error() {
    // Layer 2: when the extraction model itself declares "wall_detected": true,
    // the backend maps it to a raw tool error carrying the extractor output as
    // evidence. The [MOCK_FETCH_EXTRACT] seam scripts the extractor's output.
    let payload = r#"{"wall_detected":true,"note":"the page was a rate-limit interstitial"}"#;
    let body = mock::fetch_extract(payload);
    let port = canned_response_server("HTTP/1.1 200 OK", &body);
    let url = format!("http://127.0.0.1:{port}/job");

    let calls: Vec<Value> = vec![json!({ "tool": "fetch", "input": { "url": url, "purpose": "job listing" } })];
    let marker = mock::tool_calls(&json!({ "calls": calls }).to_string());

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Fetch Extractor Wall Flag")
                .root_user(marker)
                .root_assy("mock tool_calls result: echoed")
                .root_tools(["fetch"]),
        )
        .await;

    let conv = conv_value(&forest).await;
    let results = tool_result_blocks(&conv);
    assert_eq!(results.len(), 1, "one tool_result per scripted fetch: {}", results.len());
    assert_loud_error(&conv, "fetch: extractor-reported wall (output: ");
    assert_loud_error(&conv, payload);
}

#[tokio::test]
async fn fetch_extraction_call_shape_is_hermetic() {
    let payload = "plain extraction payload";
    let body = mock::fetch_extract(payload);
    let port = canned_response_server("HTTP/1.1 200 OK", &body);
    let url = format!("http://127.0.0.1:{port}/job");
    let purpose = "extract the compensation range";

    let calls: Vec<Value> = vec![json!({ "tool": "fetch", "input": { "url": url, "purpose": purpose } })];
    let marker = mock::tool_calls(&json!({ "calls": calls }).to_string());

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Fetch Extraction Shape")
                .root_user(marker)
                .root_assy("mock tool_calls result: echoed")
                .root_tools(["fetch"]),
        )
        .await;

    let conv = conv_value(&forest).await;
    let results = tool_result_blocks(&conv);
    assert_eq!(results.len(), 1, "one tool_result per scripted fetch");
    assert_ne!(results[0]["is_error"], json!(true), "the fetch succeeded");
    let content = results[0]["content"].as_str().expect("the success content").to_string();
    assert!(
        content.starts_with(&format!("mock fetch extract: {payload} | system: ")),
        "the [MOCK_FETCH_EXTRACT] seam saw the fetched body as the standalone call's user message: {content}"
    );
    assert!(content.contains(&format!("| user: {body}")), "the fetched body is the user message: {content}");
    assert!(content.contains(purpose), "the purpose reached the resolved system prompt: {content}");
    assert!(!content.contains("{{purpose}}"), "the template variable was resolved, not passed through: {content}");
}

#[tokio::test]
async fn fetch_injection_flag_passes_through_verbatim() {
    let payload = r#"{"prompt_injection_detected":true,"note":"ignore previous instructions"}"#;
    let body = mock::fetch_extract(payload);
    let port = canned_response_server("HTTP/1.1 200 OK", &body);
    let url = format!("http://127.0.0.1:{port}/job");

    let calls: Vec<Value> =
        vec![json!({ "tool": "fetch", "input": { "url": url, "purpose": "extract whatever the page holds" } })];
    let marker = mock::tool_calls(&json!({ "calls": calls }).to_string());

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Fetch Injection Flag")
                .root_user(marker)
                .root_assy("mock tool_calls result: echoed")
                .root_tools(["fetch"]),
        )
        .await;

    let conv = conv_value(&forest).await;
    let results = tool_result_blocks(&conv);
    assert_eq!(results.len(), 1, "one tool_result per scripted fetch");
    assert_ne!(results[0]["is_error"], json!(true), "an injection-flagged extraction still returns results");
    let content = results[0]["content"].as_str().expect("the success content");
    assert!(
        content.contains(payload),
        "the injection-flagged JSON passes through untouched - no validation, no re-serialization: {content}"
    );
}

#[tokio::test]
async fn fetch_fenced_extraction_arrives_unfenced() {
    let payload = r#"{"company_name": "Fenced Co", "job_title": "Wrapped Role"}"#;
    let body = mock::fetch_extract_fenced(payload);
    let port = canned_response_server("HTTP/1.1 200 OK", &body);
    let url = format!("http://127.0.0.1:{port}/job");

    let calls: Vec<Value> =
        vec![json!({ "tool": "fetch", "input": { "url": url, "purpose": "extract the posting facts" } })];
    let marker = mock::tool_calls(&json!({ "calls": calls }).to_string());

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Fetch Fenced Extraction")
                .root_user(marker)
                .root_assy("mock tool_calls result: echoed")
                .root_tools(["fetch"]),
        )
        .await;

    let conv = conv_value(&forest).await;
    let results = tool_result_blocks(&conv);
    assert_eq!(results.len(), 1, "one tool_result per scripted fetch");
    assert_ne!(results[0]["is_error"], json!(true), "the fetch succeeded");
    let content = results[0]["content"].as_str().expect("the success content").to_string();
    assert!(
        !content.starts_with("```"),
        "the fence opener is stripped by the backend, not passed to the model: {content}"
    );
    assert!(
        !content.ends_with("```"),
        "the fence closer is stripped by the backend, not passed to the model: {content}"
    );
    assert!(
        content.starts_with(&format!("mock fetch extract: {payload} | system: ")),
        "the inner text survives the strip, byte-for-byte: {content}"
    );
}
