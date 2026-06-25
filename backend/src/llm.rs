use reqwest::Client;
use serde_json::json;
use crate::db::ProviderType;
use crate::error::AppError;

/// Call the configured LLM provider with the given parameters.
/// Auth headers and request body format are determined by `provider_type`.
pub async fn call_llm(
    client: &Client,
    provider_type: ProviderType,
    api_key: &str,
    base_url: &str,
    model: &str,
    prompt: &str,
) -> Result<String, AppError> {
    let base = base_url
        .parse::<url::Url>()
        .map_err(|e| AppError::InternalError(anyhow::anyhow!("Invalid API URL: {}", e)))?;
    let url = base
        .join(provider_type.chat_path())
        .map_err(|e| AppError::InternalError(anyhow::anyhow!("Invalid API URL: {}", e)))?;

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

    let mut request = client.post(url).json(&body);

    // Attach auth headers for the provider type.
    for (name, value) in provider_type.auth_headers(api_key) {
        request = request.header(&name, &value);
    }

    let resp = request.send().await.map_err(AppError::NetworkError)?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(AppError::InternalError(
            anyhow::anyhow!("LLM provider returned error {}: {}", status, body),
        ));
    }

    let json: serde_json::Value = resp.json().await.map_err(|e| {
        tracing::error!("Failed to parse LLM response JSON: {}", e);
        AppError::InternalError(anyhow::anyhow!("Failed to parse LLM response: {}", e))
    })?;

    // Anthropic returns content as an array of objects with a "text" field.
    // OpenAI-compatible providers return choices as an array of objects with a "message" field.
    let reply = match provider_type {
        ProviderType::AnthropicCompatible => {
            json.get("content")
                .and_then(|c| c.get(0))
                .and_then(|c| c.get("text").and_then(|t| t.as_str()))
                .ok_or_else(|| {
                    AppError::InternalError(
                        anyhow::anyhow!("LLM response missing expected 'content[0].text' field"),
                    )
                })?
                .to_string()
        }
        ProviderType::OpenAiCompatible => {
            json.get("choices")
                .and_then(|c| c.get(0))
                .and_then(|c| c.get("message"))
                .and_then(|c| c.get("content").and_then(|t| t.as_str()))
                .ok_or_else(|| {
                    AppError::InternalError(
                        anyhow::anyhow!("LLM response missing expected 'choices[0].message.content' field"),
                    )
                })?
                .to_string()
        }
    };

    Ok(reply)
}
