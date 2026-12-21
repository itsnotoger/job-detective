use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::Duration;

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};

use crate::testkit::{
    asserts, check_backend, get_backend_url, get_db_pool, mock, next_line, post_json_status, seed_conversation, Forest,
    ForestGrow, TreeSpec,
};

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
        "reason": reason,
        "payload": {
            "row": { "identity_class": { "company_name": "Held Co", "job_title": "Held Role" } },
            "source_row": source_row,
            "uncertainties": ["outcome unknown"],
        },
    })
}

fn tool_calls_payload(calls: &[(&str, Value)]) -> String {
    let calls: Vec<Value> = calls.iter().map(|(tool, input)| json!({ "tool": tool, "input": input })).collect();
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
        ("defer_import_rows", defer_input("first hold", "raw wire row 1")),
        ("defer_import_rows", defer_input("second hold", "raw wire row 2")),
        ("pop_import_rows", json!({"count": 2})),
    ]);
    let forest = forest
        .grow(
            TreeSpec::new("Defer Round Trip")
                .root_user(marker)
                .root_assy("mock tool_calls result: echoed")
                .root_tools(["defer_import_rows", "pop_import_rows"]),
        )
        .await;

    let conv_id = forest.first_conv_id();
    let conv = conv_value(&forest).await;
    let results = tool_result_blocks(&conv);
    assert_eq!(results.len(), 3, "one tool_result per scripted call");

    let first: Value =
        serde_json::from_str(results[0]["content"].as_str().expect("push result content")).expect("result 0 is JSON");
    let second: Value =
        serde_json::from_str(results[1]["content"].as_str().expect("push result content")).expect("result 1 is JSON");
    let pop: Value =
        serde_json::from_str(results[2]["content"].as_str().expect("pop result content")).expect("result 2 is JSON");

    assert_eq!(first, json!({"held": 1}), "the first push result is the bare held count");
    assert_eq!(second, json!({"held": 2}), "the second push result stacks on the first");

    let rows = pop["rows"].as_array().expect("the pop result carries the rows array");
    assert_eq!(rows.len(), 2, "the pop drains both held rows: {pop}");
    let mut prev_created_at: Option<&str> = None;
    for row in rows {
        assert!(row.get("id").is_none(), "pop rows carry no id - the model pops the queue, not a row: {row}");
        let created_at = row["created_at"].as_str().expect("pop rows carry created_at");
        if let Some(prev) = prev_created_at {
            assert!(prev <= created_at, "pop rows must come back in non-decreasing created_at order: {pop}");
        }
        prev_created_at = Some(created_at);
    }
    let mut reasons: Vec<&str> = rows.iter().filter_map(|r| r["reason"].as_str()).collect();
    reasons.sort();
    assert_eq!(reasons, ["first hold", "second hold"], "the pop returns exactly the held rows");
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
async fn pop_count_limits_the_drain() {
    let forest = Forest::fresh().await;
    let pool = get_db_pool().await;

    let marker = tool_calls_payload(&[
        ("defer_import_rows", defer_input("first hold", "raw wire row 1")),
        ("defer_import_rows", defer_input("second hold", "raw wire row 2")),
        ("defer_import_rows", defer_input("third hold", "raw wire row 3")),
        ("pop_import_rows", json!({"count": 2})),
        ("pop_import_rows", json!({"count": 5})),
        ("pop_import_rows", json!({"count": 1})),
    ]);
    let forest = forest
        .grow(
            TreeSpec::new("Pop Count Semantics")
                .root_user(marker)
                .root_assy("mock tool_calls result: echoed")
                .root_tools(["defer_import_rows", "pop_import_rows"]),
        )
        .await;

    let conv_id = forest.first_conv_id();
    let conv = conv_value(&forest).await;
    let results = tool_result_blocks(&conv);
    assert_eq!(results.len(), 6, "one tool_result per scripted call");
    let parsed: Vec<Value> = results
        .iter()
        .map(|b| b["content"].as_str().expect("tool_result content"))
        .map(|content| serde_json::from_str(content).expect("every defer-family result is JSON"))
        .collect();
    assert_eq!(parsed[0], json!({"held": 1}), "the first push result is the bare held count");
    assert_eq!(parsed[1], json!({"held": 2}), "the second push result stacks on the first");
    assert_eq!(parsed[2], json!({"held": 3}), "the third push result stacks again");

    let rows1 = parsed[3]["rows"].as_array().expect("the first pop result carries the rows array");
    assert_eq!(rows1.len(), 2, "the pop removes at most `count` rows: {}", parsed[3]);
    let rows2 = parsed[4]["rows"].as_array().expect("the second pop result carries the rows array");
    assert_eq!(rows2.len(), 1, "a count larger than the queue drains exactly the remainder: {}", parsed[4]);
    assert_eq!(parsed[5], json!({"rows": []}), "the drained queue pops empty");

    let mut reasons: Vec<&str> = rows1.iter().chain(rows2.iter()).filter_map(|r| r["reason"].as_str()).collect();
    reasons.sort();
    assert_eq!(
        reasons,
        ["first hold", "second hold", "third hold"],
        "the two pops together return exactly the three held rows"
    );
    for row in rows1.iter().chain(rows2.iter()) {
        assert!(row.get("id").is_none(), "pop rows carry no id - the model pops the queue, not a row: {row}");
    }

    assert_eq!(count_deferred(&pool, &conv_id).await, 0, "the queue drains completely - no orphan held rows");
}

#[tokio::test]
async fn pop_drains_same_second_defers_in_insertion_order() {
    let forest = Forest::fresh().await;
    let pool = get_db_pool().await;

    let marker = tool_calls_payload(&[
        ("defer_import_rows", defer_input("first hold", "raw wire row 1")),
        ("defer_import_rows", defer_input("second hold", "raw wire row 2")),
        ("defer_import_rows", defer_input("third hold", "raw wire row 3")),
        ("pop_import_rows", json!({"count": 3})),
    ]);
    let forest = forest
        .grow(
            TreeSpec::new("Pop Insertion Order")
                .root_user(marker)
                .root_assy("mock tool_calls result: echoed")
                .root_tools(["defer_import_rows", "pop_import_rows"]),
        )
        .await;

    let conv_id = forest.first_conv_id();
    let conv = conv_value(&forest).await;
    let results = tool_result_blocks(&conv);
    let pop_content = results.last().expect("the scripted pop produced a tool_result")["content"]
        .as_str()
        .expect("the pop result content is a string");
    let pop: Value = serde_json::from_str(pop_content).expect("the pop result is JSON");
    let rows = pop["rows"].as_array().expect("the pop result carries the rows array");
    assert_eq!(rows.len(), 3, "the pop drains all three held rows: {pop}");

    let reasons: Vec<&str> = rows.iter().filter_map(|r| r["reason"].as_str()).collect();
    assert_eq!(
        reasons,
        ["first hold", "second hold", "third hold"],
        "same-second defers pop in insertion order: {pop}"
    );

    assert_eq!(count_deferred(&pool, &conv_id).await, 0, "the pop deleted all three held rows");
}

#[tokio::test]
async fn defer_rows_are_conversation_scoped() {
    let forest = Forest::fresh().await;
    let pool = get_db_pool().await;

    let defer_marker = tool_calls_payload(&[("defer_import_rows", defer_input("scoped hold", "raw wire row"))]);
    let pop_marker = tool_calls_payload(&[("pop_import_rows", json!({"count": 1}))]);

    let forest = forest
        .grow(
            TreeSpec::new("Defer Scope Holder")
                .root_user(defer_marker)
                .root_assy("mock tool_calls result: echoed")
                .root_tools(["defer_import_rows", "pop_import_rows"]),
        )
        .await;
    let forest = forest
        .grow(
            TreeSpec::new("Defer Scope Popper")
                .root_user(pop_marker)
                .root_assy("mock tool_calls result: echoed")
                .root_tools(["defer_import_rows", "pop_import_rows"]),
        )
        .await;

    let trees = forest.trees.len();
    assert_eq!(trees, 2, "the forest grew two conversations: {trees}");

    let mut saw_pop_empty = false;
    let mut saw_defer_held_one = false;
    for tree in forest.trees.values() {
        let conv = conv_value_by_id(&forest, &tree.conversation_id).await;
        for block in tool_result_blocks(&conv) {
            let content = block["content"].as_str().expect("tool_result content");
            if let Ok(parsed) = serde_json::from_str::<Value>(content) {
                if parsed.get("rows").is_some() {
                    assert_eq!(parsed["rows"], json!([]), "the popper's conversation held no rows: {parsed}");
                    saw_pop_empty = true;
                } else if let Some(held) = parsed.get("held") {
                    assert_eq!(held, &json!(1), "the holder's conversation holds exactly one row: {parsed}");
                    saw_defer_held_one = true;
                } else {
                    panic!("unexpected defer-family result shape: {parsed}");
                }
            }
        }
    }
    assert!(saw_pop_empty, "the popper conversation produced a pop result");
    assert!(saw_defer_held_one, "the holder conversation produced a push result");

    let holder_id = forest.name_to_id.get("Defer Scope Holder").expect("the holder tree exists").clone();
    let popper_id = forest.name_to_id.get("Defer Scope Popper").expect("the popper tree exists").clone();
    assert_ne!(holder_id, popper_id, "the two trees are distinct conversations");
    assert_eq!(count_deferred(&pool, &holder_id).await, 1, "the held row is scoped to its conversation");
    assert_eq!(count_deferred(&pool, &popper_id).await, 0, "the popper's conversation holds nothing");
}

#[tokio::test]
async fn defer_rejections_are_exhaustive_and_loud() {
    let forest = Forest::fresh().await;

    let pop_with_keys = mock::tool_calls(
        &json!({ "calls": [{ "tool": "pop_import_rows", "input": { "reason": "x", "payload": {} } }] }).to_string(),
    );
    let defer_unknown_key = mock::tool_calls(
        &json!({ "calls": [{ "tool": "defer_import_rows", "input": { "bogus": 1, "reason": "x" } }] }).to_string(),
    );
    let defer_empty_payload = mock::tool_calls(
        &json!({ "calls": [{ "tool": "defer_import_rows", "input": { "reason": "x", "payload": {} } }] }).to_string(),
    );

    let forest = forest
        .grow(
            TreeSpec::new("Defer Rej Pop Keys")
                .root_user(pop_with_keys)
                .root_assy("mock tool_calls result: echoed")
                .root_tools(["pop_import_rows"]),
        )
        .await;
    let forest = forest
        .grow(
            TreeSpec::new("Defer Rej Unknown Key")
                .root_user(defer_unknown_key)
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
    assert_loud_error(&pop_conv, "pop_import_rows: input rejected (2 problem(s))");
    assert_loud_error(&pop_conv, "unknown input key(s): reason, payload - accepted top-level keys: count");
    assert_loud_error(&pop_conv, "`count` is required and must be a positive integer");

    let unknown_conv = conv_value_by_label(&forest, "Defer Rej Unknown Key").await;
    assert_loud_error(&unknown_conv, "defer_import_rows: input rejected (2 problem(s))");
    assert_loud_error(&unknown_conv, "unknown input key(s): bogus - accepted top-level keys: reason, payload");
    assert_loud_error(&unknown_conv, "`payload` is required for defer");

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
        errors.contains(&"Bad gateway: fetch: wall hit"),
        "the 2xx soft wall is the bare wall hit - no markers, no body, no url: {errors:?}"
    );
    assert!(
        errors.contains(&"Bad gateway: fetch: wall hit (HTTP 500)"),
        "the non-2xx wall carries just the status: {errors:?}"
    );
    assert!(
        !errors.iter().any(|e| e.contains("grecaptcha") || e.contains("chk_captcha")),
        "the matched markers never surface: {errors:?}"
    );
    assert!(!errors.iter().any(|e| e.contains("boom")), "the error body never surfaces: {errors:?}");
    assert!(
        !errors.iter().any(|e| e.contains(&wall_url) || e.contains(&err500_url)),
        "the wall errors omit the url (the model asked for it): {errors:?}"
    );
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
    assert_loud_error(&conv, "Bad gateway: fetch: wall hit");
}

#[tokio::test]
async fn fetch_extractor_wall_detected_maps_to_tool_error() {
    let payload = r#"{"wall_detected":true,"note":"the page was a rate-limit interstitial"}"#;
    let status_payload = r#"{"wall_detected":true,"status":429}"#;

    let forest = Forest::fresh().await;
    let forest = forest
        .grow(
            TreeSpec::new("Fetch Extractor Wall Flag")
                .root_user(scripted_extractor_marker(payload))
                .root_assy("mock tool_calls result: echoed")
                .root_tools(["fetch"]),
        )
        .await
        .grow(
            TreeSpec::new("Fetch Extractor Wall Status")
                .root_user(scripted_extractor_marker(status_payload))
                .root_assy("mock tool_calls result: echoed")
                .root_tools(["fetch"]),
        )
        .await;

    let conv = conv_value_by_label(&forest, "Fetch Extractor Wall Flag").await;
    let results = tool_result_blocks(&conv);
    assert_eq!(results.len(), 1, "one tool_result per scripted fetch: {}", results.len());
    assert_loud_error(&conv, "Bad gateway: fetch: wall hit");
    assert!(
        !tool_result_blocks(&conv).iter().any(|b| b["content"].as_str().is_some_and(|c| c.contains(payload))),
        "the extractor output never echoes into the error surface"
    );

    let conv = conv_value_by_label(&forest, "Fetch Extractor Wall Status").await;
    assert_loud_error(&conv, "Bad gateway: fetch: wall hit (HTTP 429)");
}

fn scripted_extractor_marker(extractor_output: &str) -> String {
    let port = canned_response_server("HTTP/1.1 200 OK", &mock::fetch_extract(extractor_output));
    let url = format!("http://127.0.0.1:{port}/job");
    tool_calls_payload(&[("fetch", json!({ "url": url, "purpose": "job listing" }))])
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

fn hanging_response_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind an ephemeral local port");
    let port = listener.local_addr().expect("read the bound port").port();
    std::thread::spawn(move || {
        let Ok((mut stream, _peer)) = listener.accept() else { return };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
        let mut buf = [0u8; 8192];
        loop {
            match stream.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => continue,
            }
        }
    });
    port
}

#[tokio::test]
async fn stop_interrupts_inflight_fetch() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "import_tools").await;

    let hanging_port = hanging_response_server();
    let url = format!("http://127.0.0.1:{hanging_port}/job");
    let marker = tool_calls_payload(&[
        ("fetch", json!({ "url": url, "purpose": "job listing" })),
        ("fetch", json!({ "url": url, "purpose": "job listing" })),
    ]);

    let body = json!({
        "conversation_id": conv_id,
        "message": marker,
        "model_id": "mock-chat-v1",
        "tools": ["fetch"],
        "generate_reasoning": true,
    });
    let mut resp = client
        .post(format!("{base_url}/"))
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .expect("the chat POST reaches the backend");
    assert!(resp.status().is_success(), "the chat POST is accepted: {}", resp.status());

    let mut buf: Vec<u8> = Vec::new();
    let u_line = next_line(&mut resp, &mut buf).await.expect("the U line is relayed");
    assert_eq!(u_line["type"], "message", "line 1 is the relayed U node: {u_line}");
    assert_eq!(u_line["message"]["role"], "user", "line 1 is the U node: {u_line}");

    let started_line = next_line(&mut resp, &mut buf).await.expect("the started line is relayed");
    assert_eq!(started_line["type"], "status", "line 2 is the started status: {started_line}");
    assert_eq!(started_line["stage"], "started", "line 2 is the started status: {started_line}");

    let c_line = next_line(&mut resp, &mut buf).await.expect("the C line is relayed");
    assert_eq!(c_line["message"]["role"], "tool_use", "the C node is relayed before the tools run: {c_line}");

    let (status, text) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/stop"), &json!({})).await;
    asserts::status(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<Value>(&text).expect("the stop response is JSON"),
        json!({ "status": "stopped", "conversation_id": conv_id }),
        "the stop response confirms the stop: {text}"
    );

    let mut r_line: Option<Value> = None;
    let mut stopped_seen = false;
    while let Some(line) = next_line(&mut resp, &mut buf).await {
        match line["type"].as_str() {
            Some("message") if line["message"]["role"] == json!("tool_result") => {
                assert!(r_line.is_none(), "exactly one R line is relayed: {line}");
                r_line = Some(line);
            }
            Some("stopped") => {
                assert!(!stopped_seen, "exactly one stopped line terminates the stream: {line}");
                stopped_seen = true;
            }
            _ => {}
        }
    }
    assert!(stopped_seen, "the stream ends with the terminal stopped line");

    let r = r_line.expect("the R line carries the stopped tool error");
    let blocks = r["message"]["content"].as_array().expect("the R node carries its content blocks");
    assert_eq!(blocks.len(), 1, "the interrupted fetch resolves to a single tool error: {blocks:?}");
    for block in blocks {
        assert_eq!(block["type"], "tool_result", "the stopped fetch resolves to a tool_result: {block}");
        assert_eq!(block["is_error"], true, "the stopped fetch is flagged as an error: {block}");
        assert_eq!(block["content"], "user stopped the generation", "the uniform stopped surface: {block}");
    }

    let (status, gen) = crate::testkit::get_parsed(&client, &format!("{base_url}/generations")).await;
    asserts::status(status, StatusCode::OK);
    assert_eq!(gen, json!({ "generations": [] }), "the generation is no longer active after the stop: {gen}");
}
