use reqwest::Client;
use serde_json::json;

pub async fn call_anthropic(
    client: &Client,
    api_key: &str,
    base_url: &str,
    model: &str,
    prompt: &str,
) -> String {
    let url = format!("{}/v1/messages", base_url.trim_end_matches('/'));

    let body = json!({
        "model": model,
        "max_tokens": 1024,
        "messages": [
            {
                "role": "user",
                "content": prompt
            }
        ],
        "temperature": 0.7
    });

    match client.post(url)
        .header("x-api-key", api_key)
        .header("anthropic-version", "2024-02-01")
        .json(&body)
        .send()
        .await {
            Ok(resp) => {
                let json: serde_json::Value = resp.json().await.unwrap_or_default();
                json["content"][0]["text"].as_str().unwrap_or("No response from Claude").to_string()
            }
            Err(e) => e.to_string(),
        }
}
