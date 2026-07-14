use reqwest::Client;
use serde_json::json;
use crate::db::ProviderType;
use crate::error::AppError;

/// Message role for building LLM API bodies.
#[derive(Debug, Clone, PartialEq)]
pub enum MessageRole {
    System,
    User,
    Assistant,
    Tool,
}

/// A single message in a conversation turn.
pub struct Message {
    pub role: MessageRole,
    pub content: String,
}

/// Call the configured LLM provider with the given parameters.
/// `messages` is the full conversation history including the system message
/// (as the first MessageRole::System entry). Auth headers and request body
/// format are determined by `provider_type`.
pub async fn call_llm(
    client: &Client,
    provider_type: ProviderType,
    api_key: &str,
    base_url: &str,
    model: &str,
    messages: &[Message],
) -> Result<String, AppError> {
    // Mock provider: return a deterministic response derived from the last user message.
    // No HTTP call is made.
    if provider_type == ProviderType::Mock {
        let user_content = messages
            .iter()
            .rev()
            .find(|m| matches!(m.role, MessageRole::User))
            .map(|m| m.content.clone())
            .unwrap_or_default();
        return Ok(format!("mock llm response for user message: {}", user_content));
    }

    let base = base_url
        .parse::<url::Url>()
        .map_err(|e| AppError::InternalError(anyhow::anyhow!("Invalid API URL: {}", e)))?;
    let url = base
        .join(provider_type.chat_path())
        .map_err(|e| AppError::InternalError(anyhow::anyhow!("Invalid API URL: {}", e)))?;

    // Build the messages array for the API.
    let api_messages: Vec<serde_json::Value> = messages
        .iter()
        .map(|m| {
            let role = match m.role {
                MessageRole::System => "system",
                MessageRole::User => "user",
                MessageRole::Assistant => "assistant",
                MessageRole::Tool => "tool",
            };
            json!({ "role": role, "content": m.content })
        })
        .collect();

    // Build the request body based on provider type.
    let body = match provider_type {
        ProviderType::AnthropicCompatible => {
            // System message is already in the messages array via build_messages().
            // No need for the top-level "system" field — it would duplicate.
            json!({
                "model": model,
                "max_tokens": 4096,
                "messages": api_messages,
                "temperature": 0.7
            })
        }
        ProviderType::OpenAiCompatible => json!({
            "model": model,
            "max_tokens": 4096,
            "messages": api_messages,
            "temperature": 0.7
        }),
        ProviderType::Mock => json!({}), // never used — mock returns above
    };

    let mut request = client.post(url).json(&body);

    // Attach auth headers for the provider type.
    for (name, value) in provider_type.auth_headers(api_key) {
        request = request.header(&name, &value);
    }

    let resp = request.send().await.map_err(AppError::NetworkError)?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_else(|e| {
            tracing::debug!("Failed to read LLM error response body: {e}");
            "(body unreadable)".to_string()
        });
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
        ProviderType::Mock => unreachable!("mock returns before this point"),
    };

    Ok(reply)
}

/// Build a messages array for LLM consumption.
///
/// Prepends a system message (system prompt + user background) if non-empty,
/// then appends all history pairs. If `trailing_user_message` is provided,
/// it is appended as the final user message.
pub async fn build_messages(
    state: &std::sync::Arc<crate::db::AppState>,
    history: &[(String, String)],
    trailing_user_message: Option<&str>,
) -> Vec<Message> {
    let mut messages = Vec::new();

    // Prepend system prompt (with user background appended) if non-empty.
    let mut system_text = state.system_prompt.clone();
    let user_bg = crate::db::load_user_background(state).await;
    if !user_bg.is_empty() {
        system_text.push_str("\n\nUser Background:\n");
        system_text.push_str(&user_bg);
    }
    if !system_text.is_empty() {
        messages.push(Message {
            role: MessageRole::System,
            content: system_text,
        });
    }

    // Append conversation history.
    for (role, content) in history {
        let msg_role = match role.as_str() {
            "system" => MessageRole::System,
            "user" => MessageRole::User,
            "assistant" => MessageRole::Assistant,
            "tool" => MessageRole::Tool,
            _ => MessageRole::User,
        };
        messages.push(Message {
            role: msg_role,
            content: content.clone(),
        });
    }

    // Append optional trailing user message (for new chat turns).
    if let Some(text) = trailing_user_message {
        messages.push(Message {
            role: MessageRole::User,
            content: text.to_string(),
        });
    }

    messages
}
