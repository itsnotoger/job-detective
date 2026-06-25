use reqwest::Client;
use serde_json::json;
use crate::db::ProviderType;

/// Call the configured LLM provider with the given parameters.
/// Auth headers and request body format are determined by `provider_type`.
pub async fn call_llm(
    client: &Client,
    provider_type: ProviderType,
    api_key: &str,
    base_url: &str,
    model: &str,
    prompt: &str,
) -> String {
    let url = format!(
        "{}/{}",
        base_url.trim_end_matches('/'),
        provider_type.chat_path()
    );

    // Build the request body based on provider type.
    let body = match provider_type {
        ProviderType::AnthropicCompatible => json!({
            "model": model,
            "max_tokens": 1024,
            "messages": [
                {
                    "role": "user",
                    "content": prompt
                }
            ],
            "temperature": 0.7
        }),
        ProviderType::OpenAiCompatible => json!({
            "model": model,
            "max_tokens": 1024,
            "messages": [
                {
                    "role": "user",
                    "content": prompt
                }
            ],
            "temperature": 0.7
        }),
    };

    let mut request = client.post(&url).json(&body);

    // Attach auth headers for the provider type.
    for (name, value) in provider_type.auth_headers(api_key) {
        request = request.header(&name, &value);
    }

    match request.send().await {
        Ok(resp) => {
            let json: serde_json::Value = match resp.json().await {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!("Failed to parse LLM response JSON: {}", e);
                    return "No response from LLM".to_string();
                }
            };

            // Anthropic returns content as an array of objects with a "text" field.
            // OpenAI-compatible providers return choices as an array of objects with a "message" field.
            match provider_type {
                ProviderType::AnthropicCompatible => {
                    json.get("content")
                        .and_then(|c| c.get(0))
                        .and_then(|c| c.get("text").and_then(|t| t.as_str()))
                        .unwrap_or("No response from LLM")
                        .to_string()
                }
                ProviderType::OpenAiCompatible => {
                    json.get("choices")
                        .and_then(|c| c.get(0))
                        .and_then(|c| c.get("message"))
                        .and_then(|c| c.get("content").and_then(|t| t.as_str()))
                        .unwrap_or("No response from LLM")
                        .to_string()
                }
            }
        }
        Err(e) => e.to_string(),
    }
}
