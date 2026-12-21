use serde_json::json;

use crate::content::ContentBlock;
use crate::error::AppError;
use crate::llm::{LlmAssistantTurn, Message, MessageRole};
use crate::tools::ToolSpec;

use super::{mock_reasoning_block, tool_result_contents};

pub(crate) async fn apps_gate(
    messages: &[Message],
    tools: &[ToolSpec],
    reasoning: bool,
    first_user: &str,
) -> Result<Option<LlmAssistantTurn>, AppError> {
    if let Some(after) = first_user.split("[MOCK_TOOL_CALLS:").nth(1) {
        let payload = extract_query_payload(after, "[MOCK_TOOL_CALLS:")?;
        if !payload.is_empty() {
            let parsed: serde_json::Value = serde_json::from_str(&payload).map_err(|e| {
                AppError::InternalError(anyhow::anyhow!(
                    "[MOCK_TOOL_CALLS:] payload is not valid JSON: `{payload}` ({e})"
                ))
            })?;
            let calls = parsed.get("calls").and_then(|c| c.as_array()).ok_or_else(|| {
                AppError::InternalError(anyhow::anyhow!(
                    "[MOCK_TOOL_CALLS:] payload must be an object with a `calls` array: `{payload}`"
                ))
            })?;
            let calls: Vec<(String, serde_json::Value)> = calls
                .iter()
                .enumerate()
                .map(|(i, call)| {
                    let name = call.get("tool").and_then(|t| t.as_str());
                    let input = call.get("input").filter(|v| v.is_object());
                    match (name, input) {
                        (Some(name), Some(input)) => Ok((name.to_string(), input.clone())),
                        _ => Err(AppError::InternalError(anyhow::anyhow!(
                            "[MOCK_TOOL_CALLS:] calls[{i}] must be an object with a string `tool` and an object `input`: `{call}`"
                        ))),
                    }
                })
                .collect::<Result<Vec<_>, _>>()?;
            let done = tool_result_contents(messages).len();
            let mut blocks: Vec<ContentBlock> = Vec::new();
            if reasoning {
                blocks.push(mock_reasoning_block());
            }
            if done < calls.len() {
                let (name, input) = &calls[done];
                blocks.push(ContentBlock::ToolUse {
                    id: format!("mock_tu_{}", done + 1),
                    name: name.clone(),
                    input: input.clone(),
                });
                return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
            }
            let echoed = match tool_result_contents(messages).last() {
                Some(c) => c.clone(),
                None => {
                    return Err(AppError::InternalError(anyhow::anyhow!(
                        "mock [MOCK_TOOL_CALLS:]: expected a ToolResult block but found none"
                    )))
                }
            };
            blocks.push(ContentBlock::Text { text: format!("mock tool_calls result: {echoed}") });
            return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
        }
    }

    if tools.iter().any(|t| t.name == "update_progress") {
        if let Some(after) = first_user.split("[MOCK_APP_UPDATE:").nth(1) {
            let uuid = after.split(']').next().unwrap_or_default().trim().to_string();
            if !uuid.is_empty() {
                let (read_rev, write_rev) = messages
                    .iter()
                    .flat_map(|m| m.content.iter())
                    .filter_map(|b| match b {
                        ContentBlock::ToolResult { content, .. } => content.as_str(),
                        _ => None,
                    })
                    .fold((0i64, 0i64), |(read, write), t| {
                        (
                            read.max(parse_marker_field(t, &uuid, "read", "observed").unwrap_or(0)),
                            write.max(parse_marker_field(t, &uuid, "write", "observed").unwrap_or(0)),
                        )
                    });
                let notified_rev = messages
                    .iter()
                    .flat_map(|m| m.content.iter())
                    .filter_map(|b| match b {
                        ContentBlock::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .filter_map(|t| parse_marker_field(t, &uuid, "notice", "notified"))
                    .max()
                    .unwrap_or(0);
                let blocked = messages.iter().flat_map(|m| m.content.iter()).any(|b| match b {
                    ContentBlock::ToolResult { content, .. } => content
                        .as_str()
                        .is_some_and(|s| s.contains(&format!("Application {uuid} changed since you last saw it"))),
                    _ => false,
                });
                if blocked {
                    let mut blocks: Vec<ContentBlock> = Vec::new();
                    if reasoning {
                        blocks.push(mock_reasoning_block());
                    }
                    blocks.push(ContentBlock::Text {
                        text: "mock app update: run ended (write was blocked)".to_string(),
                    });
                    return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
                }
                if read_rev == 0 {
                    let mut blocks: Vec<ContentBlock> = Vec::new();
                    if reasoning {
                        blocks.push(mock_reasoning_block());
                    }
                    blocks.push(ContentBlock::ToolUse {
                        id: "mock_tu_1".to_string(),
                        name: "get_application".to_string(),
                        input: json!({ "id": uuid }),
                    });
                    return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
                }
                let blind = notified_rev > read_rev && !first_user.contains("[MOCK_APP_REFETCH:");
                let fresh_write = notified_rev > 0 && notified_rev <= read_rev && write_rev < read_rev;
                if blind || fresh_write {
                    let mut blocks: Vec<ContentBlock> = Vec::new();
                    if reasoning {
                        blocks.push(mock_reasoning_block());
                    }
                    blocks.push(ContentBlock::ToolUse {
                        id: "mock_tu_1".to_string(),
                        name: "update_progress".to_string(),
                        input: json!({ "application_id": uuid, "activity_log_entry": "mock progress note", "verdict_score": 8 }),
                    });
                    return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
                }
            }
        }
    }

    if let Some(after) = first_user.split("[MOCK_APP_WRITE:").nth(1) {
        let payload = after.split(']').next().unwrap_or_default().trim().to_string();
        if !payload.is_empty() {
            let call: serde_json::Value = serde_json::from_str(&payload).map_err(|e| {
                AppError::InternalError(anyhow::anyhow!(
                    "[MOCK_APP_WRITE:] payload is not valid JSON: `{payload}` ({e})"
                ))
            })?;
            let tool_name = call
                .get("tool")
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    AppError::InternalError(anyhow::anyhow!(
                        "[MOCK_APP_WRITE:] payload is missing a string `tool`: {payload}"
                    ))
                })?
                .to_string();
            if !tools.iter().any(|t| t.name == tool_name) {
                return Err(AppError::InternalError(anyhow::anyhow!(
                    "[MOCK_APP_WRITE:] payload tool `{tool_name}` is not in the offered set"
                )));
            }
            let input = call.get("input").cloned().ok_or_else(|| {
                AppError::InternalError(anyhow::anyhow!("[MOCK_APP_WRITE:] payload is missing `input`: {payload}"))
            })?;
            let uuid = input
                .get("application_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    AppError::InternalError(anyhow::anyhow!(
                        "[MOCK_APP_WRITE:] input is missing a string `application_id`: {input}"
                    ))
                })?
                .to_string();

            let mut observed_any = 0i64;
            for m in messages {
                for b in m.content.iter() {
                    if let ContentBlock::ToolResult { content, .. } = b {
                        for kind in ["read", "write"] {
                            if let Some(v) =
                                parse_marker_field(content.as_str().unwrap_or_default(), &uuid, kind, "observed")
                            {
                                observed_any = observed_any.max(v);
                            }
                        }
                    }
                }
            }
            let notified_rev = messages
                .iter()
                .flat_map(|m| m.content.iter())
                .filter_map(|b| match b {
                    ContentBlock::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .filter_map(|t| parse_marker_field(t, &uuid, "notice", "notified"))
                .max()
                .unwrap_or(0);

            let run_results = run_tool_results(messages);
            let blocked_in_run = run_results
                .iter()
                .any(|(s, _)| s.contains(&format!("Application {uuid} changed since you last saw it")));
            let write_stamp_in_run =
                run_results.iter().any(|(s, _)| marker_lines(std::slice::from_ref(s), &uuid, "write") > 0);
            let read_stamp_in_run =
                run_results.iter().any(|(s, _)| marker_lines(std::slice::from_ref(s), &uuid, "read") > 0);

            let mut blocks: Vec<ContentBlock> = Vec::new();
            if reasoning {
                blocks.push(mock_reasoning_block());
            }
            if run_results.is_empty() {
                if observed_any == 0 || notified_rev > observed_any {
                    blocks.push(ContentBlock::ToolUse {
                        id: "mock_tu_1".to_string(),
                        name: "get_application".to_string(),
                        input: json!({ "id": uuid }),
                    });
                } else {
                    blocks.push(ContentBlock::ToolUse { id: "mock_tu_1".to_string(), name: tool_name.clone(), input });
                }
            } else if blocked_in_run || write_stamp_in_run || run_results.iter().any(|(_, is_error)| *is_error) {
                blocks.push(ContentBlock::Text { text: "mock app write: run ended".to_string() });
            } else if read_stamp_in_run && !write_stamp_in_run {
                blocks.push(ContentBlock::ToolUse { id: "mock_tu_1".to_string(), name: tool_name.clone(), input });
            } else {
                return Err(AppError::InternalError(anyhow::anyhow!(
                    "[MOCK_APP_WRITE:] reached an unexpected run state for {uuid} (run results: {run_results:?})"
                )));
            }
            return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
        }
    }

    if tools.iter().any(|t| t.name == "get_application") {
        if let Some(after) = first_user.split("[MOCK_APP_REFETCH:").nth(1) {
            let uuids: Vec<String> = after
                .split(']')
                .next()
                .unwrap_or_default()
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !uuids.is_empty() {
                let fetch: Vec<&String> = uuids
                    .iter()
                    .filter(|u| {
                        let notified_rev = messages
                            .iter()
                            .flat_map(|m| m.content.iter())
                            .filter_map(|b| match b {
                                ContentBlock::Text { text } => Some(text.as_str()),
                                _ => None,
                            })
                            .filter_map(|t| parse_marker_field(t, u, "notice", "notified"))
                            .max()
                            .unwrap_or(0);
                        let read_rev = messages
                            .iter()
                            .flat_map(|m| m.content.iter())
                            .filter_map(|b| match b {
                                ContentBlock::ToolResult { content, .. } => content.as_str(),
                                _ => None,
                            })
                            .filter_map(|t| parse_marker_field(t, u, "read", "observed"))
                            .max()
                            .unwrap_or(0);
                        notified_rev > read_rev || read_rev == 0
                    })
                    .collect();
                let mut blocks: Vec<ContentBlock> = Vec::new();
                if reasoning {
                    blocks.push(mock_reasoning_block());
                }
                if fetch.is_empty() {
                    blocks.push(ContentBlock::Text { text: "app data is up to date".to_string() });
                } else {
                    for (i, u) in fetch.iter().enumerate() {
                        blocks.push(ContentBlock::ToolUse {
                            id: format!("mock_tu_{}", i + 1),
                            name: "get_application".to_string(),
                            input: json!({ "id": u }),
                        });
                    }
                }
                return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
            }
        }
    }

    if tools.iter().any(|t| t.name == "query_applications") {
        if let Some(after) = first_user.split("[MOCK_APP_QUERY:").nth(1) {
            let payload = extract_query_payload(after, "[MOCK_APP_QUERY:")?;
            if !payload.is_empty() {
                let tool_result_contents: Vec<String> = messages
                    .iter()
                    .flat_map(|m| m.content.iter())
                    .filter_map(|b| match b {
                        ContentBlock::ToolResult { content, .. } => {
                            Some(crate::content::tool_result_content_string(content))
                        }
                        _ => None,
                    })
                    .collect();
                if tool_result_contents.is_empty() {
                    let filters: serde_json::Value = serde_json::from_str(&payload).map_err(|e| {
                        AppError::InternalError(anyhow::anyhow!(
                            "[MOCK_APP_QUERY:] payload is not valid JSON: `{payload}` ({e})"
                        ))
                    })?;
                    let mut blocks: Vec<ContentBlock> = Vec::new();
                    if reasoning {
                        blocks.push(mock_reasoning_block());
                    }
                    blocks.push(ContentBlock::ToolUse {
                        id: "mock_tu_1".to_string(),
                        name: "query_applications".to_string(),
                        input: json!({ "filters": filters }),
                    });
                    return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
                }
                let echoed = match tool_result_contents.last() {
                    Some(c) => c.clone(),
                    None => {
                        return Err(AppError::InternalError(anyhow::anyhow!(
                            "mock [MOCK_APP_QUERY:]: expected a ToolResult block but found none"
                        )))
                    }
                };
                let mut blocks: Vec<ContentBlock> = Vec::new();
                if reasoning {
                    blocks.push(mock_reasoning_block());
                }
                blocks.push(ContentBlock::Text { text: format!("mock app query result: {echoed}") });
                return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
            }
        }

        // Full tool-input scripting for order_by and zero-filter shapes.
        if let Some(after) = first_user.split("[MOCK_APP_QUERY_INPUT:").nth(1) {
            let payload = extract_query_payload(after, "[MOCK_APP_QUERY_INPUT:")?;
            if !payload.is_empty() {
                let tool_results = tool_result_contents(messages);
                let mut blocks: Vec<ContentBlock> = Vec::new();
                if reasoning {
                    blocks.push(mock_reasoning_block());
                }
                if tool_results.is_empty() {
                    let input: serde_json::Value = serde_json::from_str(&payload).map_err(|e| {
                        AppError::InternalError(anyhow::anyhow!(
                            "[MOCK_APP_QUERY_INPUT:] payload is not valid JSON: `{payload}` ({e})"
                        ))
                    })?;
                    blocks.push(ContentBlock::ToolUse {
                        id: "mock_tu_1".to_string(),
                        name: "query_applications".to_string(),
                        input,
                    });
                    return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
                }
                let echoed = match tool_results.last() {
                    Some(c) => c.clone(),
                    None => {
                        return Err(AppError::InternalError(anyhow::anyhow!(
                            "mock [MOCK_APP_QUERY_INPUT:]: expected a ToolResult block but found none"
                        )))
                    }
                };
                blocks.push(ContentBlock::Text { text: format!("mock app query result: {echoed}") });
                return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
            }
        }
    }

    if tools.iter().any(|t| t.name == "import_application") {
        if let Some(after) = first_user.split("[MOCK_APP_IMPORT:").nth(1) {
            let payload = extract_query_payload(after, "[MOCK_APP_IMPORT:")?;
            if !payload.is_empty() {
                let tool_results = tool_result_contents(messages);
                let mut blocks: Vec<ContentBlock> = Vec::new();
                if reasoning {
                    blocks.push(mock_reasoning_block());
                }
                if tool_results.is_empty() {
                    let input: serde_json::Value = serde_json::from_str(&payload).map_err(|e| {
                        AppError::InternalError(anyhow::anyhow!(
                            "[MOCK_APP_IMPORT:] payload is not valid JSON: `{payload}` ({e})"
                        ))
                    })?;
                    blocks.push(ContentBlock::ToolUse {
                        id: "mock_tu_1".to_string(),
                        name: "import_application".to_string(),
                        input,
                    });
                    return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
                }
                let echoed = match tool_results.last() {
                    Some(c) => c.clone(),
                    None => {
                        return Err(AppError::InternalError(anyhow::anyhow!(
                            "mock [MOCK_APP_IMPORT:]: expected a ToolResult block but found none"
                        )))
                    }
                };
                blocks.push(ContentBlock::Text { text: format!("mock app import result: {echoed}") });
                return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
            }
        }
    }

    if tools.iter().any(|t| t.name == "query_sql") {
        if let Some(after) = first_user.split("[MOCK_QUERY_SQL:").nth(1) {
            let payload = after.split(']').next().unwrap_or_default().trim().to_string();
            if !payload.is_empty() {
                let tool_result_contents: Vec<String> = messages
                    .iter()
                    .flat_map(|m| m.content.iter())
                    .filter_map(|b| match b {
                        ContentBlock::ToolResult { content, .. } => {
                            Some(crate::content::tool_result_content_string(content))
                        }
                        _ => None,
                    })
                    .collect();
                if tool_result_contents.is_empty() {
                    let mut blocks: Vec<ContentBlock> = Vec::new();
                    if reasoning {
                        blocks.push(mock_reasoning_block());
                    }
                    blocks.push(ContentBlock::ToolUse {
                        id: "mock_tu_1".to_string(),
                        name: "query_sql".to_string(),
                        input: json!({ "query": payload }),
                    });
                    return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
                }
                let echoed = match tool_result_contents.last() {
                    Some(c) => c.clone(),
                    None => {
                        return Err(AppError::InternalError(anyhow::anyhow!(
                            "mock [MOCK_QUERY_SQL:]: expected a ToolResult block but found none"
                        )))
                    }
                };
                let mut blocks: Vec<ContentBlock> = Vec::new();
                if reasoning {
                    blocks.push(mock_reasoning_block());
                }
                blocks.push(ContentBlock::Text { text: format!("mock query_sql result: {echoed}") });
                return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
            }
        }
    }

    if tools.iter().any(|t| t.name == "create_application") && first_user.contains("[MOCK_APP_CREATE:]") {
        let tool_results = tool_result_contents(messages);
        let mut blocks: Vec<ContentBlock> = Vec::new();
        if reasoning {
            blocks.push(mock_reasoning_block());
        }
        if tool_results.is_empty() {
            blocks.push(ContentBlock::ToolUse {
                id: "mock_tu_1".to_string(),
                name: "create_application".to_string(),
                input: json!({
                    "company_name": "Mock Co",
                    "job_title": "Mock Role",
                    "action_state": "to_apply",
                    "verdict_score": 5.0,
                    "company_score": 5.0,
                    "boilerplate": "medium",
                    "integrity": "mixed",
                    "energy_draw": "medium",
                    "normalized_role": "mock role",
                    "seniority": "general",
                    "work_arrangement": "remote",
                    "employment_type": "full_time",
                    "location": "Mock City",
                    "job_description_text": "Mock JD text",
                    "discovery_source": "other"
                }),
            });
        } else {
            blocks.push(ContentBlock::Text { text: "mock app create: run ended".to_string() });
        }
        return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
    }

    if tools.iter().any(|t| t.name == "get_application") && tools.iter().any(|t| t.name == "update_progress") {
        if let Some(after) = first_user.split("[MOCK_APP_TOUCH:").nth(1) {
            let uuid = after.split(']').next().unwrap_or_default().trim().to_string();
            if !uuid.is_empty() {
                let tool_results = tool_result_contents(messages);
                let mut blocks: Vec<ContentBlock> = Vec::new();
                if reasoning {
                    blocks.push(mock_reasoning_block());
                }
                if at_turn_start(messages) {
                    blocks.push(ContentBlock::ToolUse {
                        id: "mock_tu_1".to_string(),
                        name: "get_application".to_string(),
                        input: json!({ "id": uuid }),
                    });
                } else if marker_lines(&tool_results, &uuid, "read") > 0
                    && marker_lines(&tool_results, &uuid, "write") == 0
                {
                    blocks.push(ContentBlock::ToolUse {
                        id: "mock_tu_2".to_string(),
                        name: "update_progress".to_string(),
                        input: json!({ "application_id": uuid, "activity_log_entry": "mock touch note", "verdict_score": 8 }),
                    });
                } else {
                    blocks.push(ContentBlock::Text { text: "mock app touch: run ended".to_string() });
                }
                return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
            }
        }
    }

    if tools.iter().any(|t| t.name == "get_application") {
        if let Some(after) = first_user.split("[MOCK_APP_TAKE:").nth(1) {
            let uuid = after.split(']').next().unwrap_or_default().trim().to_string();
            if !uuid.is_empty() {
                let tool_results = tool_result_contents(messages);
                let mut blocks: Vec<ContentBlock> = Vec::new();
                if reasoning {
                    blocks.push(mock_reasoning_block());
                }
                if at_turn_start(messages) {
                    blocks.push(ContentBlock::ToolUse {
                        id: "mock_tu_1".to_string(),
                        name: "get_application".to_string(),
                        input: json!({ "id": uuid, "take_ownership": true }),
                    });
                } else if marker_lines(&tool_results, &uuid, "write") == 1
                    && tools.iter().any(|t| t.name == "update_progress")
                {
                    blocks.push(ContentBlock::ToolUse {
                        id: "mock_tu_2".to_string(),
                        name: "update_progress".to_string(),
                        input: json!({ "application_id": uuid, "activity_log_entry": "mock take note", "verdict_score": 8 }),
                    });
                } else {
                    blocks.push(ContentBlock::Text { text: "mock app take: run ended".to_string() });
                }
                return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
            }
        }
    }

    if tools.iter().any(|t| t.name == "get_application") {
        if let Some(after) = first_user.split("[MOCK_APP_RETAKE:").nth(1) {
            let uuid = after.split(']').next().unwrap_or_default().trim().to_string();
            if !uuid.is_empty() {
                let mut blocks: Vec<ContentBlock> = Vec::new();
                if reasoning {
                    blocks.push(mock_reasoning_block());
                }
                if at_turn_start(messages) {
                    blocks.push(ContentBlock::ToolUse {
                        id: "mock_tu_1".to_string(),
                        name: "get_application".to_string(),
                        input: json!({ "id": uuid, "take_ownership": true }),
                    });
                } else {
                    blocks.push(ContentBlock::Text { text: "mock app retake: run ended".to_string() });
                }
                return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
            }
        }
    }

    if tools.iter().any(|t| t.name == "query_applications") && first_user.contains("[MOCK_APP_QUERY_LINKED:]") {
        let tool_results = tool_result_contents(messages);
        let mut blocks: Vec<ContentBlock> = Vec::new();
        if reasoning {
            blocks.push(mock_reasoning_block());
        }
        if tool_results.is_empty() {
            blocks.push(ContentBlock::ToolUse {
                id: "mock_tu_1".to_string(),
                name: "query_applications".to_string(),
                input: json!({ "filters": {}, "linked_only": true }),
            });
        } else {
            let echoed = match tool_results.last() {
                Some(c) => c.clone(),
                None => {
                    return Err(AppError::InternalError(anyhow::anyhow!(
                        "mock [MOCK_APP_QUERY_LINKED:]: expected a ToolResult block but found none"
                    )))
                }
            };
            blocks.push(ContentBlock::Text { text: format!("mock app query result: {echoed}") });
        }
        return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
    }

    Ok(None)
}

/// Extracts a `[MOCK_*:]` payload; `{`-payloads scan to the balanced closing brace so
/// array-valued filter values survive instead of being cut at the first `]`.
pub(super) fn extract_query_payload(text: &str, stem: &str) -> Result<String, AppError> {
    let trimmed = text.trim_start();
    if !trimmed.starts_with('{') {
        return Ok(trimmed.split(']').next().unwrap_or_default().trim().to_string());
    }
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (idx, c) in trimmed.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' | '[' => depth += 1,
            '}' | ']' => {
                if depth == 0 {
                    return Err(AppError::InternalError(anyhow::anyhow!(
                        "{stem} payload has an unbalanced closing bracket: `{trimmed}`"
                    )));
                }
                depth -= 1;
                if depth == 0 {
                    return Ok(trimmed[..=idx].to_string());
                }
            }
            _ => {}
        }
    }
    Err(AppError::InternalError(anyhow::anyhow!("{stem} payload object is never closed: `{trimmed}`")))
}

fn parse_marker_field(fragment: &str, uuid: &str, kind: &str, field: &str) -> Option<i64> {
    let prefix = format!("@@jd-app {uuid} {kind} ");
    let field_marker = format!("{field}:");
    for line in fragment.lines() {
        let rest = match line.strip_prefix(&prefix) {
            Some(rest) => rest,
            None => continue,
        };
        let idx = rest.find(&field_marker)?;
        let token: String = rest[idx + field_marker.len()..].chars().take_while(|c| !c.is_whitespace()).collect();
        return token.parse::<i64>().ok();
    }
    None
}

fn at_turn_start(messages: &[Message]) -> bool {
    let i = messages.iter().rposition(|m| {
        matches!(m.role, MessageRole::User) && m.content.iter().any(|b| matches!(b, ContentBlock::Text { .. }))
    });
    match i {
        Some(i) => {
            !messages.iter().skip(i + 1).any(|m| m.content.iter().any(|b| matches!(b, ContentBlock::ToolResult { .. })))
        }
        None => false,
    }
}

fn run_tool_results(messages: &[Message]) -> Vec<(String, bool)> {
    let start = messages.iter().rposition(|m| {
        matches!(m.role, MessageRole::User) && m.content.iter().any(|b| matches!(b, ContentBlock::Text { .. }))
    });
    match start {
        Some(i) => messages
            .iter()
            .skip(i + 1)
            .flat_map(|m| m.content.iter())
            .filter_map(|b| match b {
                ContentBlock::ToolResult { content, is_error, .. } => {
                    Some((content.as_str().unwrap_or_default().to_string(), *is_error))
                }
                _ => None,
            })
            .collect(),
        None => Vec::new(),
    }
}

fn marker_lines(fragments: &[String], uuid: &str, kind: &str) -> usize {
    let prefix = format!("@@jd-app {uuid} {kind} ");
    fragments.iter().flat_map(|f| f.lines()).filter(|line| line.starts_with(prefix.as_str())).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_marker_field_extracts_notified_from_notice_line() {
        let line = "@@jd-app 11111111-2222-3333-4444-555555555555 notice observed:1 notified:2";
        assert_eq!(
            parse_marker_field(line, "11111111-2222-3333-4444-555555555555", "notice", "notified"),
            Some(2),
            "the notified value of a matching notice line must be extracted"
        );
    }

    #[test]
    fn parse_marker_field_extracts_observed_from_read_line() {
        let line = "@@jd-app u1 read observed:3";
        assert_eq!(
            parse_marker_field(line, "u1", "read", "observed"),
            Some(3),
            "the observed value of a matching read line must be extracted"
        );
    }

    #[test]
    fn parse_marker_field_ignores_other_uuids() {
        let line = "@@jd-app other-uuid read observed:7";
        assert_eq!(
            parse_marker_field(line, "u1", "read", "observed"),
            None,
            "a line with a different uuid must not satisfy the query"
        );
    }

    #[test]
    fn parse_marker_field_none_when_field_absent() {
        let line = "@@jd-app u1 read observed:4";
        assert_eq!(
            parse_marker_field(line, "u1", "read", "notified"),
            None,
            "a field absent from the matching line must be None, not a default"
        );
    }
}
