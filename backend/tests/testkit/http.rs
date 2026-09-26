//! HTTP utilities for integration tests.

use reqwest::Client;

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
            let body: serde_json::Value = resp
                .json()
                .await
                .expect("health response body is valid JSON");
            let provider = body["provider"]
                .as_str()
                .expect("provider field is a string");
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

/// Helper: send a JSON body and return the parsed response.
pub async fn json_body<T: serde::de::DeserializeOwned>(res: reqwest::Response) -> T {
    let status = res.status();
    let body = res.text().await.expect("failed to read response body");
    if !status.is_success() {
        panic!("Request failed with status {}: body={}", status, body);
    }
    serde_json::from_str(&body).expect("response body is valid JSON")
}

/// Send a POST with a JSON body; return (status, raw body text) without panicking.
///
/// Unlike [`post_json`]/[`json_body`], non-2xx responses are returned as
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
        .expect(&format!("POST {} failed (transport error — is the backend running?)", url));
    let status = resp.status();
    let text = resp.text().await.expect("failed to read response body");
    (status, text)
}

/// Send a PUT with a JSON body; return (status, raw body text) without panicking.
///
/// Unlike [`post_json`]/[`json_body`], non-2xx responses are returned as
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
        .expect(&format!("PUT {} failed (transport error — is the backend running?)", url));
    let status = resp.status();
    let text = resp.text().await.expect("failed to read response body");
    (status, text)
}

/// Send a DELETE with a JSON body; return (status, raw body text) without panicking.
///
/// Unlike [`post_json`]/[`json_body`], non-2xx responses are returned as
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
        .expect(&format!("DELETE {} failed (transport error — is the backend running?)", url));
    let status = resp.status();
    let text = resp.text().await.expect("failed to read response body");
    (status, text)
}

/// Convenience: send a POST with a JSON body and return the parsed response.
pub async fn post_json<T: serde::de::DeserializeOwned>(
    client: &Client,
    url: &str,
    body: &serde_json::Value,
) -> T {
    json_body(
        client
            .post(url)
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .expect(&format!("POST {} failed", url)),
    )
    .await
}

/// Send a GET; return (status, raw body text) without panicking on non-2xx.
///
/// Same contract as [`post_json_status`] — non-2xx responses are returned as
/// data, never panicked on. Only a transport-level failure (backend
/// unreachable) panics, with the full error detail.
pub async fn get_json_status(
    client: &reqwest::Client,
    url: &str,
) -> (reqwest::StatusCode, String) {
    let resp = client
        .get(url)
        .send()
        .await
        .expect(&format!("GET {} failed (transport error — is the backend running?)", url));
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
pub async fn get_parsed(
    client: &reqwest::Client,
    url: &str,
) -> (reqwest::StatusCode, serde_json::Value) {
    let (status, text) = get_json_status(client, url).await;
    let value: serde_json::Value =
        serde_json::from_str(&text).expect(&format!("response body is valid JSON: {text}"));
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

