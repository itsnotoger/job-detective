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
    // Mock provider: a deterministic, stateless function of `messages`.
    // No HTTP call is made.
    //
    // Test-only tool-calling protocol (inert for the chat/branch flows —
    // their user messages never carry these markers): the FIRST User
    // message (the /analyze prompt) is scanned for markers, in this
    // precedence:
    //
    //   1. `[MOCK_SHAPE]`        -> respond with the input's role sequence as
    //      `shape: <S|U|A …>` (e.g. `shape: S U A U`), where S=System,
    //      U=User, A=Assistant. Lets tests observe the exact LLM input shape.
    //   2. `[MOCK_TOOL_EMPTY]`   -> respond `[TOOL_CALL: execute_sql:]`
    //   3. `[MOCK_TOOL_UNKNOWN]` -> respond `[TOOL_CALL: fetch_web: https://example.com]`
    //   4. `[MOCK_TOOLS: s1 | s2 | ...]` -> scripted tool-call sequence:
    //      respond `[TOOL_CALL: execute_sql: <steps[n]>]` where `n` is the
    //      number of existing **Assistant** messages whose content contains
    //      `[TOOL_CALL: execute_sql:`; once `n == steps.len()` all steps
    //      have been issued and the mock falls through to the plain echo.
    //   5. no marker             -> the echo below; when the input already
    //      contains an Assistant message (any chat/branch continuation) the
    //      LAST assistant's content is appended as a `[context: …]` suffix so
    //      the output reveals which path the handler walked. First-round
    //      inputs (conversation-creating chat, first /analyze round) carry
    //      no assistant and stay the plain echo, byte-for-byte. The suffix
    //      source is skipped when it is a tool-call message — echoing a raw
    //      `[TOOL_CALL:` marker would be re-parsed as a fresh call by the
    //      handler (substring extraction) and loop the /analyze tool round.
    //
    // Protocol constraints (for test authors):
    //   - scripted steps must not contain `|` or `]`: steps are split on
    //     `|`, and the handler's extraction truncates at the first `]`;
    //   - the step counter counts **Assistant** messages only: the /analyze
    //     system prompt contains the literal `[TOOL_CALL: execute_sql: …]`
    //     and counting all messages would inflate the count.
    if provider_type == ProviderType::Mock {
        let first_user = messages
            .iter()
            .find(|m| matches!(m.role, MessageRole::User))
            .map(|m| m.content.as_str())
            .unwrap_or("");

        if first_user.contains("[MOCK_SHAPE]") {
            let shape: String = messages
                .iter()
                .map(|m| match m.role {
                    MessageRole::System => "S",
                    MessageRole::User => "U",
                    MessageRole::Assistant => "A",
                })
                .collect::<Vec<_>>()
                .join(" ");
            return Ok(format!("shape: {shape}"));
        }

        if first_user.contains("[MOCK_TOOL_EMPTY]") {
            return Ok("[TOOL_CALL: execute_sql:]".to_string());
        }

        if first_user.contains("[MOCK_TOOL_UNKNOWN]") {
            return Ok("[TOOL_CALL: fetch_web: https://example.com]".to_string());
        }

        if let Some(after_marker) = first_user.split("[MOCK_TOOLS:").nth(1) {
            let steps: Vec<String> = after_marker
                .split(']')
                .next()
                .unwrap_or_default()
                .split('|')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            let issued = messages
                .iter()
                .filter(|m| matches!(m.role, MessageRole::Assistant))
                .filter(|m| m.content.contains("[TOOL_CALL: execute_sql:"))
                .count();
            if let Some(step) = steps.get(issued) {
                return Ok(format!("[TOOL_CALL: execute_sql: {step}]"));
            }
        }

        let user_content = messages
            .iter()
            .rev()
            .find(|m| matches!(m.role, MessageRole::User))
            .map(|m| m.content.clone())
            .unwrap_or_default();
        // Context suffix: when the input already contains an assistant reply
        // (any chat/branch continuation), echo the LAST assistant's content
        // too — the mock is a pure function of `messages`, so the output now
        // reveals which path the handler walked. First-round inputs carry no
        // assistant and stay the plain echo, byte-for-byte.
        // The suffix source must not be a tool-call message: a well-behaved
        // model's final answer never quotes its own raw `[TOOL_CALL:` marker,
        // and the handler extracts markers by substring — an echoed marker
        // would be re-issued as a fresh tool call and the /analyze loop would
        // never terminate.
        let last_assistant = messages
            .iter()
            .rev()
            .find(|m| matches!(m.role, MessageRole::Assistant))
            .filter(|a| !a.content.contains("[TOOL_CALL:"))
            .map(|m| m.content.clone());
        return Ok(match last_assistant {
            Some(assistant) => format!(
                "mock llm response for user message: {user_content} [context: {assistant}]"
            ),
            None => format!("mock llm response for user message: {user_content}"),
        });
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
        return Err(AppError::BadGateway(format!(
            "LLM provider returned error {}: {}", status, body,
        )));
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
) -> Result<Vec<Message>, AppError> {
    let mut messages = Vec::new();

    // Prepend system prompt (with user background appended) if non-empty.
    let mut system_text = state.system_prompt.clone();
    let user_bg = crate::db::load_user_background(state).await?;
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

    // Append conversation history. Roles are written only by the backend
    // ("user"/"assistant"); anything else is data corruption, not a client
    // error — reject it instead of defaulting.
    for (role, content) in history {
        let msg_role = match role.as_str() {
            "system" => MessageRole::System,
            "user" => MessageRole::User,
            "assistant" => MessageRole::Assistant,
            other => {
                return Err(AppError::InternalError(anyhow::anyhow!(
                    "unknown role in history: {other}"
                )))
            }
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

    Ok(messages)
}
