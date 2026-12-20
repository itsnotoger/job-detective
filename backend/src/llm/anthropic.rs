use serde_json::json;

use crate::content::ContentBlock;
use crate::error::AppError;
use crate::tools::ToolSpec;

use super::{role_str, LlmAssistantTurn, Message, MessageRole};

fn anthropic_role(role: MessageRole) -> &'static str {
    if matches!(role, MessageRole::Synthetic) {
        "system"
    } else {
        role_str(role)
    }
}

/// Test-only fixture value mirroring the provisioner's constant: `THINKING_BUDGET_TOKENS`
/// is a required env key, so production code never falls back to this. Anthropic wire
/// requires `budget_tokens` < `max_tokens` (equal -> 400); 124k = 128k - 4k headroom.
#[cfg(test)]
pub(crate) const DEFAULT_THINKING_BUDGET_TOKENS: u64 = 124 * 1024;

fn anthropic_cache_control(ttl: crate::llm::cache::CacheTtl) -> serde_json::Value {
    use crate::llm::cache::{CacheTtl, ANTHROPIC_CACHE_TYPE, ANTHROPIC_TTL_LONG, ANTHROPIC_TTL_SHORT};
    match ttl {
        CacheTtl::Off => unreachable!("anthropic_cache_control is only called when cache_ttl != Off"),
        CacheTtl::Short => json!({ "type": ANTHROPIC_CACHE_TYPE, "ttl": ANTHROPIC_TTL_SHORT }),
        CacheTtl::Long => json!({ "type": ANTHROPIC_CACHE_TYPE, "ttl": ANTHROPIC_TTL_LONG }),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn anthropic_body(
    model: &str,
    messages: &[Message],
    tools: &[ToolSpec],
    generate_reasoning: bool,
    max_completion_tokens: u64,
    thinking_budget_tokens: u64,
    cache_ttl: crate::llm::cache::CacheTtl,
    branch_points: &[crate::llm::cache::BranchPoint],
) -> serde_json::Value {
    let positions: std::collections::HashSet<(usize, usize)> = if cache_ttl == crate::llm::cache::CacheTtl::Off {
        std::collections::HashSet::new()
    } else {
        let eligible = |r: MessageRole| matches!(r, MessageRole::User | MessageRole::Assistant);
        let markable = |b: &ContentBlock| match b {
            ContentBlock::Text { text } => !text.is_empty(),
            ContentBlock::ToolUse { .. } | ContentBlock::ToolResult { .. } => true,
            ContentBlock::Reasoning { .. } => false,
        };
        crate::llm::cache::message_marker_positions(messages, branch_points, &eligible, &markable).into_iter().collect()
    };

    let api_messages: Vec<serde_json::Value> = messages
        .iter()
        .enumerate()
        .map(|(mi, m)| {
            let blocks: Vec<serde_json::Value> = m
                .content
                .iter()
                .enumerate()
                .map(|(bi, b)| {
                    let mut block = match b {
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
                    };
                    if positions.contains(&(mi, bi)) {
                        block["cache_control"] = anthropic_cache_control(cache_ttl);
                    }
                    block
                })
                .collect();
            json!({ "role": anthropic_role(m.role), "content": blocks })
        })
        .collect();
    let mut body = json!({
        "model": model,
        "max_tokens": max_completion_tokens,
        "messages": api_messages
        // temperature omitted: Anthropic rejects temperature != 1 when extended thinking is enabled (400).
    });
    body["thinking"] = if generate_reasoning {
        json!({ "type": "enabled", "budget_tokens": thinking_budget_tokens })
    } else {
        json!({ "type": "disabled" })
    };
    if !tools.is_empty() {
        let mut tool_defs: Vec<serde_json::Value> = tools
            .iter()
            .map(|t| json!({ "name": t.name, "description": t.description, "input_schema": t.input_schema }))
            .collect();
        if cache_ttl != crate::llm::cache::CacheTtl::Off {
            let last = tool_defs.len() - 1;
            tool_defs[last]["cache_control"] = anthropic_cache_control(cache_ttl);
        }
        body["tools"] = json!(tool_defs);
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
    use crate::llm::DEFAULT_MAX_COMPLETION_TOKENS;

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
            source_id: None,
        };
        let body = anthropic_body(
            "mock-model",
            &[msg],
            &[],
            false,
            DEFAULT_MAX_COMPLETION_TOKENS,
            DEFAULT_THINKING_BUDGET_TOKENS,
            crate::llm::cache::CacheTtl::Off,
            &[],
        );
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
            source_id: None,
        };
        let body = anthropic_body(
            "mock-model",
            &[msg],
            &[],
            false,
            DEFAULT_MAX_COMPLETION_TOKENS,
            DEFAULT_THINKING_BUDGET_TOKENS,
            crate::llm::cache::CacheTtl::Off,
            &[],
        );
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

    use crate::llm::cache::{BranchPoint, CacheTtl};

    fn tmsg(role: MessageRole, id: Option<&str>, blocks: Vec<ContentBlock>) -> Message {
        Message { role, content: blocks, source_id: id.map(|s| s.to_string()) }
    }
    fn txt(s: &str) -> ContentBlock {
        ContentBlock::Text { text: s.to_string() }
    }
    fn two_tools() -> Vec<ToolSpec> {
        (0..2)
            .map(|i| ToolSpec {
                name: format!("tool{i}"),
                description: format!("desc{i}"),
                input_schema: json!({ "type": "object" }),
                await_user_input: false,
                records_calibration: false,
            })
            .collect()
    }
    fn count_markers(body: &serde_json::Value) -> usize {
        let mut n = 0;
        if let Some(tools) = body.get("tools").and_then(|t| t.as_array()) {
            n += tools.iter().filter(|t| t.get("cache_control").is_some()).count();
        }
        if let Some(msgs) = body.get("messages").and_then(|m| m.as_array()) {
            for m in msgs {
                if let Some(blocks) = m.get("content").and_then(|c| c.as_array()) {
                    n += blocks.iter().filter(|b| b.get("cache_control").is_some()).count();
                }
            }
        }
        n
    }

    #[test]
    fn marker_off_is_byte_identical_to_pre_marker_wire() {
        let msgs = vec![
            tmsg(MessageRole::System, None, vec![txt("SYS")]),
            tmsg(MessageRole::User, Some("u1"), vec![txt("first")]),
            tmsg(
                MessageRole::Assistant,
                Some("a1"),
                vec![ContentBlock::Reasoning { text: "think".into(), signature: Some("sig".into()) }, txt("reply")],
            ),
            tmsg(MessageRole::User, Some("u2"), vec![txt("second")]),
        ];
        let bp = vec![BranchPoint { node_ids: vec!["u1".to_string()], variant_count: 2, depth: 1 }];
        let body = anthropic_body(
            "m",
            &msgs,
            &two_tools(),
            true,
            DEFAULT_MAX_COMPLETION_TOKENS,
            DEFAULT_THINKING_BUDGET_TOKENS,
            CacheTtl::Off,
            &bp,
        );
        let expected = json!({
            "model": "m",
            "max_tokens": 128 * 1024,
            "messages": [
                { "role": "system", "content": [ { "type": "text", "text": "SYS" } ] },
                { "role": "user", "content": [ { "type": "text", "text": "first" } ] },
                { "role": "assistant", "content": [
                    { "type": "thinking", "thinking": "think", "signature": "sig" },
                    { "type": "text", "text": "reply" }
                ] },
                { "role": "user", "content": [ { "type": "text", "text": "second" } ] }
            ],
            "thinking": { "type": "enabled", "budget_tokens": 124 * 1024 },
            "tools": [
                { "name": "tool0", "description": "desc0", "input_schema": { "type": "object" } },
                { "name": "tool1", "description": "desc1", "input_schema": { "type": "object" } }
            ]
        });
        assert_eq!(body, expected, "off = today's wire exactly (no cache fields anywhere)");
        assert_eq!(count_markers(&body), 0, "off = zero markers, even with a branch point");
    }

    #[test]
    fn marker_short_turn1_with_tools_marks_last_tool_and_tail() {
        let msgs = vec![
            tmsg(MessageRole::System, None, vec![txt("SYS")]),
            tmsg(MessageRole::User, Some("u1"), vec![txt("first")]),
        ];
        let body = anthropic_body(
            "m",
            &msgs,
            &two_tools(),
            false,
            DEFAULT_MAX_COMPLETION_TOKENS,
            DEFAULT_THINKING_BUDGET_TOKENS,
            CacheTtl::Short,
            &[],
        );
        let tools = body["tools"].as_array().unwrap();
        assert!(tools[0].get("cache_control").is_none(), "only the LAST tool carries slot 1");
        assert_eq!(tools[1]["cache_control"], json!({ "type": "ephemeral", "ttl": "5m" }), "short = explicit 5m");
        let wire = body["messages"].as_array().unwrap();
        assert!(wire[0]["content"].as_array().unwrap().iter().all(|b| b.get("cache_control").is_none()));
        assert_eq!(
            wire[1]["content"][0]["cache_control"],
            json!({ "type": "ephemeral", "ttl": "5m" }),
            "tail marker on the last markable block of the last message"
        );
        assert_eq!(count_markers(&body), 2);
    }

    #[test]
    fn marker_long_emits_provider_ttl() {
        let msgs = vec![
            tmsg(MessageRole::System, None, vec![txt("SYS")]),
            tmsg(MessageRole::User, Some("u1"), vec![txt("first")]),
        ];
        let body = anthropic_body(
            "m",
            &msgs,
            &two_tools(),
            false,
            DEFAULT_MAX_COMPLETION_TOKENS,
            DEFAULT_THINKING_BUDGET_TOKENS,
            CacheTtl::Long,
            &[],
        );
        assert_eq!(
            body["tools"].as_array().unwrap()[1]["cache_control"],
            json!({ "type": "ephemeral", "ttl": "1h" }),
            "long = ttl 1h on the tool marker"
        );
        assert_eq!(
            body["messages"].as_array().unwrap()[1]["content"][0]["cache_control"],
            json!({ "type": "ephemeral", "ttl": "1h" }),
            "long = ttl 1h on the tail marker"
        );
        assert_eq!(count_markers(&body), 2, "last tool + tail");
    }

    #[test]
    fn marker_short_turn2_linear_tail_and_head() {
        let msgs = vec![
            tmsg(MessageRole::System, None, vec![txt("SYS")]),
            tmsg(MessageRole::User, Some("u1"), vec![txt("first")]),
            tmsg(MessageRole::Assistant, Some("a1"), vec![txt("reply")]),
            tmsg(MessageRole::User, Some("u2"), vec![txt("second")]),
        ];
        let body = anthropic_body(
            "m",
            &msgs,
            &two_tools(),
            false,
            DEFAULT_MAX_COMPLETION_TOKENS,
            DEFAULT_THINKING_BUDGET_TOKENS,
            CacheTtl::Short,
            &[],
        );
        let wire = body["messages"].as_array().unwrap();
        assert_eq!(wire[3]["content"][0]["cache_control"], json!({ "type": "ephemeral", "ttl": "5m" }));
        assert!(
            wire[1]["content"][0].get("cache_control").is_none(),
            "no marker on turn-1 user (only head + tail without branch points)"
        );
        assert!(wire[2]["content"][0].get("cache_control").is_none());
        assert_eq!(count_markers(&body), 2);
    }

    #[test]
    fn marker_short_branch_point_marks_run_end() {
        let msgs = vec![
            tmsg(MessageRole::System, None, vec![txt("SYS")]),
            tmsg(MessageRole::User, Some("u1"), vec![txt("first")]),
            tmsg(MessageRole::Assistant, Some("a1"), vec![txt("reply1")]),
            tmsg(MessageRole::User, Some("u2"), vec![txt("second")]),
        ];
        let bp = vec![BranchPoint { node_ids: vec!["u1".to_string()], variant_count: 2, depth: 1 }];
        let body = anthropic_body(
            "m",
            &msgs,
            &two_tools(),
            false,
            DEFAULT_MAX_COMPLETION_TOKENS,
            DEFAULT_THINKING_BUDGET_TOKENS,
            CacheTtl::Short,
            &bp,
        );
        let wire = body["messages"].as_array().unwrap();
        assert_eq!(
            wire[1]["content"][0]["cache_control"],
            json!({ "type": "ephemeral", "ttl": "5m" }),
            "branch marker on the run's last markable block"
        );
        assert_eq!(
            wire[3]["content"][0]["cache_control"],
            json!({ "type": "ephemeral", "ttl": "5m" }),
            "tail marker on the final message"
        );
        assert_eq!(count_markers(&body), 3, "head + branch + tail = 3 markers");
    }

    #[test]
    fn marker_short_tool_loop_tail_on_tool_result() {
        let msgs = vec![
            tmsg(MessageRole::System, None, vec![txt("SYS")]),
            tmsg(MessageRole::User, Some("u1"), vec![txt("first")]),
            tmsg(
                MessageRole::Assistant,
                Some("c1"),
                vec![ContentBlock::ToolUse { id: "tu_1".into(), name: "tool0".into(), input: json!({}) }],
            ),
            tmsg(
                MessageRole::User,
                Some("r1"),
                vec![ContentBlock::ToolResult {
                    tool_use_id: "tu_1".into(),
                    content: json!("result"),
                    is_error: false,
                }],
            ),
        ];
        let body = anthropic_body(
            "m",
            &msgs,
            &two_tools(),
            false,
            DEFAULT_MAX_COMPLETION_TOKENS,
            DEFAULT_THINKING_BUDGET_TOKENS,
            CacheTtl::Short,
            &[],
        );
        let wire = body["messages"].as_array().unwrap();
        assert_eq!(
            wire[3]["content"][0]["cache_control"],
            json!({ "type": "ephemeral", "ttl": "5m" }),
            "tail on the tool_result block"
        );
        assert_eq!(
            body["tools"].as_array().unwrap()[1]["cache_control"],
            json!({ "type": "ephemeral", "ttl": "5m" }),
            "slot 1 present when tools non-empty"
        );
        assert_eq!(count_markers(&body), 2);
    }

    #[test]
    fn marker_short_continue_at_assistant_leaf_walks_back_over_thinking() {
        let msgs = vec![
            tmsg(MessageRole::System, None, vec![txt("SYS")]),
            tmsg(MessageRole::User, Some("u1"), vec![txt("first")]),
            tmsg(
                MessageRole::Assistant,
                Some("a1"),
                vec![ContentBlock::Reasoning { text: "think".into(), signature: None }, txt("reply")],
            ),
        ];
        let body = anthropic_body(
            "m",
            &msgs,
            &[],
            false,
            DEFAULT_MAX_COMPLETION_TOKENS,
            DEFAULT_THINKING_BUDGET_TOKENS,
            CacheTtl::Short,
            &[],
        );
        let wire = body["messages"].as_array().unwrap();
        assert!(wire[2]["content"][0].get("cache_control").is_none(), "thinking block can't carry a marker");
        assert_eq!(
            wire[2]["content"][1]["cache_control"],
            json!({ "type": "ephemeral", "ttl": "5m" }),
            "walk back within the assistant message to its text block"
        );
        assert!(body.get("tools").is_none(), "no tools array when tools are empty");
        assert_eq!(count_markers(&body), 1, "no slot 1 without tools");
    }

    #[test]
    fn marker_short_branch_run_ending_in_synthetic_walks_back_to_user() {
        let msgs = vec![
            tmsg(MessageRole::System, None, vec![txt("SYS")]),
            tmsg(MessageRole::User, Some("u1"), vec![txt("first")]),
            tmsg(MessageRole::Synthetic, Some("n1"), vec![txt("[System notice] data changed")]),
            tmsg(MessageRole::Assistant, Some("a1"), vec![txt("reply")]),
            tmsg(MessageRole::User, Some("u2"), vec![txt("second")]),
        ];
        let bp = vec![BranchPoint { node_ids: vec!["u1".to_string(), "n1".to_string()], variant_count: 2, depth: 1 }];
        let body = anthropic_body(
            "m",
            &msgs,
            &[],
            false,
            DEFAULT_MAX_COMPLETION_TOKENS,
            DEFAULT_THINKING_BUDGET_TOKENS,
            CacheTtl::Short,
            &bp,
        );
        let wire = body["messages"].as_array().unwrap();
        assert!(
            wire[2]["content"].as_array().unwrap().iter().all(|b| b.get("cache_control").is_none()),
            "the synthetic notice (wire system) is not eligible for Anthropic markers"
        );
        assert_eq!(
            wire[1]["content"][0]["cache_control"],
            json!({ "type": "ephemeral", "ttl": "5m" }),
            "walk back within the run segment to the U node"
        );
        assert_eq!(wire[4]["content"][0]["cache_control"], json!({ "type": "ephemeral", "ttl": "5m" }), "tail on u2");
        assert_eq!(count_markers(&body), 2);
    }

    #[test]
    fn marker_short_two_branch_points_fill_all_four_slots() {
        let msgs = vec![
            tmsg(MessageRole::System, None, vec![txt("SYS")]),
            tmsg(MessageRole::User, Some("u1"), vec![txt("first")]),
            tmsg(MessageRole::Assistant, Some("a1"), vec![txt("reply1")]),
            tmsg(MessageRole::User, Some("u2"), vec![txt("second")]),
            tmsg(MessageRole::Assistant, Some("a2"), vec![txt("reply2")]),
            tmsg(MessageRole::User, Some("u3"), vec![txt("third")]),
        ];
        let bp = vec![
            BranchPoint { node_ids: vec!["u1".to_string()], variant_count: 2, depth: 1 },
            BranchPoint { node_ids: vec!["u2".to_string()], variant_count: 2, depth: 3 },
        ];
        let body = anthropic_body(
            "m",
            &msgs,
            &two_tools(),
            false,
            DEFAULT_MAX_COMPLETION_TOKENS,
            DEFAULT_THINKING_BUDGET_TOKENS,
            CacheTtl::Short,
            &bp,
        );
        let wire = body["messages"].as_array().unwrap();
        for (i, why) in [(1usize, "u1 branch"), (3, "u2 branch"), (5, "u3 tail")] {
            assert_eq!(
                wire[i]["content"][0]["cache_control"],
                json!({ "type": "ephemeral", "ttl": "5m" }),
                "{why} marker"
            );
        }
        assert_eq!(count_markers(&body), 4, "head + 2 branches + tail = exactly 4 (the provider cap)");
    }

    #[test]
    fn marker_dedupes_coincident_branch_and_tail() {
        let msgs = vec![tmsg(MessageRole::User, Some("u1"), vec![txt("first")])];
        let bp = vec![BranchPoint { node_ids: vec!["u1".to_string()], variant_count: 2, depth: 0 }];
        let body = anthropic_body(
            "m",
            &msgs,
            &two_tools(),
            false,
            DEFAULT_MAX_COMPLETION_TOKENS,
            DEFAULT_THINKING_BUDGET_TOKENS,
            CacheTtl::Short,
            &bp,
        );
        assert_eq!(count_markers(&body), 2, "slot 1 + the single deduped position");
    }

    #[test]
    fn marker_empty_text_block_cannot_carry_marker() {
        let msgs = vec![
            tmsg(MessageRole::System, None, vec![txt("SYS")]),
            tmsg(MessageRole::User, Some("u1"), vec![txt("first")]),
            tmsg(MessageRole::Assistant, Some("a1"), vec![ContentBlock::Text { text: String::new() }]),
        ];
        let body = anthropic_body(
            "m",
            &msgs,
            &[],
            false,
            DEFAULT_MAX_COMPLETION_TOKENS,
            DEFAULT_THINKING_BUDGET_TOKENS,
            CacheTtl::Short,
            &[],
        );
        let wire = body["messages"].as_array().unwrap();
        assert!(wire[2]["content"][0].get("cache_control").is_none(), "empty text is unmarkable");
        assert_eq!(
            wire[1]["content"][0]["cache_control"],
            json!({ "type": "ephemeral", "ttl": "5m" }),
            "tail walks back to u1"
        );
        assert_eq!(count_markers(&body), 1);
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
