use serde_json::json;

use crate::content::ContentBlock;
use crate::error::AppError;
use crate::handlers::tangent::{round_limit_eval_question, round_limit_eval_template};
use crate::tools::ToolSpec;

use super::anthropic::{anthropic_body, parse_anthropic_response};
use super::{LlmAssistantTurn, Message, MessageRole};

mod apps;

const MOCK_NATIVE_DEFAULT_QUERY: &str = "SELECT 1 AS one FROM applications LIMIT 0";

// The round budget the TOOL_LOOP stem's eval question quotes. Mirrors the
// function-local MAX_ROUNDS in tool_loop.rs / advance.rs, which is not
// importable; the question text itself is resolved from the same template the
// backend loaded at startup (.config/tangents/round-limit-eval.txt, via
// crate::handlers::tangent) so only this limit is duplicated.
const MOCK_TOOL_LOOP_MAX_ROUNDS: usize = 10;

/// The canonical set of `[MOCK_*]` stems the mock recognizes — every stem
/// `mock.rs` and `mock/apps.rs` act on, plus `FORCE_STALENESS`, which
/// `src/staleness.rs::parse_force_staleness` reads (gated on the Mock provider)
/// but this file does not act on.
///
/// MAINTENANCE COUPLING: adding a new `[MOCK_*]` builder to
/// `backend/tests/testkit/mock.rs` requires adding its stem here (as the bare
/// stem, e.g. `NEW_STEM`), or the marker it emits will be rejected as
/// unrecognized.
const RECOGNIZED_MOCK_STEMS: &[&str] = &[
    // mock.rs
    "REASONING",
    "TRUNC",
    "TRUNC_LEN",
    "ERROR",
    "HANG",
    "ECHO_SYSTEM",
    "FETCH_EXTRACT",
    "FETCH_EXTRACT_FENCED",
    "ANTHROPIC",
    "SHAPE",
    "NATIVE_TOOL",
    "NATIVE_TOOL_MIXED",
    "TOOL_LOOP",
    "HALLUCINATED_TOOL",
    "CONTINUATION",
    "ASK_CALIBRATION",
    "DISCUSS_IMPORT",
    "MULTI_CALIBRATION",
    "GET_QUESTION",
    "QUERY_QUESTIONS",
    "QUERY_QUESTIONS_DEEP",
    "STALE",
    "MIXED",
    "TOOL_EMPTY",
    "TOOL_UNKNOWN",
    "TOOLS",
    "REDACTED",
    // mock/apps.rs
    "APP_UPDATE",
    "APP_WRITE",
    "APP_REFETCH",
    "APP_QUERY",
    "APP_QUERY_INPUT",
    "APP_IMPORT",
    "QUERY_SQL",
    "APP_CREATE",
    "APP_TOUCH",
    "APP_TAKE",
    "APP_RETAKE",
    "APP_QUERY_LINKED",
    "TOOL_CALLS",
    // src/staleness.rs (recognized, not acted on by this file)
    "FORCE_STALENESS",
];

/// Reject any `[MOCK_*]` token in `text` whose stem is not in
/// `RECOGNIZED_MOCK_STEMS`. The stem is the part after `[MOCK_` up to the first
/// `:` or `]` (whichever comes first) — so a payload containing `]` (e.g.
/// `[MOCK_APP_QUERY:{"a":["x"]}]`) does not confuse the stem.
///
/// An unrecognized stem is a LOUD failure, never a silent ignore: a silent
/// ignore is how the historical `[MOCK_FORCE_STALNESS:…]` typo (STALNESS,
/// missing the E) slipped through and produced a quiet provisional shape
/// instead of a staleness notice.
fn validate_mock_markers(text: &str) -> Result<(), AppError> {
    let mut rest = text;
    while let Some(rel) = rest.find("[MOCK_") {
        let after = &rest[rel + "[MOCK_".len()..];
        let stem_end =
            after.char_indices().find(|(_, c)| matches!(c, ':' | ']')).map(|(i, _)| i).unwrap_or(after.len());
        let stem = &after[..stem_end];
        if !RECOGNIZED_MOCK_STEMS.contains(&stem) {
            let close = after.find(']').map(|i| i + 1).unwrap_or(after.len());
            let token = &rest[rel..rel + "[MOCK_".len() + close];
            return Err(AppError::InternalError(anyhow::anyhow!(
                "mock [MOCK_*]: unrecognized marker `{token}` (stem `{stem}` is not in RECOGNIZED_MOCK_STEMS) — input: `{text}`; if this is a legitimate marker, add its stem to RECOGNIZED_MOCK_STEMS (backend/src/llm/mock.rs) and a builder to backend/tests/testkit/mock.rs"
            )));
        }
        rest = after;
    }
    Ok(())
}

pub(crate) async fn mock_call(
    model: &str,
    messages: &[Message],
    tools: &[ToolSpec],
    generate_reasoning: bool,
    max_completion_tokens: u64,
    thinking_budget_tokens: u64,
) -> Result<LlmAssistantTurn, AppError> {
    let first_user =
        messages.iter().find(|m| matches!(m.role, MessageRole::User)).map(|m| m.text()).unwrap_or_default();
    // `[MOCK_ERROR]` and `[MOCK_ECHO_SYSTEM]` are also honored in the System
    // message; `[MOCK_HANG]` is deliberately not extended.
    let system_text =
        messages.iter().find(|m| matches!(m.role, MessageRole::System)).map(|m| m.text()).unwrap_or_default();
    // Any `[MOCK_*]` token the mock sees must be a recognized stem — an
    // unrecognized one is a loud failure (see validate_mock_markers). Every
    // User message is scanned because the mock reads ALL user text (the
    // `[MOCK_SHAPE]` seam scans every User message, and the anthropic endpoint
    // joins every user text), and the System message because `[MOCK_ERROR]` /
    // `[MOCK_ECHO_SYSTEM]` are honored there. Assistant and Synthetic messages
    // are never scanned (they carry the mock's own echoes, not input).
    for m in messages {
        if matches!(m.role, MessageRole::User | MessageRole::System) {
            validate_mock_markers(&m.text())?;
        }
    }
    let reasoning = first_user.contains("[MOCK_REASONING]");

    if let Some(after) = first_user.split("[MOCK_TRUNC:").nth(1) {
        let n: usize = after.split(']').next().unwrap_or_default().trim().parse().unwrap_or(0);
        let notices = messages
            .iter()
            .filter(|m| matches!(m.role, MessageRole::Synthetic))
            .filter(|m| m.text().contains(crate::content::TRUNCATION_NOTICE_BODY))
            .count();
        let mut blocks: Vec<ContentBlock> = Vec::new();
        if reasoning {
            blocks.push(mock_reasoning_block());
        }
        if notices < n {
            blocks.push(ContentBlock::Text {
                text: format!("mock truncated turn {notices} (partial — the token limit ended it mid-thought)"),
            });
            return Ok(LlmAssistantTurn { blocks, stop_reason: Some("max_tokens".to_string()) });
        }
        blocks.push(ContentBlock::Text { text: format!("mock truncation completed after {n} truncated turn(s)") });
        return Ok(LlmAssistantTurn { blocks, stop_reason: Some("end_turn".to_string()) });
    }

    if let Some(after) = first_user.split("[MOCK_TRUNC_LEN:").nth(1) {
        let n: usize = after.split(']').next().unwrap_or_default().trim().parse().unwrap_or(0);
        let notices = messages
            .iter()
            .filter(|m| matches!(m.role, MessageRole::Synthetic))
            .filter(|m| m.text().contains(crate::content::TRUNCATION_NOTICE_BODY))
            .count();
        let mut blocks: Vec<ContentBlock> = Vec::new();
        if reasoning {
            blocks.push(mock_reasoning_block());
        }
        if notices < n {
            blocks.push(ContentBlock::Text {
                text: format!("mock truncated turn {notices} (partial — the token limit ended it mid-thought)"),
            });
            return Ok(LlmAssistantTurn { blocks, stop_reason: Some("length".to_string()) });
        }
        blocks.push(ContentBlock::Text { text: format!("mock truncation completed after {n} truncated turn(s)") });
        return Ok(LlmAssistantTurn { blocks, stop_reason: Some("end_turn".to_string()) });
    }

    if first_user.contains("[MOCK_ERROR]") || system_text.contains("[MOCK_ERROR]") {
        return Err(AppError::BadGateway(
            "mock provider error ([MOCK_ERROR] seam): the provider rejected the request".to_string(),
        ));
    }

    if first_user.contains("[MOCK_HANG]") {
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    }

    if first_user.contains("[MOCK_ECHO_SYSTEM]") || system_text.contains("[MOCK_ECHO_SYSTEM]") {
        if system_text.is_empty() {
            return Err(AppError::InternalError(anyhow::anyhow!(
                "mock [MOCK_ECHO_SYSTEM]: no System message in the LLM input"
            )));
        }
        let blocks = vec![ContentBlock::Text { text: system_text }];
        return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
    }

    if let Some(after) = first_user.split("[MOCK_FETCH_EXTRACT_FENCED:").nth(1) {
        let payload = apps::extract_query_payload(after, "FETCH_EXTRACT_FENCED")?;
        let echo = format!("mock fetch extract: {payload} | system: {system_text} | user: {first_user}");
        return Ok(LlmAssistantTurn::with_derived_stop_reason(vec![ContentBlock::Text {
            text: format!("```json\n{echo}\n```"),
        }]));
    }

    if let Some(after) = first_user.split("[MOCK_FETCH_EXTRACT:").nth(1) {
        let payload = apps::extract_query_payload(after, "FETCH_EXTRACT")?;
        return Ok(LlmAssistantTurn::with_derived_stop_reason(vec![ContentBlock::Text {
            text: format!("mock fetch extract: {payload} | system: {system_text} | user: {first_user}"),
        }]));
    }

    if first_user.contains("[MOCK_ANTHROPIC]") {
        // The mock's echo is a diagnostic log of the Anthropic wire shape —
        // it deliberately stays marker-free (Off) so the log is byte-identical
        // to the pre-marker wire (see plan 0139 Divergences).
        let body = anthropic_body(
            model,
            messages,
            tools,
            generate_reasoning,
            max_completion_tokens,
            thinking_budget_tokens,
            crate::llm::cache::CacheTtl::Off,
            &[],
        );
        let resp = mock_anthropic_endpoint(&body)?;
        return parse_anthropic_response(&resp);
    }

    let shape_marker = messages.iter().any(|m| {
        matches!(m.role, MessageRole::User)
            && m.content.iter().any(|b| match b {
                ContentBlock::Text { text } => text.contains("[MOCK_SHAPE]"),
                _ => false,
            })
    });
    if shape_marker {
        let tokens: Vec<String> = messages
            .iter()
            .map(|m| {
                let has_tool_use = m.content.iter().any(|b| matches!(b, ContentBlock::ToolUse { .. }));
                let has_tool_result = m.content.iter().any(|b| matches!(b, ContentBlock::ToolResult { .. }));
                let derived = if matches!(m.role, MessageRole::System) {
                    "S"
                } else if has_tool_use {
                    "C"
                } else if has_tool_result {
                    "R"
                } else {
                    match m.role {
                        MessageRole::Assistant => "A",
                        MessageRole::User => "U",
                        MessageRole::Synthetic => "N",
                        MessageRole::System => "S",
                    }
                };
                let kinds: Vec<&str> = m
                    .content
                    .iter()
                    .map(|b| match b {
                        ContentBlock::Text { .. } => "t",
                        ContentBlock::Reasoning { .. } => "r",
                        ContentBlock::ToolUse { .. } => "tu",
                        ContentBlock::ToolResult { is_error, .. } => {
                            if *is_error {
                                "tr!"
                            } else {
                                "tr"
                            }
                        }
                    })
                    .collect();
                format!("{derived}:{}", kinds.join("+"))
            })
            .collect();
        let blocks = vec![ContentBlock::Text { text: format!("shape: {}", tokens.join(" ")) }];
        return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
    }

    let native_query = match first_user.split("[MOCK_NATIVE_TOOL:").nth(1) {
        Some(after) => {
            let payload = after.split(']').next().unwrap_or_default().trim();
            if payload.is_empty() {
                MOCK_NATIVE_DEFAULT_QUERY.to_string()
            } else {
                payload.to_string()
            }
        }
        None => MOCK_NATIVE_DEFAULT_QUERY.to_string(),
    };
    let native = first_user.contains("[MOCK_NATIVE_TOOL]") || first_user.contains("[MOCK_NATIVE_TOOL:");
    let mixed = first_user.contains("[MOCK_NATIVE_TOOL_MIXED]");
    if !tools.is_empty() && (native || mixed) {
        let tool_result_contents: Vec<String> = messages
            .iter()
            .flat_map(|m| m.content.iter())
            .filter_map(|b| match b {
                ContentBlock::ToolResult { content, .. } => Some(crate::content::tool_result_content_string(content)),
                _ => None,
            })
            .collect();
        let done = tool_result_contents.len();
        if done == 0 {
            let mut blocks: Vec<ContentBlock> = Vec::new();
            if reasoning {
                blocks.push(mock_reasoning_block());
            }
            if mixed {
                blocks.push(ContentBlock::Text { text: String::new() });
            }
            blocks.push(ContentBlock::ToolUse {
                id: "mock_tu_1".to_string(),
                name: tools[0].name.clone(),
                input: json!({ "query": native_query }),
            });
            return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
        }
        let echoed = match tool_result_contents.last() {
            Some(c) => c.clone(),
            None => {
                return Err(AppError::InternalError(anyhow::anyhow!(
                    "mock native-tool branch: expected a ToolResult block but found none"
                )))
            }
        };
        let mut blocks: Vec<ContentBlock> = Vec::new();
        if reasoning {
            blocks.push(mock_reasoning_block());
        }
        blocks.push(ContentBlock::Text { text: format!("poc final: {echoed}") });
        return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
    }

    if let Some((k, eval_answer)) = parse_tool_loop_stem(&first_user) {
        let last_user_text =
            messages.iter().rev().find(|m| matches!(m.role, MessageRole::User)).map(|m| m.text()).unwrap_or_default();
        if last_user_text == round_limit_eval_question(round_limit_eval_template(), MOCK_TOOL_LOOP_MAX_ROUNDS) {
            return Ok(LlmAssistantTurn::with_derived_stop_reason(vec![ContentBlock::Text { text: eval_answer }]));
        }
        let done = tool_result_contents(messages).len();
        if !tools.is_empty() && done < k {
            return Ok(LlmAssistantTurn::with_derived_stop_reason(vec![ContentBlock::ToolUse {
                id: format!("mock_tu_{}", done + 1),
                name: tools[0].name.clone(),
                input: json!({ "query": MOCK_NATIVE_DEFAULT_QUERY }),
            }]));
        }
        return Ok(LlmAssistantTurn::with_derived_stop_reason(vec![ContentBlock::Text {
            text: format!("tool loop final: {done} tool results on the wire"),
        }]));
    }

    if !tools.is_empty() && first_user.contains("[MOCK_HALLUCINATED_TOOL]") {
        let has_tool_result =
            messages.iter().any(|m| m.content.iter().any(|b| matches!(b, ContentBlock::ToolResult { .. })));
        if !has_tool_result {
            let mut blocks: Vec<ContentBlock> = Vec::new();
            if reasoning {
                blocks.push(mock_reasoning_block());
            }
            blocks.push(ContentBlock::ToolUse {
                id: "mock_tu_1".to_string(),
                name: "poc_echo".to_string(),
                input: json!({ "code": "XXXX" }),
            });
            return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
        }
        let mut blocks: Vec<ContentBlock> = Vec::new();
        if reasoning {
            blocks.push(mock_reasoning_block());
        }
        blocks.push(ContentBlock::Text { text: "mock hallucinated tool: run ended (no correction)".to_string() });
        return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
    }

    let cont = first_user.contains("[MOCK_CONTINUATION]") || first_user.contains("[MOCK_CONTINUATION:");
    if tools.iter().any(|t| t.name == "ask_calibration") && cont {
        let depth: usize = match first_user.split("[MOCK_CONTINUATION:").nth(1) {
            Some(after) => after.split(']').next().unwrap_or_default().trim().parse().unwrap_or(1),
            None => 1,
        };
        let tool_result_contents: Vec<String> = messages
            .iter()
            .flat_map(|m| m.content.iter())
            .filter_map(|b| match b {
                ContentBlock::ToolResult { content, .. } => Some(crate::content::tool_result_content_string(content)),
                _ => None,
            })
            .collect();
        let done = tool_result_contents.len();
        if done < depth {
            let mut blocks: Vec<ContentBlock> = Vec::new();
            if reasoning {
                blocks.push(mock_reasoning_block());
            }
            blocks.push(ContentBlock::ToolUse {
                id: format!("mock_tu_{}", done + 1),
                name: "ask_calibration".to_string(),
                input: json!({
                    "question": format!("mock continuation question (pause {}/{} of the run)", done + 1, depth),
                    "choices": ["Choice A", "Choice B"],
                }),
            });
            return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
        }
        let echoed = match tool_result_contents.last() {
            Some(c) => c.clone(),
            None => {
                return Err(AppError::InternalError(anyhow::anyhow!(
                    "mock [MOCK_CONTINUATION]: expected a ToolResult block (the answer) but found none"
                )))
            }
        };
        let mut blocks: Vec<ContentBlock> = Vec::new();
        if reasoning {
            blocks.push(mock_reasoning_block());
        }
        blocks.push(ContentBlock::Text { text: format!("mock continuation completed: {echoed}") });
        return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
    }

    // `[MOCK_ASK_CALIBRATION[: <depth>]]`: functionally identical to
    // `[MOCK_CONTINUATION]` — the distinct marker text exists for test
    // disambiguation. Marker-driven seam: silent unless the marker and the
    // production tool are both present; pauses (a tool_use) until `depth`
    // answers are in the input, then a terminal echo.
    let ask_cal = first_user.contains("[MOCK_ASK_CALIBRATION]") || first_user.contains("[MOCK_ASK_CALIBRATION:");
    if tools.iter().any(|t| t.name == "ask_calibration") && ask_cal {
        let depth: usize = match first_user.split("[MOCK_ASK_CALIBRATION:").nth(1) {
            Some(after) => after.split(']').next().unwrap_or_default().trim().parse().unwrap_or(1),
            None => 1,
        };
        let tool_result_contents: Vec<String> = messages
            .iter()
            .flat_map(|m| m.content.iter())
            .filter_map(|b| match b {
                ContentBlock::ToolResult { content, .. } => Some(crate::content::tool_result_content_string(content)),
                _ => None,
            })
            .collect();
        let done = tool_result_contents.len();
        if done < depth {
            let mut blocks: Vec<ContentBlock> = Vec::new();
            if reasoning {
                blocks.push(mock_reasoning_block());
            }
            blocks.push(ContentBlock::ToolUse {
                id: format!("mock_tu_{}", done + 1),
                name: "ask_calibration".to_string(),
                input: json!({
                    "question": format!("mock calibration question (pause {}/{} of the run)", done + 1, depth),
                    "choices": ["Choice A", "Choice B"],
                }),
            });
            return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
        }
        let echoed = match tool_result_contents.last() {
            Some(c) => c.clone(),
            None => {
                return Err(AppError::InternalError(anyhow::anyhow!(
                    "mock [MOCK_ASK_CALIBRATION]: expected a ToolResult block (the answer) but found none"
                )))
            }
        };
        let mut blocks: Vec<ContentBlock> = Vec::new();
        if reasoning {
            blocks.push(mock_reasoning_block());
        }
        blocks.push(ContentBlock::Text { text: format!("mock ask_calibration completed: {echoed}") });
        return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
    }

    let discuss_import = first_user.contains("[MOCK_DISCUSS_IMPORT]") || first_user.contains("[MOCK_DISCUSS_IMPORT:");
    if tools.iter().any(|t| t.name == "discuss_import") && discuss_import {
        let depth: usize = match first_user.split("[MOCK_DISCUSS_IMPORT:").nth(1) {
            Some(after) => after.split(']').next().unwrap_or_default().trim().parse().unwrap_or(1),
            None => 1,
        };
        let tool_result_contents: Vec<String> = messages
            .iter()
            .flat_map(|m| m.content.iter())
            .filter_map(|b| match b {
                ContentBlock::ToolResult { content, .. } => Some(crate::content::tool_result_content_string(content)),
                _ => None,
            })
            .collect();
        let done = tool_result_contents.len();
        if done < depth {
            let mut blocks: Vec<ContentBlock> = Vec::new();
            if reasoning {
                blocks.push(mock_reasoning_block());
            }
            blocks.push(ContentBlock::ToolUse {
                id: format!("mock_tu_{}", done + 1),
                name: "discuss_import".to_string(),
                input: json!({
                    "question": format!("mock discuss_import question (pause {}/{} of the run)", done + 1, depth),
                    "choices": ["Choice A", "Choice B"],
                }),
            });
            return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
        }
        let echoed = match tool_result_contents.last() {
            Some(c) => c.clone(),
            None => {
                return Err(AppError::InternalError(anyhow::anyhow!(
                    "mock [MOCK_DISCUSS_IMPORT]: expected a ToolResult block (the answer) but found none"
                )))
            }
        };
        let mut blocks: Vec<ContentBlock> = Vec::new();
        if reasoning {
            blocks.push(mock_reasoning_block());
        }
        blocks.push(ContentBlock::Text { text: format!("mock discuss_import completed: {echoed}") });
        return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
    }

    let multi_cal = first_user.contains("[MOCK_MULTI_CALIBRATION:");
    if tools.iter().any(|t| t.name == "ask_calibration") && multi_cal {
        let n: usize = match first_user.split("[MOCK_MULTI_CALIBRATION:").nth(1) {
            Some(after) => after.split(']').next().unwrap_or_default().trim().parse().unwrap_or(1),
            None => 1,
        };
        let tool_result_contents: Vec<String> = messages
            .iter()
            .flat_map(|m| m.content.iter())
            .filter_map(|b| match b {
                ContentBlock::ToolResult { content, .. } => Some(crate::content::tool_result_content_string(content)),
                _ => None,
            })
            .collect();
        let done = tool_result_contents.len();
        if done < n {
            let mut blocks: Vec<ContentBlock> = Vec::new();
            if reasoning {
                blocks.push(mock_reasoning_block());
            }
            for i in 1..=n {
                blocks.push(ContentBlock::ToolUse {
                    id: format!("mock_tu_{i}"),
                    name: "ask_calibration".to_string(),
                    input: json!({
                        "question": format!("mock multi calibration question {i}/{n}"),
                        "choices": ["Choice A", "Choice B"],
                    }),
                });
            }
            return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
        }
        if tool_result_contents.is_empty() {
            return Err(AppError::InternalError(anyhow::anyhow!(
                "mock [MOCK_MULTI_CALIBRATION:]: expected ToolResult blocks (the answers) but found none"
            )));
        }
        let mut blocks: Vec<ContentBlock> = Vec::new();
        if reasoning {
            blocks.push(mock_reasoning_block());
        }
        blocks.push(ContentBlock::Text {
            text: format!("mock multi ask_calibration completed: {}", tool_result_contents.join(" | ")),
        });
        return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
    }

    if first_user.contains("[MOCK_GET_QUESTION:") && tools.iter().any(|t| t.name == "get_question") {
        let q_id = first_user
            .split("[MOCK_GET_QUESTION:")
            .nth(1)
            .map(|after| after.split(']').next().unwrap_or_default().trim().to_string())
            .unwrap_or_default();
        if q_id.is_empty() {
            return Err(AppError::InternalError(anyhow::anyhow!(
                "mock [MOCK_GET_QUESTION:]: malformed marker — expected `[MOCK_GET_QUESTION: <uuid>]`, got `{first_user}`"
            )));
        }
        let done = tool_result_contents(messages).len();
        let mut blocks: Vec<ContentBlock> = Vec::new();
        if reasoning {
            blocks.push(mock_reasoning_block());
        }
        if done == 0 {
            blocks.push(ContentBlock::ToolUse {
                id: "mock_tu_1".to_string(),
                name: "get_question".to_string(),
                input: json!({ "id": q_id }),
            });
        } else {
            let echoed = match tool_result_contents(messages).last() {
                Some(c) => c.clone(),
                None => {
                    return Err(AppError::InternalError(anyhow::anyhow!(
                        "mock [MOCK_GET_QUESTION:]: expected a ToolResult block but found none"
                    )))
                }
            };
            blocks.push(ContentBlock::Text { text: format!("mock get_question completed: {echoed}") });
        }
        return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
    }

    if first_user.contains("[MOCK_QUERY_QUESTIONS") && tools.iter().any(|t| t.name == "query_questions") {
        let payload = first_user
            .split("[MOCK_QUERY_QUESTIONS")
            .nth(1)
            .map(|after| after.split(']').next().unwrap_or_default().trim().to_string())
            .unwrap_or_default();
        let search_deep = payload.starts_with("_DEEP");
        let query = payload
            .strip_prefix("_DEEP")
            .unwrap_or(payload.as_str())
            .trim()
            .strip_prefix(':')
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .map(str::to_string);
        let done = tool_result_contents(messages).len();
        let mut blocks: Vec<ContentBlock> = Vec::new();
        if reasoning {
            blocks.push(mock_reasoning_block());
        }
        if done == 0 {
            let input = if search_deep {
                match &query {
                    Some(q) => json!({ "search_deep": true, "query": q }),
                    None => json!({ "search_deep": true }),
                }
            } else {
                match &query {
                    Some(q) => json!({ "query": q }),
                    None => json!({}),
                }
            };
            blocks.push(ContentBlock::ToolUse {
                id: "mock_tu_1".to_string(),
                name: "query_questions".to_string(),
                input,
            });
        } else {
            let echoed = match tool_result_contents(messages).last() {
                Some(c) => c.clone(),
                None => {
                    return Err(AppError::InternalError(anyhow::anyhow!(
                        "mock [MOCK_QUERY_QUESTIONS]: expected a ToolResult block but found none"
                    )))
                }
            };
            blocks.push(ContentBlock::Text { text: format!("mock query_questions completed: {echoed}") });
        }
        return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
    }

    if first_user.contains("[MOCK_STALE:")
        && tools.iter().any(|t| t.name == "get_application")
        && tools.iter().any(|t| t.name == "ask_calibration")
    {
        let (uuid, pauses) = match first_user.split("[MOCK_STALE:").nth(1) {
            Some(after) => {
                let inner = after.split(']').next().unwrap_or_default();
                match inner.split_once(':') {
                    Some((u, p)) => (u.trim().to_string(), p.trim().parse::<usize>().unwrap_or(1)),
                    None => ("".to_string(), 1usize),
                }
            }
            None => ("".to_string(), 1usize),
        };
        if uuid.is_empty() {
            return Err(AppError::InternalError(anyhow::anyhow!(
                "mock [MOCK_STALE:]: malformed marker — expected `[MOCK_STALE:<uuid>:<pauses>]`, got `{first_user}`"
            )));
        }
        let done = tool_result_contents(messages).len();
        let mut blocks: Vec<ContentBlock> = Vec::new();
        if reasoning {
            blocks.push(mock_reasoning_block());
        }
        if done == 0 {
            blocks.push(ContentBlock::ToolUse {
                id: "mock_stale_get".to_string(),
                name: "get_application".to_string(),
                input: json!({ "id": uuid, "take_ownership": true }),
            });
        } else if done <= pauses {
            blocks.push(ContentBlock::ToolUse {
                id: format!("mock_tu_{done}"),
                name: "ask_calibration".to_string(),
                input: json!({
                    "question": format!("mock stale continuation question (pause {done}/{pauses})"),
                    "choices": ["Choice A", "Choice B"],
                }),
            });
        } else {
            let echoed = match tool_result_contents(messages).last() {
                Some(c) => c.clone(),
                None => {
                    return Err(AppError::InternalError(anyhow::anyhow!(
                        "mock [MOCK_STALE:]: expected a ToolResult block (the answer) but found none"
                    )))
                }
            };
            blocks.push(ContentBlock::Text { text: format!("mock stale completed: {echoed}") });
        }
        return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
    }

    if first_user.contains("[MOCK_MIXED]")
        && tools.iter().any(|t| t.name == "ask_calibration")
        && tools.iter().any(|t| t.name == "query_sql")
    {
        let done = messages
            .iter()
            .flat_map(|m| m.content.iter())
            .filter(|b| matches!(b, ContentBlock::ToolResult { .. }))
            .count();
        if done < 2 {
            let mut blocks: Vec<ContentBlock> = Vec::new();
            if reasoning {
                blocks.push(mock_reasoning_block());
            }
            blocks.push(ContentBlock::ToolUse {
                id: "mock_tu_1".to_string(),
                name: "ask_calibration".to_string(),
                input: json!({
                    "question": "mock mixed-turn continuation question",
                    "choices": ["Choice A", "Choice B"],
                }),
            });
            blocks.push(ContentBlock::ToolUse {
                id: "mock_tu_2".to_string(),
                name: "query_sql".to_string(),
                input: json!({ "query": MOCK_NATIVE_DEFAULT_QUERY }),
            });
            return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
        }
        let mut blocks: Vec<ContentBlock> = Vec::new();
        if reasoning {
            blocks.push(mock_reasoning_block());
        }
        blocks.push(ContentBlock::Text { text: "mock mixed turn completed".to_string() });
        return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
    }

    if let Some(turn) = apps::apps_gate(messages, tools, reasoning, &first_user).await? {
        return Ok(turn);
    }

    if first_user.contains("[MOCK_TOOL_EMPTY]") {
        return Ok(LlmAssistantTurn::with_derived_stop_reason(vec![ContentBlock::Text {
            text: "[TOOL_CALL: query_sql:]".to_string(),
        }]));
    }

    if first_user.contains("[MOCK_TOOL_UNKNOWN]") {
        return Ok(LlmAssistantTurn::with_derived_stop_reason(vec![ContentBlock::Text {
            text: "[TOOL_CALL: fetch_web: https://example.com]".to_string(),
        }]));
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
            .filter(|m| m.text().contains("[TOOL_CALL: query_sql:"))
            .count();
        if let Some(step) = steps.get(issued) {
            return Ok(LlmAssistantTurn::with_derived_stop_reason(vec![ContentBlock::Text {
                text: format!("[TOOL_CALL: query_sql: {step}]"),
            }]));
        }
    }

    let user_content =
        messages.iter().rev().find(|m| matches!(m.role, MessageRole::User)).map(|m| m.text()).unwrap_or_default();
    let last_assistant = messages
        .iter()
        .rev()
        .find(|m| matches!(m.role, MessageRole::Assistant))
        .filter(|a| !a.text().contains("[TOOL_CALL:"))
        .map(|m| m.text());
    let mut blocks: Vec<ContentBlock> = Vec::new();
    if reasoning {
        blocks.push(mock_reasoning_block());
    }
    blocks.push(ContentBlock::Text {
        text: match last_assistant {
            Some(assistant) => format!("mock llm response for user message: {user_content} [context: {assistant}]"),
            None => format!("mock llm response for user message: {user_content}"),
        },
    });
    Ok(LlmAssistantTurn::with_derived_stop_reason(blocks))
}

fn mock_reasoning_block() -> ContentBlock {
    ContentBlock::Reasoning { text: "mock reasoning trace".to_string(), signature: None }
}

fn parse_tool_loop_stem(first_user: &str) -> Option<(usize, String)> {
    let after = first_user.split("[MOCK_TOOL_LOOP:").nth(1)?;
    let inner = after.split(']').next().unwrap_or_default();
    let (k_str, eval_answer) = inner.split_once(':')?;
    let k: usize = k_str.trim().parse().ok()?;
    Some((k, eval_answer.trim().to_string()))
}

fn tool_result_contents(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .flat_map(|m| m.content.iter())
        .filter_map(|b| match b {
            ContentBlock::ToolResult { content, .. } => Some(crate::content::tool_result_content_string(content)),
            _ => None,
        })
        .collect()
}

fn mock_anthropic_endpoint(body: &serde_json::Value) -> Result<serde_json::Value, AppError> {
    let knob = body.get("thinking").and_then(|t| t.get("type")).and_then(|t| t.as_str()).ok_or_else(|| {
        AppError::InternalError(anyhow::anyhow!(
            "mock [MOCK_ANTHROPIC]: wire body has no thinking knob — a bug in anthropic_body"
        ))
    })?;
    let knob_enabled = knob == "enabled";

    let messages = body.get("messages").and_then(|m| m.as_array()).ok_or_else(|| {
        AppError::InternalError(anyhow::anyhow!(
            "mock [MOCK_ANTHROPIC]: wire body has no messages array — a bug in anthropic_body"
        ))
    })?;

    let mut tokens: Vec<String> = Vec::with_capacity(messages.len());
    let mut user_text: Vec<String> = Vec::new();
    for msg in messages {
        let role = msg.get("role").and_then(|r| r.as_str()).ok_or_else(|| {
            AppError::InternalError(anyhow::anyhow!(
                "mock [MOCK_ANTHROPIC]: wire message has no role — a bug in anthropic_body"
            ))
        })?;
        let content = msg.get("content").and_then(|c| c.as_array()).ok_or_else(|| {
            AppError::InternalError(anyhow::anyhow!(
                "mock [MOCK_ANTHROPIC]: wire message content is not an array — a bug in anthropic_body"
            ))
        })?;

        let has_tool_use = content.iter().any(|b| b.get("type").and_then(|t| t.as_str()) == Some("tool_use"));
        let has_tool_result = content.iter().any(|b| b.get("type").and_then(|t| t.as_str()) == Some("tool_result"));
        let letter = if role == "system" {
            "S"
        } else if has_tool_use {
            "C"
        } else if has_tool_result {
            "R"
        } else if role == "assistant" {
            "A"
        } else if role == "user" {
            "U"
        } else {
            return Err(AppError::InternalError(anyhow::anyhow!(
                "mock [MOCK_ANTHROPIC]: unexpected wire role: {role}"
            )));
        };

        let mut kinds: Vec<String> = Vec::with_capacity(content.len());
        for block in content {
            let btype = block.get("type").and_then(|t| t.as_str()).unwrap_or("");
            match btype {
                "thinking" => {
                    let sig = block.get("signature").and_then(|s| s.as_str()).unwrap_or("-");
                    kinds.push(format!("r(sig={sig})"));
                }
                "text" => kinds.push("t".to_string()),
                "tool_use" => kinds.push("tu".to_string()),
                other => {
                    return Err(AppError::InternalError(anyhow::anyhow!(
                        "mock [MOCK_ANTHROPIC]: unexpected wire block type: {other}"
                    )))
                }
            }
        }
        tokens.push(format!("{letter}:{}", kinds.join("+")));

        if role == "user" {
            for block in content {
                if block.get("type").and_then(|t| t.as_str()) == Some("text") {
                    if let Some(text) = block.get("text").and_then(|t| t.as_str()) {
                        user_text.push(text.to_string());
                    }
                }
            }
        }
    }

    let user_text_joined = user_text.join("\n");
    let wants_reasoning = user_text_joined.contains("[MOCK_REASONING]");
    let wants_redacted = user_text_joined.contains("[MOCK_REDACTED]");
    let echo = format!("anthropic: K:{knob} {}", tokens.join(" "));

    let mut blocks: Vec<serde_json::Value> = Vec::new();
    let emit_thinking = wants_reasoning && knob_enabled;
    if emit_thinking {
        blocks.push(json!({
            "type": "thinking",
            "thinking": "mock anthropic thinking",
            "signature": "mock-sig-1"
        }));
    }
    if emit_thinking && wants_redacted {
        blocks.push(json!({
            "type": "redacted_thinking",
            "data": "opaque",
            "signature": "mock-sig-r"
        }));
    }
    blocks.push(json!({ "type": "text", "text": echo }));

    Ok(json!({ "content": blocks, "stop_reason": "end_turn" }))
}

#[cfg(test)]
mod tests {
    use super::validate_mock_markers;

    #[test]
    fn no_markers_pass() {
        assert!(validate_mock_markers("plain user question").is_ok());
        assert!(validate_mock_markers("").is_ok());
    }

    #[test]
    fn recognized_stems_pass() {
        assert!(validate_mock_markers("[MOCK_ERROR]").is_ok());
        assert!(validate_mock_markers("[MOCK_TRUNC:2]").is_ok());
        // A payload containing `]` must not confuse the stem (the first `:`
        // ends it).
        assert!(validate_mock_markers(r#"[MOCK_APP_QUERY:{"a":["x"]}]"#).is_ok());
        // `FORCE_STALENESS` is recognized (parsed by staleness.rs, not acted
        // on by this file).
        assert!(validate_mock_markers("[MOCK_FORCE_STALENESS:11111111-2222-3333-4444-555555555555]").is_ok());
        // Multiple recognized tokens, scanned in order.
        assert!(validate_mock_markers("[MOCK_ERROR] then [MOCK_HANG]").is_ok());
    }

    #[test]
    fn unrecognized_stem_errors_naming_token_and_stem() {
        // The historical typo: STALNESS (missing the E) — not the recognized
        // FORCE_STALENESS.
        let msg = validate_mock_markers("[MOCK_FORCE_STALNESS:11111111-2222-3333-4444-555555555555]")
            .unwrap_err()
            .to_string();
        assert!(msg.contains("unrecognized marker"), "the error names the failure: {msg}");
        assert!(msg.contains("[MOCK_FORCE_STALNESS:"), "the error names the offending token: {msg}");
        assert!(msg.contains("stem `FORCE_STALNESS`"), "the error names the offending stem: {msg}");
        assert!(msg.contains("RECOGNIZED_MOCK_STEMS"), "the error points at the fix: {msg}");
    }

    #[test]
    fn unterminated_marker_errors() {
        let msg = validate_mock_markers("text ending in [MOCK_BOGUS").unwrap_err().to_string();
        assert!(msg.contains("[MOCK_BOGUS"), "the unterminated token is named: {msg}");
        assert!(msg.contains("stem `BOGUS`"), "the stem is extracted up to end of input: {msg}");
    }

    #[test]
    fn second_unrecognized_token_errors_too() {
        let msg = validate_mock_markers("[MOCK_ERROR] and [MOCK_NOT_A_STEM]").unwrap_err().to_string();
        assert!(msg.contains("[MOCK_NOT_A_STEM]"), "the second token is caught by the scan: {msg}");
    }
}
