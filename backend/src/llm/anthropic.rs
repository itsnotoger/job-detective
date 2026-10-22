//! Anthropic Messages-API wire construction and parsing.

use serde_json::json;

use crate::content::ContentBlock;
use crate::error::AppError;
use crate::tools::ToolSpec;

use super::{role_str, LlmAssistantTurn, Message, MessageRole, MAX_TOKENS};

/// The Anthropic wire `role` for a message role. The staleness notice
/// (`Synthetic`) renders as an in-array `{"role":"system",...}` message
/// (mid-conversation system message; NO `mid_conv_system` block, NO beta
/// header — the body stays the plain Messages-API shape). Every other role
/// falls through to the shared `role_str` mapping.
fn anthropic_role(role: MessageRole) -> &'static str {
    if matches!(role, MessageRole::Synthetic) {
        "system"
    } else {
        role_str(role)
    }
}

/// The `budget_tokens` for the Anthropic thinking knob (plan 0052, inc 3):
/// 124k. The real Anthropic API requires `budget_tokens` to be STRICTLY less
/// than `max_tokens` (equal -> 400); 124k leaves 4k of `MAX_TOKENS` for the
/// response text. Signed-off named constant (was a `2048` literal — silent
/// magic). The local provider's actual honoring of the budget is unverified —
/// same open status as the OpenAI path's reasoning knob (plan 0052 open Q1).
const THINKING_BUDGET_TOKENS: u64 = 124 * 1024; // 126976

/// Build the Anthropic Messages-API request body (plan 0052, inc 3). Shared by
/// the REAL `AnthropicCompatible` send arm and the `[MOCK_ANTHROPIC]` mock
/// gate, so the mock exercises the exact wire bytes the real arm sends.
///
/// Send-side transform (canonical block → Anthropic wire block), block order
/// preserved:
///  - `Text` / `ToolUse` / `ToolResult` serialize as today (verbatim);
///  - `Reasoning { text, signature }` -> `{"type":"thinking","thinking":text}`,
///    with `["signature"] = signature` set ONLY when `signature` is `Some`
///    (omitted when `None` — reachable when an OpenAI-dialect turn precedes an
///    Anthropic-dialect turn; whether a real API would reject a signature-less
///    replay is open, plan 0052 Q3).
///
/// The thinking knob is ALWAYS explicit, never omitted (mirrors the OpenAI
/// arm's `reasoning_effort` comment): on ->
/// `{"type":"enabled","budget_tokens":THINKING_BUDGET_TOKENS}`, off ->
/// `{"type":"disabled"}`.
pub(crate) fn anthropic_body(
    model: &str,
    messages: &[Message],
    tools: &[ToolSpec],
    generate_reasoning: bool,
) -> serde_json::Value {
    // System message is already in the messages array via build_messages().
    // No need for the top-level "system" field — it would duplicate.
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
                    // `is_error` is ALWAYS explicit (plan 0069) — mirrors the
                    // always-explicit knob philosophy (`thinking`,
                    // `reasoning_effort`): a success emits `false`, a failure
                    // emits `true`, never omitted.
                    ContentBlock::ToolResult { tool_use_id, content, is_error } => json!({
                        "type": "tool_result",
                        "tool_use_id": tool_use_id,
                        "content": content,
                        "is_error": is_error
                    }),
                    ContentBlock::Reasoning { text, signature } => {
                        // `signature` omitted when `None` (see the doc).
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
        // temperature omitted (plan 0070): a real Anthropic request with extended
        // thinking (the generate_reasoning default, the `thinking` knob) is
        // rejected with a 400 when temperature != 1 — omitting it lets the
        // provider default cleanly.
    });
    // Thinking knob (plan 0052, inc 3): ALWAYS explicit, never omitted (an
    // omitted knob lets the provider apply its own default — mirrors the
    // OpenAI arm's `reasoning_effort`).
    body["thinking"] = if generate_reasoning {
        json!({ "type": "enabled", "budget_tokens": THINKING_BUDGET_TOKENS })
    } else {
        json!({ "type": "disabled" })
    };
    // Anthropic tool shape: {"name","description","input_schema"}.
    if !tools.is_empty() {
        body["tools"] = json!(tools
            .iter()
            .map(|t| { json!({ "name": t.name, "description": t.description, "input_schema": t.input_schema }) })
            .collect::<Vec<_>>());
    }
    body
}

/// Parse an Anthropic Messages-API response into a canonical block array.
/// Iterates the top-level `content` array: `text` blocks -> `Text`,
/// `tool_use` blocks -> `ToolUse`, `thinking` blocks -> `Reasoning` (pushed
/// FIRST, matching the OpenAI path's emit order; `signature` optional -> None
/// when absent, plan 0052 Q4), and `redacted_thinking` blocks are skipped
/// (opaque — nothing persisted). Any other block type is a clear error. A
/// `content` array carrying neither a text block nor a tool_use block is an
/// error (a thinking-only response is degenerate: it would persist an
/// assistant turn with empty visible text).
pub(crate) fn parse_anthropic_response(json: &serde_json::Value) -> Result<LlmAssistantTurn, AppError> {
    let content = json
        .get("content")
        .and_then(|c| c.as_array())
        .ok_or_else(|| AppError::InternalError(anyhow::anyhow!("LLM response missing expected 'content' array")))?;

    let mut blocks: Vec<ContentBlock> = Vec::new();
    // Whether the content array carried visible content (a text or tool_use
    // block) — `blocks` alone cannot tell, since a Reasoning block can be
    // present without either (plan 0071 F3, mirrors the OpenAI `saw_content`
    // guard).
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
                // `input` is required for a well-formed tool_use; a degenerate
                // provider that omits it defaults to an empty object (mirroring
                // the OpenAI empty-arguments handling below).
                let input = block.get("input").cloned().unwrap_or(serde_json::Value::Object(serde_json::Map::new()));
                blocks.push(ContentBlock::ToolUse { id: id.to_string(), name: name.to_string(), input });
            }
            "thinking" => {
                // Anthropic's thinking block (plan 0052): requires a
                // `thinking` string (mirrors the text-arm error pattern);
                // `signature` is an optional string — absent is accepted as
                // None (plan 0052 Q4). Pushed FIRST, matching the OpenAI
                // path's emit-order convention.
                let text = block.get("thinking").and_then(|t| t.as_str()).ok_or_else(|| {
                    AppError::InternalError(anyhow::anyhow!(
                        "LLM response content[{i}] is a thinking block but missing 'thinking' field"
                    ))
                })?;
                let signature = block.get("signature").and_then(|s| s.as_str()).map(|s| s.to_string());
                blocks.push(ContentBlock::Reasoning { text: text.to_string(), signature });
            }
            "redacted_thinking" => {
                // Skipped — no block persisted: opaque by design; a
                // placeholder would be fake data (plan 0052 Q4).
            }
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

    // The RAW provider stop reason (plan 0099 D13): stored verbatim. Absent is
    // None (a provider bug surfaced downstream by the role-based CHECK).
    let stop_reason = json.get("stop_reason").and_then(|s| s.as_str()).map(|s| s.to_string());

    Ok(LlmAssistantTurn { blocks, stop_reason })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shape-pin (plan 0069): a FAILED `tool_result` carries `is_error: true`
    /// ALWAYS-EXPLICIT on the Anthropic wire — the whole point of the Anthropic
    /// arm, and the deliberate contrast with the OpenAI arm (which drops the
    /// field entirely, see `openai_tool_result_drops_is_error`). This is the
    /// byte-exact pin for the `is_error`-on-the-Anthropic-wire property that
    /// the plan's end-to-end scenario 3 could not reach: in the confirmed base
    /// `mock_anthropic_endpoint` emits only thinking/redacted_thinking/text
    /// (never `tool_use`), so no tool_result ever reaches the wire via the
    /// public API. A failed result (is_error: true) is the load-bearing case.
    #[test]
    fn anthropic_tool_result_failed_emits_is_error_true() {
        let msg = Message {
            role: MessageRole::User,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "tu_1".to_string(),
                content: "Validation error: Only SELECT statements are allowed for safety.".to_string(),
                is_error: true,
            }],
        };
        let body = anthropic_body("mock-model", &[msg], &[], false);
        // Exact wire block: type/tool_use_id/content AND the always-explicit
        // is_error flag.
        assert_eq!(
            body["messages"][0]["content"][0],
            json!({
                "type": "tool_result",
                "tool_use_id": "tu_1",
                "content": "Validation error: Only SELECT statements are allowed for safety.",
                "is_error": true
            })
        );
        // The load-bearing assertion: the key is PRESENT and == true (always
        // explicit — never conditionally omitted on the Anthropic arm).
        assert_eq!(
            body["messages"][0]["content"][0].get("is_error"),
            Some(&json!(true)),
            "Anthropic tool_result must emit is_error: true always-explicit on failure"
        );
    }

    /// Shape-pin (plan 0069): a SUCCESS `tool_result` still carries
    /// `is_error: false` ALWAYS-EXPLICIT on the Anthropic wire. This is the
    /// load-bearing "always-explicit" guard — a success must STILL emit the key
    /// (unlike the OpenAI arm, which drops the key on both success and
    /// failure). Catches a regression where the transform conditionally omits
    /// `is_error` on success but emits it on failure (which would break the
    /// Anthropic contract that the field is always present).
    #[test]
    fn anthropic_tool_result_success_emits_is_error_false() {
        let msg = Message {
            role: MessageRole::User,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "tu_1".to_string(),
                content: "lock open".to_string(),
                is_error: false,
            }],
        };
        let body = anthropic_body("mock-model", &[msg], &[], false);
        // Exact wire block: type/tool_use_id/content AND the always-explicit
        // is_error flag, even on success.
        assert_eq!(
            body["messages"][0]["content"][0],
            json!({
                "type": "tool_result",
                "tool_use_id": "tu_1",
                "content": "lock open",
                "is_error": false
            })
        );
        // The load-bearing assertion: the key is PRESENT and == false (always
        // explicit — the Anthropic arm never omits it, success or failure).
        assert_eq!(
            body["messages"][0]["content"][0].get("is_error"),
            Some(&json!(false)),
            "Anthropic tool_result must emit is_error: false always-explicit on success"
        );
    }

    /// (plan 0071 F3) A response whose `content` array contains ONLY a
    /// `thinking` block carries no visible content — it must be rejected
    /// (mirrors the OpenAI parser's `saw_content` guard for
    /// reasoning-only messages), not persisted as an empty-text turn.
    #[test]
    fn anthropic_thinking_only_rejected() {
        let resp = json!({
            "content": [
                {"type": "thinking", "thinking": "x", "signature": "s"}
            ]
        });
        assert!(parse_anthropic_response(&resp).is_err());
    }

    /// (plan 0071 F3) A legitimate thinking-then-text response must still be
    /// accepted — the guard must not over-reject; the turn keeps both the
    /// Reasoning block (first) and the Text block.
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

    /// (plan 0071 F3) A legitimate thinking-then-tool_use response must still
    /// be accepted — the guard must not over-reject.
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
