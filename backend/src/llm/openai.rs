use serde_json::json;

use crate::content::ContentBlock;
use crate::error::AppError;
use crate::tools::ToolSpec;

use super::{role_str, LlmAssistantTurn, Message, MessageRole, MAX_TOKENS};

/// The per-breakpoint `prompt_cache_breakpoint` object for a TTL setting.
/// Always explicit values: `short` = `{mode: "explicit", ttl: "30m"}`; `long` =
/// `ttl: "12h"`. (The top-level `prompt_cache_options.ttl` is 30m-only and is
/// deliberately omitted.)
fn openai_breakpoint(ttl: crate::llm::cache::CacheTtl) -> serde_json::Value {
    use crate::llm::cache::{CacheTtl, OPENAI_CACHE_MODE, OPENAI_TTL_LONG, OPENAI_TTL_SHORT};
    match ttl {
        CacheTtl::Off => unreachable!("openai_breakpoint is only called when cache_ttl != Off"),
        CacheTtl::Short => json!({ "mode": OPENAI_CACHE_MODE, "ttl": OPENAI_TTL_SHORT }),
        CacheTtl::Long => json!({ "mode": OPENAI_CACHE_MODE, "ttl": OPENAI_TTL_LONG }),
    }
}

/// Build the OpenAI chat-completions request body. A top-level
/// `prompt_cache_options: {mode: "explicit"}` is ALWAYS present — it actively
/// suppresses the provider's implicit cache (with zero breakpoints, off means
/// "no caching at all", not "let the provider decide"). For `short`/`long`
/// the 4-slot marker plan is additionally applied: `prompt_cache_breakpoint`
/// on the system message (slot 1 — covers tools + system, since tools render
/// before system on this wire) and on the tail / branch-point messages (slots
/// 2–4), each rendered in content-parts form.
pub(crate) fn openai_body(
    model: &str,
    messages: &[Message],
    tools: &[ToolSpec],
    generate_reasoning: bool,
    cache_ttl: crate::llm::cache::CacheTtl,
    branch_points: &[crate::llm::cache::BranchPoint],
) -> Result<serde_json::Value, AppError> {
    // Build the wire messages, tracking each canonical Message's api_message
    // range so marker block indices (slots 2–4) map onto the flattened wire
    // (a ToolResult block becomes its own `tool` api_message after the
    // message's primary, if any).
    #[derive(Clone, Copy)]
    struct ApiRange {
        base: usize,
        has_primary: bool,
    }
    let mut api_messages: Vec<serde_json::Value> = Vec::new();
    let mut ranges: Vec<ApiRange> = Vec::new();
    for m in messages {
        let base = api_messages.len();
        let produced = openai_messages_for(m.role, &m.content)?;
        // The primary (if produced) is the first, and is the only non-`tool`
        // message in the batch.
        let has_primary = !produced.is_empty() && produced[0].get("role").and_then(|r| r.as_str()) != Some("tool");
        ranges.push(ApiRange { base, has_primary });
        api_messages.extend(produced);
    }

    if cache_ttl != crate::llm::cache::CacheTtl::Off {
        let eligible = |r: MessageRole| matches!(r, MessageRole::System | MessageRole::User | MessageRole::Synthetic);
        let markable = |b: &ContentBlock| match b {
            ContentBlock::Text { text } => !text.is_empty(),
            ContentBlock::ToolResult { .. } => true,
            _ => false,
        };
        let positions = crate::llm::cache::message_marker_positions(messages, branch_points, &eligible, &markable);

        // Collect (api_message_index, is_tool) targets: slot 1 (system) first,
        // then the slot 2–4 positions; dedup by api_message_index so a
        // coincident slot keeps a single breakpoint (≤ 4 total with slot 1).
        let mut targets: Vec<(usize, bool)> = Vec::new();
        if let Some(sys_idx) = messages.iter().position(|m| matches!(m.role, MessageRole::System)) {
            if messages[sys_idx].content.iter().any(|b| matches!(b, ContentBlock::Text { text } if !text.is_empty())) {
                targets.push((ranges[sys_idx].base, false));
            }
        }
        for (mi, bi) in positions {
            let block = &messages[mi].content[bi];
            let (api_idx, is_tool) = if matches!(block, ContentBlock::Text { .. }) {
                (ranges[mi].base, false)
            } else {
                let k =
                    messages[mi].content[..bi].iter().filter(|b| matches!(b, ContentBlock::ToolResult { .. })).count();
                let offset = usize::from(ranges[mi].has_primary);
                (ranges[mi].base + offset + k, true)
            };
            targets.push((api_idx, is_tool));
        }
        let mut seen = std::collections::HashSet::new();
        for (api_idx, is_tool) in targets {
            if !seen.insert(api_idx) {
                continue;
            }
            let msg = &mut api_messages[api_idx];
            let text = if is_tool {
                crate::content::tool_result_content_string(&msg["content"])
            } else {
                msg["content"].as_str().unwrap_or("").to_string()
            };
            let mut part = json!({ "type": "text", "text": text });
            part["prompt_cache_breakpoint"] = openai_breakpoint(cache_ttl);
            msg["content"] = json!([part]);
        }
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
    // Always present — explicit mode with zero breakpoints is how `off`
    // actively suppresses the provider's implicit cache.
    body["prompt_cache_options"] = json!({ "mode": crate::llm::cache::OPENAI_CACHE_MODE });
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

    // ---- prompt-cache marker wire tests (0139) ----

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
                continues: false,
                records_calibration: false,
            })
            .collect()
    }
    /// Count `prompt_cache_breakpoint` objects across the wire messages' content parts.
    fn count_openai_markers(body: &serde_json::Value) -> usize {
        let mut n = 0;
        if let Some(msgs) = body.get("messages").and_then(|m| m.as_array()) {
            for m in msgs {
                if let Some(parts) = m.get("content").and_then(|c| c.as_array()) {
                    n += parts.iter().filter(|p| p.get("prompt_cache_breakpoint").is_some()).count();
                }
            }
        }
        n
    }

    #[test]
    fn openai_marker_off_zero_breakpoints_explicit_mode() {
        // The round-2 off invariant: off = ZERO breakpoints (plain-string
        // content, even with a branch point) but `prompt_cache_options:
        // {mode: "explicit"}` ALWAYS present — it actively suppresses the
        // provider's implicit cache. (Anthropic's off stays byte-identical to
        // the pre-marker wire; see the anthropic test.)
        let msgs = vec![
            tmsg(MessageRole::System, None, vec![txt("SYS")]),
            tmsg(MessageRole::User, Some("u1"), vec![txt("first")]),
            tmsg(MessageRole::Assistant, Some("a1"), vec![txt("reply")]),
            tmsg(MessageRole::User, Some("u2"), vec![txt("second")]),
        ];
        let bp = vec![BranchPoint { node_ids: vec!["u1".to_string()], variant_count: 2, depth: 1 }];
        let body = openai_body("m", &msgs, &two_tools(), true, CacheTtl::Off, &bp).unwrap();
        let expected = json!({
            "model": "m",
            "max_tokens": 128 * 1024,
            "messages": [
                { "role": "system", "content": "SYS" },
                { "role": "user", "content": "first" },
                { "role": "assistant", "content": "reply" },
                { "role": "user", "content": "second" }
            ],
            "reasoning_effort": null,
            "prompt_cache_options": { "mode": "explicit" },
            "tools": [
                { "type": "function", "function": { "name": "tool0", "description": "desc0", "parameters": { "type": "object" } } },
                { "type": "function", "function": { "name": "tool1", "description": "desc1", "parameters": { "type": "object" } } }
            ]
        });
        assert_eq!(body, expected, "off = zero breakpoints + explicit mode (suppresses the implicit cache)");
        assert_eq!(count_openai_markers(&body), 0, "off = zero breakpoints, even with a branch point");
    }

    #[test]
    fn openai_marker_short_marks_system_and_tail_as_parts() {
        let msgs = vec![
            tmsg(MessageRole::System, None, vec![txt("SYS")]),
            tmsg(MessageRole::User, Some("u1"), vec![txt("first")]),
            tmsg(MessageRole::Assistant, Some("a1"), vec![txt("reply")]),
            tmsg(MessageRole::User, Some("u2"), vec![txt("second")]),
        ];
        let body = openai_body("m", &msgs, &two_tools(), false, CacheTtl::Short, &[]).unwrap();
        let wire = body["messages"].as_array().unwrap();
        assert_eq!(
            wire[0],
            json!({
                "role": "system",
                "content": [{ "type": "text", "text": "SYS", "prompt_cache_breakpoint": { "mode": "explicit", "ttl": "30m" } }]
            }),
            "slot 1: the system message renders in content-parts form (short = explicit 30m)"
        );
        assert_eq!(wire[1]["content"], json!("first"), "unmarked messages keep plain-string content");
        assert_eq!(wire[2]["content"], json!("reply"));
        assert_eq!(
            wire[3],
            json!({
                "role": "user",
                "content": [{ "type": "text", "text": "second", "prompt_cache_breakpoint": { "mode": "explicit", "ttl": "30m" } }]
            }),
            "tail marker on the last message"
        );
        assert_eq!(
            body["prompt_cache_options"],
            json!({ "mode": "explicit" }),
            "explicit mode suppresses the implicit breakpoint; no conv-scope ttl"
        );
        assert_eq!(count_openai_markers(&body), 2);
    }

    #[test]
    fn openai_marker_long_uses_per_breakpoint_ttl_12h() {
        let msgs = vec![
            tmsg(MessageRole::System, None, vec![txt("SYS")]),
            tmsg(MessageRole::User, Some("u1"), vec![txt("first")]),
        ];
        let body = openai_body("m", &msgs, &[], false, CacheTtl::Long, &[]).unwrap();
        let wire = body["messages"].as_array().unwrap();
        assert_eq!(wire[0]["content"][0]["prompt_cache_breakpoint"], json!({ "mode": "explicit", "ttl": "12h" }));
        assert_eq!(wire[1]["content"][0]["prompt_cache_breakpoint"], json!({ "mode": "explicit", "ttl": "12h" }));
        assert_eq!(
            body["prompt_cache_options"],
            json!({ "mode": "explicit" }),
            "top-level options carry no ttl (30m-only — omitted)"
        );
        assert_eq!(count_openai_markers(&body), 2, "system + tail");
    }

    #[test]
    fn openai_marker_tail_walks_back_over_assistant_leaf() {
        let msgs = vec![
            tmsg(MessageRole::System, None, vec![txt("SYS")]),
            tmsg(MessageRole::User, Some("u1"), vec![txt("first")]),
            tmsg(MessageRole::Assistant, Some("a1"), vec![txt("reply")]),
        ];
        let body = openai_body("m", &msgs, &[], false, CacheTtl::Short, &[]).unwrap();
        let wire = body["messages"].as_array().unwrap();
        assert!(wire[2]["content"].as_array().is_none(), "an assistant message can't carry a breakpoint");
        assert_eq!(
            wire[1],
            json!({
                "role": "user",
                "content": [{ "type": "text", "text": "first", "prompt_cache_breakpoint": { "mode": "explicit", "ttl": "30m" } }]
            }),
            "tail walks back to the previous eligible (user) message"
        );
        assert_eq!(count_openai_markers(&body), 2, "system + tail");
    }

    #[test]
    fn openai_marker_tail_on_tool_message() {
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
        let body = openai_body("m", &msgs, &two_tools(), false, CacheTtl::Short, &[]).unwrap();
        let wire = body["messages"].as_array().unwrap();
        assert_eq!(wire.len(), 4, "wire: system, user, assistant(tool_calls), tool");
        assert_eq!(
            wire[3],
            json!({
                "role": "tool",
                "tool_call_id": "tu_1",
                "content": [{ "type": "text", "text": "result", "prompt_cache_breakpoint": { "mode": "explicit", "ttl": "30m" } }]
            }),
            "tail marker on the flattened `tool` api_message, in parts form"
        );
        assert_eq!(count_openai_markers(&body), 2, "system + tool tail");
    }

    #[test]
    fn openai_marker_no_system_no_slot1() {
        let msgs = vec![
            tmsg(MessageRole::User, Some("u1"), vec![txt("first")]),
            tmsg(MessageRole::Assistant, Some("a1"), vec![txt("reply")]),
            tmsg(MessageRole::User, Some("u2"), vec![txt("second")]),
        ];
        let body = openai_body("m", &msgs, &[], false, CacheTtl::Short, &[]).unwrap();
        assert_eq!(count_openai_markers(&body), 1, "no system message → no slot 1; the tail only");
        let wire = body["messages"].as_array().unwrap();
        assert_eq!(wire[2]["content"][0]["prompt_cache_breakpoint"], json!({ "mode": "explicit", "ttl": "30m" }));
    }

    #[test]
    fn openai_marker_branch_point() {
        let msgs = vec![
            tmsg(MessageRole::System, None, vec![txt("SYS")]),
            tmsg(MessageRole::User, Some("u1"), vec![txt("first")]),
            tmsg(MessageRole::Assistant, Some("a1"), vec![txt("reply1")]),
            tmsg(MessageRole::User, Some("u2"), vec![txt("second")]),
        ];
        let bp = vec![BranchPoint { node_ids: vec!["u1".to_string()], variant_count: 2, depth: 1 }];
        let body = openai_body("m", &msgs, &two_tools(), false, CacheTtl::Short, &bp).unwrap();
        assert_eq!(count_openai_markers(&body), 3, "system + branch(u1) + tail(u2)");
        let wire = body["messages"].as_array().unwrap();
        assert_eq!(
            wire[1]["content"][0]["prompt_cache_breakpoint"],
            json!({ "mode": "explicit", "ttl": "30m" }),
            "branch marker on u1"
        );
        assert_eq!(
            wire[3]["content"][0]["prompt_cache_breakpoint"],
            json!({ "mode": "explicit", "ttl": "30m" }),
            "tail on u2"
        );
    }

    #[test]
    fn openai_marker_synthetic_run_end_is_eligible() {
        // Unlike Anthropic (where a synthetic's wire role is `system` — not
        // markable), the OpenAI wire renders a synthetic as `user` — eligible,
        // so the marker stays on the run's last message with no walk-back.
        let msgs = vec![
            tmsg(MessageRole::System, None, vec![txt("SYS")]),
            tmsg(MessageRole::User, Some("u1"), vec![txt("first")]),
            tmsg(MessageRole::Synthetic, Some("n1"), vec![txt("[System notice] x")]),
            tmsg(MessageRole::Assistant, Some("a1"), vec![txt("reply")]),
            tmsg(MessageRole::User, Some("u2"), vec![txt("second")]),
        ];
        let bp = vec![BranchPoint { node_ids: vec!["u1".to_string(), "n1".to_string()], variant_count: 2, depth: 1 }];
        let body = openai_body("m", &msgs, &[], false, CacheTtl::Short, &bp).unwrap();
        let wire = body["messages"].as_array().unwrap();
        assert_eq!(
            wire[2]["content"][0]["prompt_cache_breakpoint"],
            json!({ "mode": "explicit", "ttl": "30m" }),
            "the synthetic (wire user) is eligible"
        );
        assert_eq!(count_openai_markers(&body), 3, "system + branch(n1) + tail(u2)");
    }

    #[test]
    fn openai_marker_joins_multiple_text_blocks() {
        let msgs = vec![
            tmsg(MessageRole::System, None, vec![txt("SYS")]),
            tmsg(MessageRole::User, Some("u1"), vec![txt("a "), txt("b")]),
        ];
        let body = openai_body("m", &msgs, &[], false, CacheTtl::Short, &[]).unwrap();
        let wire = body["messages"].as_array().unwrap();
        assert_eq!(
            wire[1]["content"],
            json!([{ "type": "text", "text": "a b", "prompt_cache_breakpoint": { "mode": "explicit", "ttl": "30m" } }]),
            "the parts form carries the joined text (matching the plain-string rendering)"
        );
    }
}
