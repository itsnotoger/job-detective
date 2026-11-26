use serde_json::json;

use crate::content::ContentBlock;
use crate::error::AppError;
use crate::tools::ToolSpec;

use super::{role_str, LlmAssistantTurn, Message, MessageRole, MAX_TOKENS};

pub(crate) fn openai_body(
    model: &str,
    messages: &[Message],
    tools: &[ToolSpec],
    generate_reasoning: bool,
) -> Result<serde_json::Value, AppError> {
    let mut api_messages: Vec<serde_json::Value> = Vec::new();
    for m in messages {
        api_messages.extend(openai_messages_for(m.role, &m.content)?);
    }
    // Reasoning knob is binary — no effort levels. On: `null` (the
    // provider applies its own model-tailored default; no explicit level
    // like "medium" is sent). Off: `"none"`. The field is always present,
    // never omitted.
    let reasoning_effort = if generate_reasoning { serde_json::Value::Null } else { json!("none") };
    let mut body = json!({
        "model": model,
        "max_tokens": MAX_TOKENS,
        "messages": api_messages,
        // temperature omitted: let the provider apply its own
        // model-tailored default — a hardcoded constant would be silent magic.
        "reasoning_effort": reasoning_effort
    });
    if !tools.is_empty() {
        body["tools"] = json!(tools
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.input_schema
                    }
                })
            })
            .collect::<Vec<_>>());
    }
    Ok(body)
}

pub(crate) fn openai_messages_for(
    role: MessageRole,
    blocks: &[ContentBlock],
) -> Result<Vec<serde_json::Value>, AppError> {
    let mut out: Vec<serde_json::Value> = Vec::new();
    let mut text_parts: Vec<String> = Vec::new();
    let mut reasoning_parts: Vec<String> = Vec::new();
    let mut tool_calls: Vec<serde_json::Value> = Vec::new();
    let mut tool_results: Vec<serde_json::Value> = Vec::new();

    for b in blocks {
        match b {
            ContentBlock::Text { text } => text_parts.push(text.clone()),
            ContentBlock::Reasoning { text, .. } => reasoning_parts.push(text.clone()),
            ContentBlock::ToolUse { id, name, input } => {
                let arguments = serde_json::to_string(input).map_err(|e| {
                    AppError::InternalError(anyhow::anyhow!("failed to serialize tool input to `arguments`: {e}"))
                })?;
                tool_calls.push(json!({
                    "id": id,
                    "type": "function",
                    "function": { "name": name, "arguments": arguments }
                }));
            }
            // The OpenAI `tool` wire message has no error flag (shape is
            // exactly `{role, tool_call_id, content}`): `is_error` — the
            // canonical model's failure marker — is deliberately dropped here,
            // unlike the Anthropic arm which emits it always-explicit. The `..`
            // makes the drop explicit rather than a silent omission.
            ContentBlock::ToolResult { tool_use_id, content, .. } => {
                tool_results.push(json!({
                    "role": "tool",
                    "tool_call_id": tool_use_id,
                    "content": content
                }));
            }
        }
    }

    let has_text = !text_parts.is_empty();
    let has_reasoning = !reasoning_parts.is_empty();
    let has_tool_calls = !tool_calls.is_empty();

    if has_text || has_reasoning || has_tool_calls {
        let content_value = if has_text { json!(text_parts.join("")) } else { json!(null) };
        let mut primary = json!({ "role": role_str(role), "content": content_value });
        if has_reasoning {
            primary["reasoning_content"] = json!(reasoning_parts.join(""));
        }
        if has_tool_calls {
            primary["tool_calls"] = json!(tool_calls);
        }
        out.push(primary);
    }

    out.extend(tool_results);

    Ok(out)
}

pub(crate) fn parse_openai_response(json: &serde_json::Value) -> Result<LlmAssistantTurn, AppError> {
    let message = json.get("choices").and_then(|c| c.get(0)).and_then(|c| c.get("message")).ok_or_else(|| {
        AppError::InternalError(anyhow::anyhow!("LLM response missing expected 'choices[0].message' field"))
    })?;

    let mut blocks: Vec<ContentBlock> = Vec::new();

    if let Some(serde_json::Value::String(r)) = message.get("reasoning_content") {
        if !r.is_empty() {
            blocks.push(ContentBlock::Reasoning { text: r.clone(), signature: None });
        }
    }

    let mut saw_content = false;
    if let Some(content) = message.get("content") {
        match content {
            serde_json::Value::String(s) => {
                saw_content = true;
                blocks.push(ContentBlock::Text { text: s.clone() });
            }
            serde_json::Value::Null => {}
            other => {
                return Err(AppError::InternalError(anyhow::anyhow!(
                    "LLM response choices[0].message.content is not a string or null: {other}"
                )))
            }
        }
    }

    if let Some(tool_calls) = message.get("tool_calls").and_then(|t| t.as_array()) {
        saw_content = true;
        for (i, tc) in tool_calls.iter().enumerate() {
            let id = tc
                .get("id")
                .and_then(|t| t.as_str())
                .ok_or_else(|| AppError::InternalError(anyhow::anyhow!("LLM response tool_calls[{i}] missing 'id'")))?;
            let function = tc.get("function").ok_or_else(|| {
                AppError::InternalError(anyhow::anyhow!("LLM response tool_calls[{i}] missing 'function'"))
            })?;
            let name = function.get("name").and_then(|n| n.as_str()).ok_or_else(|| {
                AppError::InternalError(anyhow::anyhow!("LLM response tool_calls[{i}].function missing 'name'"))
            })?;
            let arguments = function.get("arguments").and_then(|a| a.as_str()).unwrap_or("");
            let input = if arguments.is_empty() {
                serde_json::Value::Object(serde_json::Map::new())
            } else {
                serde_json::from_str(arguments).map_err(|e| {
                    AppError::InternalError(anyhow::anyhow!(
                        "LLM response tool_calls[{i}].function.arguments is not valid JSON: {e}; arguments = {arguments}"
                    ))
                })?
            };
            blocks.push(ContentBlock::ToolUse { id: id.to_string(), name: name.to_string(), input });
        }
    }

    if !saw_content {
        return Err(AppError::InternalError(anyhow::anyhow!(
            "LLM response choices[0].message carried neither text content nor tool_calls"
        )));
    }

    let stop_reason = json
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("finish_reason"))
        .and_then(|s| s.as_str())
        .map(|s| s.to_string());

    Ok(LlmAssistantTurn { blocks, stop_reason })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openai_tool_result_drops_is_error() {
        let blocks = vec![ContentBlock::ToolResult {
            tool_use_id: "tu_1".to_string(),
            content: serde_json::Value::String(
                "Validation error: Only SELECT statements are allowed for safety.".to_string(),
            ),
            is_error: true,
        }];
        let msgs = openai_messages_for(MessageRole::User, &blocks).unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(
            msgs[0],
            json!({
                "role": "tool",
                "tool_call_id": "tu_1",
                "content": "Validation error: Only SELECT statements are allowed for safety."
            })
        );
        assert!(msgs[0].get("is_error").is_none(), "OpenAI tool message must not leak the canonical is_error marker");
    }

    #[test]
    fn openai_tool_result_success_has_no_is_error_either() {
        let blocks = vec![ContentBlock::ToolResult {
            tool_use_id: "tu_2".to_string(),
            content: serde_json::Value::String("lock open".to_string()),
            is_error: false,
        }];
        let msgs = openai_messages_for(MessageRole::User, &blocks).unwrap();
        assert_eq!(msgs.len(), 1);
        assert!(msgs[0].get("is_error").is_none());
        assert_eq!(msgs[0]["tool_call_id"], "tu_2");
        assert_eq!(msgs[0]["content"], "lock open");
    }
}
