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
