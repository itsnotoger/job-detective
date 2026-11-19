//! HTTP utilities for integration tests.

use reqwest::{Client, Response};

// ── Helpers ────────────────────────────────────────────────────────────

/// Verify the backend is running and in mock provider mode.
///
/// Asserts the health endpoint returns `{"status":"ok","provider":"mock"}`.
/// Fails the test immediately if the provider is not mock — this catches
/// running the backend without `PROVIDER_TYPE=mock` set.
pub async fn check_backend(client: &Client, base_url: &str) {
    let url = format!("{}/", base_url);
    let resp = client.get(&url).send().await;
    match resp {
        Ok(resp) if resp.status().is_success() => {
            let body: serde_json::Value = resp.json().await.expect("health response body is valid JSON");
            let provider = body["provider"].as_str().expect("provider field is a string");
            assert_eq!(
                provider, "mock",
                "Backend must run with PROVIDER_TYPE=mock for deterministic test responses. \
                 Current provider: {}. Start the backend with `PROVIDER_TYPE=mock cargo run`.",
                provider
            );
        }
        Ok(resp) => {
            let status = resp.status().as_u16();
            let body = resp.text().await.unwrap_or_default();
            panic!("Backend health check failed: status={}, body={}", status, body);
        }
        Err(e) => {
            panic!(
                "Backend is not running at {}. Start it with `cargo run` in the backend directory. Error: {}",
                url, e
            );
        }
    }
}

/// Send a POST with a JSON body; return (status, raw body text) without panicking.
///
/// Unlike [`post_run`], non-2xx responses are returned as
/// data, never panicked on — for negative tests that assert on the error
/// status and body. Only a transport-level failure (backend unreachable)
/// panics, with the full error detail.
pub async fn post_json_status(
    client: &reqwest::Client,
    url: &str,
    body: &serde_json::Value,
) -> (reqwest::StatusCode, String) {
    let resp = client
        .post(url)
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap_or_else(|_| panic!("POST {} failed (transport error — is the backend running?)", url));
    let status = resp.status();
    let text = resp.text().await.expect("failed to read response body");
    (status, text)
}

/// Send a PUT with a JSON body; return (status, raw body text) without panicking.
///
/// Unlike [`post_run`], non-2xx responses are returned as
/// data, never panicked on — for negative tests that assert on the error
/// status and body. Only a transport-level failure (backend unreachable)
/// panics, with the full error detail.
pub async fn put_json_status(
    client: &reqwest::Client,
    url: &str,
    body: &serde_json::Value,
) -> (reqwest::StatusCode, String) {
    let resp = client
        .put(url)
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap_or_else(|_| panic!("PUT {} failed (transport error — is the backend running?)", url));
    let status = resp.status();
    let text = resp.text().await.expect("failed to read response body");
    (status, text)
}

/// Send a DELETE with a JSON body; return (status, raw body text) without panicking.
///
/// Unlike [`post_run`], non-2xx responses are returned as
/// data, never panicked on — for negative tests that assert on the error
/// status and body. Only a transport-level failure (backend unreachable)
/// panics, with the full error detail.
pub async fn delete_json_status(
    client: &reqwest::Client,
    url: &str,
    body: &serde_json::Value,
) -> (reqwest::StatusCode, String) {
    let resp = client
        .delete(url)
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap_or_else(|_| panic!("DELETE {} failed (transport error — is the backend running?)", url));
    let status = resp.status();
    let text = resp.text().await.expect("failed to read response body");
    (status, text)
}

/// Send a PATCH with a JSON body; return (status, raw body text) without panicking.
///
/// Unlike [`post_run`], non-2xx responses are returned as
/// data, never panicked on — for negative tests that assert on the error
/// status and body. Only a transport-level failure (backend unreachable)
/// panics, with the full error detail.
pub async fn patch_json_status(
    client: &reqwest::Client,
    url: &str,
    body: &serde_json::Value,
) -> (reqwest::StatusCode, String) {
    let resp = client
        .patch(url)
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap_or_else(|_| panic!("PATCH {} failed (transport error — is the backend running?)", url));
    let status = resp.status();
    let text = resp.text().await.expect("failed to read response body");
    (status, text)
}

// ── NDJSON run-response helpers (plan 0099 inc 1, O2 transport) ──────────
//
// A run (chat `POST /` or branch `POST /conversations/{id}/branch`) returns an
// NDJSON stream (`application/x-ndjson`). Each line is one of:
// - `{"type":"message","message":{ApiConversationMessage}}` — a run node just
//   persisted (the FULL persisted row — the GET /conversations/:id load shape,
//   plan 0099 inc 4 O7-enrich);
// - `{"type":"error","error":"<detail>"}` — a mid-run failure;
// - the FINAL line: the full `ChatResponse`/`BranchResponse` JSON, verbatim,
//   with NO `type` field. That absence of `type` is the completion marker (D2).
//
// Pre-stream validation errors (bad run_id, 404, cross-conversation, bvcv
// mismatch) keep their HTTP status codes and plain-JSON bodies — they never
// enter the stream and are handled by the `*_status` helpers, not these.

/// Send a POST to a run endpoint and read the full body, returning
/// `(status, raw body text)` without panicking on non-2xx.
///
/// Shared transport seam for the NDJSON run helpers: only a transport-level
/// failure (backend unreachable) panics, with the full error detail.
async fn post_run_send(client: &Client, url: &str, body: &serde_json::Value) -> (reqwest::StatusCode, String) {
    let resp = client
        .post(url)
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap_or_else(|_| panic!("POST {url} failed (transport error — is the backend running?)"));
    let status = resp.status();
    let text = resp.text().await.expect("failed to read the run response body");
    (status, text)
}

/// Parse a 2xx NDJSON run response body into its lines, in arrival order.
///
/// A line that is not valid JSON is a contract violation — panic with the
/// full parse error and the offending line.
fn parse_ndjson_lines(text: &str) -> Vec<serde_json::Value> {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str::<serde_json::Value>(line)
                .unwrap_or_else(|e| panic!("NDJSON line is not valid JSON: {e}\nline: {line}"))
        })
        .collect()
}

/// Send a POST to a run endpoint and read the FULL NDJSON body, returning
/// every line in arrival order.
pub async fn post_run_stream(client: &Client, url: &str, body: &serde_json::Value) -> Vec<serde_json::Value> {
    let (status, text) = post_run_send(client, url, body).await;
    if !status.is_success() {
        panic!("POST {url} failed with status {status}: body={text}");
    }
    parse_ndjson_lines(&text)
}

/// Send a POST to a run endpoint and read the full body, returning
/// `(status, final_line, raw_text)`.
///
/// `final_line` is `Some(the final type-less NDJSON line as a Value)` —
/// the completion marker, the byte-equivalent `ChatResponse`/
/// `BranchResponse` — for a 2xx NDJSON stream that emitted it, `None`
/// otherwise (a non-2xx response, or a 2xx stream without its final line).
/// `raw_text` is always the full body text.
///
/// Unlike [`post_run`], a non-2xx response is RETURNED as data, never
/// panicked on — the caller decides what status the op should have carried
/// (the `expect_status` / `expect_*_rejected` steps, plan 0134 I1). Only a
/// transport-level failure (backend unreachable) or a malformed NDJSON line
/// panics, with the full error detail.
pub async fn post_run_value(
    client: &Client,
    url: &str,
    body: &serde_json::Value,
) -> (reqwest::StatusCode, Option<serde_json::Value>, String) {
    let (status, text) = post_run_send(client, url, body).await;
    let final_line = if status.is_success() {
        parse_ndjson_lines(&text).into_iter().find(|line| line.get("type").is_none())
    } else {
        None
    };
    (status, final_line, text)
}

/// Send a POST to a run endpoint and return the FINAL line — the only line
/// without a top-level `"type"` field (the completion marker) — deserialized
/// as `T`. This is the byte-equivalent `ChatResponse`/`BranchResponse`.
pub async fn post_run<T: serde::de::DeserializeOwned>(client: &Client, url: &str, body: &serde_json::Value) -> T {
    let (status, final_line, raw_text) = post_run_value(client, url, body).await;
    if !status.is_success() {
        panic!("POST {url} failed with status {status}: body={raw_text}");
    }
    let final_line =
        final_line.unwrap_or_else(|| panic!("no final (type-less) line in the NDJSON run response: {raw_text}"));
    serde_json::from_value(final_line).expect("the final line deserializes as the run response")
}

/// Send a POST to the `continue` endpoint and return the FINAL line — the only
/// line without a top-level `"type"` field (the completion marker) —
/// deserialized as `T` (the full `ContinueResponse`).
///
/// The `continue` endpoint (plan 0099 O6) returns the SAME NDJSON contract as a
/// run: one `{"type":"message","message":{ApiConversationMessage}}` line per
/// persisted node (the full persisted row — the load shape, O7-enrich), a
/// terminal `{"type":"error","error":…}` line on a mid-advance failure,
/// and a final type-less line that is the full `ContinueResponse` (D2). It
/// therefore delegates to [`post_run`], which reads the whole body and returns
/// that type-less final line. PRE-STREAM rejections (a bad `run_id`, a missing
/// or cross-conversation head, a terminal-A leaf, an answer-validation failure)
/// keep their HTTP status codes and plain-JSON bodies — they never enter the
/// stream — and are handled by [`post_json_status`], not this.
pub async fn post_continue<T: serde::de::DeserializeOwned>(client: &Client, url: &str, body: &serde_json::Value) -> T {
    post_run::<T>(client, url, body).await
}

/// Read the next complete NDJSON line from a live streaming response, buffering
/// partial chunks. Returns `None` at end of stream (the channel closed — the
/// generation's task exited, which also implies its registry entry is removed and
/// the broadcast Sender dropped). The stream is NOT drained: `chunk()` yields
/// whatever bytes are available, so the caller can interleave HTTP calls (e.g. a
/// `PUT /view`) between lines.
pub async fn next_line(resp: &mut Response, buf: &mut Vec<u8>) -> Option<serde_json::Value> {
    loop {
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let line_bytes: Vec<u8> = buf.drain(..=pos).collect();
            let line = String::from_utf8(line_bytes).expect("an NDJSON line is valid UTF-8");
            let line = line.trim_end_matches('\r').to_string();
            if line.is_empty() {
                continue;
            }
            return Some(serde_json::from_str(&line).expect("an NDJSON line is valid JSON"));
        }
        let chunk = resp.chunk().await.expect("failed to read an NDJSON chunk");
        let Some(bytes) = chunk else {
            // End of stream: flush any final unterminated line, else None.
            if buf.is_empty() {
                return None;
            }
            let line = String::from_utf8(std::mem::take(buf)).expect("a trailing NDJSON line is valid UTF-8");
            let line = line.trim_end_matches('\r').to_string();
            if line.is_empty() {
                return None;
            }
            return Some(serde_json::from_str(&line).expect("a trailing NDJSON line is valid JSON"));
        };
        buf.extend_from_slice(&bytes);
    }
}

/// Send a POST to a run endpoint and read the NDJSON lines ONE BY ONE until
/// `pred` matches a line, then DROP the response (aborting the connection).
/// Returns the collected lines, including the matching one.
///
/// This simulates a client that disconnects mid-run: dropping the response
/// closes the TCP connection, the server's relay detects the disconnect at the
/// next unit boundary, and the run halts there — every unit already committed
/// survives in the DB (plan 0099 inc 1). The caller asserts on the surviving
/// (committed) units.
pub async fn post_run_abort_on_line(
    client: &Client,
    url: &str,
    body: &serde_json::Value,
    pred: impl Fn(&serde_json::Value) -> bool,
) -> Vec<serde_json::Value> {
    let mut resp = client
        .post(url)
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap_or_else(|_| panic!("POST {url} failed (transport error — is the backend running?)"));
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        panic!("POST {url} failed with status {status}: body={text}");
    }
    let mut lines: Vec<serde_json::Value> = Vec::new();
    let mut buf: Vec<u8> = Vec::new();
    let mut done = false;
    while !done {
        let chunk = resp.chunk().await.expect("failed to read an NDJSON chunk");
        let Some(bytes) = chunk else { break }; // end of stream (the run ended before the predicate)
        buf.extend_from_slice(&bytes);
        while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let line_bytes: Vec<u8> = buf.drain(..=pos).collect();
            let line = String::from_utf8(line_bytes).expect("an NDJSON line is valid UTF-8");
            let line = line.trim_end_matches('\r').to_string();
            if line.is_empty() {
                continue;
            }
            let value: serde_json::Value = serde_json::from_str(&line).expect("an NDJSON line is valid JSON");
            lines.push(value.clone());
            if pred(&value) {
                done = true;
                break;
            }
        }
    }
    // `resp` is dropped here (end of scope), aborting the connection and
    // triggering the server-side disconnect detection.
    lines
}

/// Send a GET; return (status, raw body text) without panicking on non-2xx.
///
/// Same contract as [`post_json_status`] — non-2xx responses are returned as
/// data, never panicked on. Only a transport-level failure (backend
/// unreachable) panics, with the full error detail.
pub async fn get_json_status(client: &reqwest::Client, url: &str) -> (reqwest::StatusCode, String) {
    let resp = client
        .get(url)
        .send()
        .await
        .unwrap_or_else(|_| panic!("GET {} failed (transport error — is the backend running?)", url));
    let status = resp.status();
    let text = resp.text().await.expect("failed to read response body");
    (status, text)
}

/// GET a URL and parse the body; return `(status, parsed)`.
///
/// Same contract as [`get_json_status`] — non-2xx responses are returned as
/// data, never panicked on. Only a transport-level failure (backend
/// unreachable) panics, with the full error detail. A non-JSON body panics
/// with the raw body (callers assert on `status` first, so a non-2xx
/// response surfaces there, not here).
pub async fn get_parsed(client: &reqwest::Client, url: &str) -> (reqwest::StatusCode, serde_json::Value) {
    let (status, text) = get_json_status(client, url).await;
    let value: serde_json::Value =
        serde_json::from_str(&text).unwrap_or_else(|_| panic!("response body is valid JSON: {text}"));
    (status, value)
}

/// GET `{base_url}/conversations/{id}/validate` and return `(status, parsed JSON)`.
///
/// Thin wrapper over [`get_json_status`] — same contract: non-2xx responses
/// (including the RED-state 404) are returned as data, and only a
/// transport-level failure (backend unreachable) panics.
///
/// The GREEN-state body is `{"violations":[...]}` (valid JSON). In the RED
/// state the route does not exist yet: the router has no `.fallback`, so the
/// unmatched GET returns a 404 with an EMPTY (non-JSON) body. We therefore
/// parse best-effort and, on failure, return a diagnostic object (raw body
/// preserved) so the caller's `status == OK` assertion is the RED reason — a
/// clean 404-vs-200 failure, not a JSON-parse panic. In GREEN this fallback is
/// never hit; a non-JSON 200 body is still caught by the caller's
/// `value["violations"].as_array().expect(...)`.
pub async fn validate(
    client: &reqwest::Client,
    base_url: &str,
    conversation_id: &str,
) -> (reqwest::StatusCode, serde_json::Value) {
    let url = format!("{}/conversations/{}/validate", base_url, conversation_id);
    let (status, body) = get_json_status(client, &url).await;
    let value = serde_json::from_str::<serde_json::Value>(&body).unwrap_or_else(|_| {
        serde_json::json!({
            "_raw_body": body,
            "_error": "validate() response body is not valid JSON",
        })
    });
    (status, value)
}
