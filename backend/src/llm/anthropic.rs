use serde_json::json;

use crate::content::ContentBlock;
use crate::error::AppError;
use crate::tools::ToolSpec;

use super::{role_str, LlmAssistantTurn, Message, MessageRole, MAX_TOKENS};

fn anthropic_role(role: MessageRole) -> &'static str {
    if matches!(role, MessageRole::Synthetic) {
        "system"
    } else {
        role_str(role)
    }
}

/// The `budget_tokens` for the Anthropic thinking knob. The real Anthropic API requires
/// `budget_tokens` to be STRICTLY less than `max_tokens` (equal -> 400); 124k leaves 4k of
/// `MAX_TOKENS` for the response text.
const THINKING_BUDGET_TOKENS: u64 = 124 * 1024;

/// Build the Anthropic Messages-API request body. A Reasoning block's `signature`
/// is omitted when `None` — `None` is reachable when an OpenAI-dialect turn precedes
/// an Anthropic-dialect turn (no signature was captured by that arm).
pub(crate) fn anthropic_body(
    model: &str,
    messages: &[Message],
    tools: &[ToolSpec],
    generate_reasoning: bool,
) -> serde_json::Value {
    let api_messages: Vec<serde_json::Value> = messages
        .iter()
        .map(|m| {
            let blocks: Vec<serde_json::Value> = m
                .content
                .iter()
                .map(|b| match b {
                    ContentBlock::Text { text } => json!({ "type": "text", "text": text }),
                    ContentBlock::ToolUse { id, name, input } => json!({
                        "type": "tool_use",
                        "id": id,
                        "name": name,
                        "input": input
                    }),
                    ContentBlock::ToolResult { tool_use_id, content, is_error } => json!({
                        "type": "tool_result",
                        "tool_use_id": tool_use_id,
                        "content": content,
                        "is_error": is_error
                    }),
                    ContentBlock::Reasoning { text, signature } => {
                        let mut block = json!({ "type": "thinking", "thinking": text });
                        if let Some(sig) = signature {
                            block["signature"] = json!(sig);
                        }
                        block
                    }
                })
                .collect();
            json!({ "role": anthropic_role(m.role), "content": blocks })
        })
        .collect();
    let mut body = json!({
        "model": model,
        "max_tokens": MAX_TOKENS,
        "messages": api_messages
        // temperature omitted: a real Anthropic request with extended thinking is
        // rejected with a 400 when temperature != 1.
    });
    body["thinking"] = if generate_reasoning {
        json!({ "type": "enabled", "budget_tokens": THINKING_BUDGET_TOKENS })
    } else {
        json!({ "type": "disabled" })
    };
    if !tools.is_empty() {
        body["tools"] = json!(tools
            .iter()
            .map(|t| { json!({ "name": t.name, "description": t.description, "input_schema": t.input_schema }) })
            .collect::<Vec<_>>());
    }
    body
}

pub(crate) fn parse_anthropic_response(json: &serde_json::Value) -> Result<LlmAssistantTurn, AppError> {
    let content = json
        .get("content")
        .and_then(|c| c.as_array())
        .ok_or_else(|| AppError::InternalError(anyhow::anyhow!("LLM response missing expected 'content' array")))?;

    let mut blocks: Vec<ContentBlock> = Vec::new();
    let mut saw_content = false;
    for (i, block) in content.iter().enumerate() {
        let btype = block.get("type").and_then(|t| t.as_str()).unwrap_or("");
        match btype {
            "text" => {
                saw_content = true;
                let text = block.get("text").and_then(|t| t.as_str()).ok_or_else(|| {
                    AppError::InternalError(anyhow::anyhow!(
                        "LLM response content[{i}] is a text block but missing 'text' field"
                    ))
                })?;
                blocks.push(ContentBlock::Text { text: text.to_string() });
            }
            "tool_use" => {
                saw_content = true;
                let id = block.get("id").and_then(|t| t.as_str()).ok_or_else(|| {
                    AppError::InternalError(anyhow::anyhow!(
                        "LLM response content[{i}] is a tool_use block but missing 'id'"
                    ))
                })?;
                let name = block.get("name").and_then(|t| t.as_str()).ok_or_else(|| {
                    AppError::InternalError(anyhow::anyhow!(
                        "LLM response content[{i}] is a tool_use block but missing 'name'"
                    ))
                })?;
                let input = block.get("input").cloned().unwrap_or(serde_json::Value::Object(serde_json::Map::new()));
                blocks.push(ContentBlock::ToolUse { id: id.to_string(), name: name.to_string(), input });
            }
            "thinking" => {
                let text = block.get("thinking").and_then(|t| t.as_str()).ok_or_else(|| {
                    AppError::InternalError(anyhow::anyhow!(
                        "LLM response content[{i}] is a thinking block but missing 'thinking' field"
                    ))
                })?;
                let signature = block.get("signature").and_then(|s| s.as_str()).map(|s| s.to_string());
                blocks.push(ContentBlock::Reasoning { text: text.to_string(), signature });
            }
            "redacted_thinking" => {}
            other => {
                return Err(AppError::InternalError(anyhow::anyhow!(
                    "LLM response content[{i}] has unsupported block type: {other}"
                )));
            }
        }
    }

    if !saw_content {
        return Err(AppError::InternalError(anyhow::anyhow!(
            "LLM response content carried neither a text block nor a tool_use block"
        )));
    }

    let stop_reason = json.get("stop_reason").and_then(|s| s.as_str()).map(|s| s.to_string());

    Ok(LlmAssistantTurn { blocks, stop_reason })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anthropic_tool_result_failed_emits_is_error_true() {
        let msg = Message {
            role: MessageRole::User,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "tu_1".to_string(),
                content: serde_json::Value::String(
                    "Validation error: Only SELECT statements are allowed for safety.".to_string(),
                ),
                is_error: true,
            }],
        };
        let body = anthropic_body("mock-model", &[msg], &[], false);
        assert_eq!(
            body["messages"][0]["content"][0],
            json!({
                "type": "tool_result",
                "tool_use_id": "tu_1",
                "content": "Validation error: Only SELECT statements are allowed for safety.",
                "is_error": true
            })
        );
        assert_eq!(
            body["messages"][0]["content"][0].get("is_error"),
            Some(&json!(true)),
            "Anthropic tool_result must emit is_error: true always-explicit on failure"
        );
    }

    #[test]
    fn anthropic_tool_result_success_emits_is_error_false() {
        let msg = Message {
            role: MessageRole::User,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "tu_1".to_string(),
                content: serde_json::Value::String("lock open".to_string()),
                is_error: false,
            }],
        };
        let body = anthropic_body("mock-model", &[msg], &[], false);
        assert_eq!(
            body["messages"][0]["content"][0],
            json!({
                "type": "tool_result",
                "tool_use_id": "tu_1",
                "content": "lock open",
                "is_error": false
            })
        );
        assert_eq!(
            body["messages"][0]["content"][0].get("is_error"),
            Some(&json!(false)),
            "Anthropic tool_result must emit is_error: false always-explicit on success"
        );
    }

    #[test]
    fn anthropic_thinking_only_rejected() {
        let resp = json!({
            "content": [
                {"type": "thinking", "thinking": "x", "signature": "s"}
            ]
        });
        assert!(parse_anthropic_response(&resp).is_err());
    }

    #[test]
    fn anthropic_thinking_then_text_accepted() {
        let resp = json!({
            "content": [
                {"type": "thinking", "thinking": "x", "signature": "s"},
                {"type": "text", "text": "hello"}
            ]
        });
        let turn = parse_anthropic_response(&resp).unwrap();
        assert_eq!(turn.blocks.len(), 2);
        assert!(matches!(&turn.blocks[0], ContentBlock::Reasoning { .. }));
        assert!(matches!(&turn.blocks[1], ContentBlock::Text { text } if !text.is_empty()));
    }

    #[test]
    fn anthropic_thinking_then_tool_use_accepted() {
        let resp = json!({
            "content": [
                {"type": "thinking", "thinking": "x", "signature": "s"},
                {"type": "tool_use", "id": "tu_1", "name": "search", "input": {"q": "1"}}
            ]
        });
        let turn = parse_anthropic_response(&resp).unwrap();
        assert_eq!(turn.blocks.len(), 2);
        assert!(matches!(&turn.blocks[0], ContentBlock::Reasoning { .. }));
        assert!(matches!(&turn.blocks[1], ContentBlock::ToolUse { .. }));
    }
}
