//! OpenAI chat-completions wire construction and parsing.

use serde_json::json;

use crate::content::ContentBlock;
use crate::error::AppError;
use crate::tools::ToolSpec;

use super::{role_str, LlmAssistantTurn, Message, MessageRole, MAX_TOKENS};

/// Build the OpenAI chat-completions request body, mirroring
/// `anthropic::anthropic_body`: the canonical messages decomposed via
/// `openai_messages_for`, the always-present `reasoning_effort` generation
/// knob, and the top-level `tools` array (the OpenAI
/// `{"type":"function",...}` shape) when non-empty.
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
    // Reasoning generation knob (plan 0052): only an ON/OFF is
    // supported — no effort LEVELS (those were never signed off).
    //  - on  (generate_reasoning): `null` — leave the effort to the
    //    provider's model-tailored default (no "medium" level sent).
    //  - off: `"none"` — explicitly request no reasoning.
    // The field is always present (never omitted); the mock provider
    // ignores the knob entirely.
    let reasoning_effort = if generate_reasoning { serde_json::Value::Null } else { json!("none") };
    let mut body = json!({
        "model": model,
        "max_tokens": MAX_TOKENS,
        "messages": api_messages,
        // temperature omitted (plan 0070): let the provider apply its own
        // model-tailored default — a hardcoded constant was silent magic.
        "reasoning_effort": reasoning_effort
    });
    // OpenAI tool shape: {"type":"function","function":{...,"parameters"}}.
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

/// Decompose a canonical block array into the OpenAI chat-completions wire
/// shape. A message's blocks are split across possibly several wire messages:
///  - `Text` blocks concatenate into the primary message's `content`;
///  - `Reasoning` blocks concatenate into the primary message's
///    `reasoning_content` (the OpenAI-dialect re-feed of a prior turn's
///    reasoning — plan 0052);
///  - `ToolUse` blocks become the primary message's `tool_calls` (arguments
///    serialized as a JSON string, per OpenAI);
///  - `ToolResult` blocks become separate `{role:"tool", tool_call_id, content}`
///    messages, following the primary message.
///
/// The primary message is emitted only when it carries text, reasoning, or
/// tool calls (a user turn that is purely tool results is just the
/// `role:"tool"` messages).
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
            // OpenAI's `tool` message has NO error flag — the wire shape is
            // exactly `{role, tool_call_id, content}`. `is_error` (the canonical
            // model's failure marker, plan 0069) is deliberately dropped here,
            // unlike the Anthropic arm which emits it. The `..` makes the drop
            // explicit rather than a silent omission.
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
        let content_value = if has_text {
            json!(text_parts.join(""))
        } else {
            // No other content (e.g. a pure tool-call or reasoning turn):
            // `content` is null, not an empty string.
            json!(null)
        };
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

/// Parse an OpenAI chat-completions response into a canonical block array.
/// `choices[0].message.content` (a string, possibly empty) -> `Text`; `null`
/// content is skipped. `choices[0].message.reasoning_content` (a string,
/// OpenAI dialect) -> a `Reasoning` block placed FIRST in the turn's blocks
/// (mirrors the provider's emit order); `signature` is `None` — the OpenAI
/// path carries no provider signature. `choices[0].message.tool_calls[]` ->
/// `ToolUse`, where `function.arguments` is a JSON string parsed back to a
/// `Value` (empty string -> empty object). A message carrying neither text
/// nor tool_calls is an error (a reasoning-only message is degenerate: it
/// would end the tool loop with an empty final text).
pub(crate) fn parse_openai_response(json: &serde_json::Value) -> Result<LlmAssistantTurn, AppError> {
    let message = json.get("choices").and_then(|c| c.get(0)).and_then(|c| c.get("message")).ok_or_else(|| {
        AppError::InternalError(anyhow::anyhow!("LLM response missing expected 'choices[0].message' field"))
    })?;

    let mut blocks: Vec<ContentBlock> = Vec::new();

    // `reasoning_content` (OpenAI dialect, a string) -> Reasoning block FIRST
    // (see the doc). An empty string carries no trace — skipped like `null`
    // content.
    if let Some(serde_json::Value::String(r)) = message.get("reasoning_content") {
        if !r.is_empty() {
            blocks.push(ContentBlock::Reasoning { text: r.clone(), signature: None });
        }
    }

    // Whether the message carried visible content (text or tool_calls) —
    // `blocks` alone cannot tell, since a Reasoning block can be present
    // without either.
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

    // The RAW provider finish reason (plan 0099 D13): stored verbatim. Absent
    // is None (a provider bug surfaced downstream by the role-based CHECK).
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

    /// Shape-pin (plan 0069): the OpenAI `tool` message must be EXACTLY
    /// `{role:"tool", tool_call_id, content}` — the OpenAI wire format has no
    /// error flag, so the canonical `is_error` marker is deliberately dropped on
    /// this path. This is the deliberate divergence from the Anthropic arm
    /// (`anthropic_body`), which emits `is_error` always-explicit. The pin
    /// catches a regression where the canonical field leaks into the OpenAI
    /// body. A failed result (is_error: true) is the load-bearing case: even
    /// with a failure marker set, nothing error-related may reach the wire.
    #[test]
    fn openai_tool_result_drops_is_error() {
        let blocks = vec![ContentBlock::ToolResult {
            tool_use_id: "tu_1".to_string(),
            content: "Validation error: Only SELECT statements are allowed for safety.".to_string(),
            is_error: true,
        }];
        let msgs = openai_messages_for(MessageRole::User, &blocks).unwrap();
        assert_eq!(msgs.len(), 1);
        // Exact wire shape: role/tool_call_id/content and NOTHING else.
        assert_eq!(
            msgs[0],
            json!({
                "role": "tool",
                "tool_call_id": "tu_1",
                "content": "Validation error: Only SELECT statements are allowed for safety."
            })
        );
        // The load-bearing assertion: no `is_error` key on the wire.
        assert!(msgs[0].get("is_error").is_none(), "OpenAI tool message must not leak the canonical is_error marker");
    }

    /// A SUCCESS result (is_error: false) yields the identical shape — the field
    /// is dropped regardless of its value, not merely when it is true. Guards
    /// against a future transform that conditionally omits `is_error` on success
    /// but emits it on failure (which would still break OpenAI).
    #[test]
    fn openai_tool_result_success_has_no_is_error_either() {
        let blocks = vec![ContentBlock::ToolResult {
            tool_use_id: "tu_2".to_string(),
            content: "lock open".to_string(),
            is_error: false,
        }];
        let msgs = openai_messages_for(MessageRole::User, &blocks).unwrap();
        assert_eq!(msgs.len(), 1);
        assert!(msgs[0].get("is_error").is_none());
        assert_eq!(msgs[0]["tool_call_id"], "tu_2");
        assert_eq!(msgs[0]["content"], "lock open");
    }
}
