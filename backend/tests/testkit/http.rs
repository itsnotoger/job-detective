use reqwest::{Client, Response};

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

pub async fn delete_status(client: &reqwest::Client, url: &str) -> (reqwest::StatusCode, String) {
    let resp = client
        .delete(url)
        .send()
        .await
        .unwrap_or_else(|_| panic!("DELETE {url} failed (transport error — is the backend running?)"));
    let status = resp.status();
    let text = resp.text().await.expect("failed to read response body");
    (status, text)
}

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

fn parse_ndjson_lines(text: &str) -> Vec<serde_json::Value> {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str::<serde_json::Value>(line)
                .unwrap_or_else(|e| panic!("NDJSON line is not valid JSON: {e}\nline: {line}"))
        })
        .collect()
}

pub async fn post_run_stream(client: &Client, url: &str, body: &serde_json::Value) -> Vec<serde_json::Value> {
    let (status, text) = post_run_send(client, url, body).await;
    if !status.is_success() {
        panic!("POST {url} failed with status {status}: body={text}");
    }
    parse_ndjson_lines(&text)
}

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

/// Return the run's final line — the only line without a top-level `type` field — deserialized as T (ChatResponse/BranchResponse).
pub async fn post_run<T: serde::de::DeserializeOwned>(client: &Client, url: &str, body: &serde_json::Value) -> T {
    let (status, final_line, raw_text) = post_run_value(client, url, body).await;
    if !status.is_success() {
        panic!("POST {url} failed with status {status}: body={raw_text}");
    }
    let final_line =
        final_line.unwrap_or_else(|| panic!("no final (type-less) line in the NDJSON run response: {raw_text}"));
    serde_json::from_value(final_line).expect("the final line deserializes as the run response")
}

/// The continue endpoint speaks the same NDJSON contract as a run; its final line is ContinueResponse. Pre-stream rejections keep HTTP status — use post_json_status.
pub async fn post_continue<T: serde::de::DeserializeOwned>(client: &Client, url: &str, body: &serde_json::Value) -> T {
    post_run::<T>(client, url, body).await
}

/// None at end of stream implies the generation task exited and its registry entry was removed (guard drop). chunk() yields available bytes only, so callers can interleave HTTP calls between lines.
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

pub async fn get_parsed(client: &reqwest::Client, url: &str) -> (reqwest::StatusCode, serde_json::Value) {
    let (status, text) = get_json_status(client, url).await;
    let value: serde_json::Value =
        serde_json::from_str(&text).unwrap_or_else(|_| panic!("response body is valid JSON: {text}"));
    (status, value)
}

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
