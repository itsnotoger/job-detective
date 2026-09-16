use reqwest::Client;
use serde_json::json;
use crate::content::ContentBlock;
use crate::db::ProviderType;
use crate::error::AppError;
use crate::tools::ToolSpec;

/// Message role for building LLM API bodies.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MessageRole {
    System,
    User,
    Assistant,
}

/// A single message in a conversation turn. `content` is a canonical block
/// array (plan 0041 keystone): a text-only message is a single `Text` block.
pub struct Message {
    pub role: MessageRole,
    pub content: Vec<ContentBlock>,
}

impl Message {
    /// Plain-text view of this message: the concatenation of every `Text`
    /// block's text. Used by the non-chat handlers (insight/calibration) that
    /// still consume a single text reply.
    pub fn text(&self) -> String {
        crate::content::plain_text(&self.content)
    }
}

/// The assistant's reply for one LLM call: a canonical block array. Phase 1
/// always yields a single `Text` block; native tool calls (Phase 2) will yield
/// `ToolUse` blocks here.
pub struct LlmAssistantTurn {
    pub blocks: Vec<ContentBlock>,
}

impl LlmAssistantTurn {
    /// Plain-text view of the turn: the concatenation of every `Text` block.
    /// The four non-chat call sites and the Phase-1 chat path consume this.
    pub fn text(&self) -> String {
        crate::content::plain_text(&self.blocks)
    }
}

/// Call the configured LLM provider with the given parameters.
/// `messages` is the full conversation history including the system message
/// (as the first MessageRole::System entry). Auth headers and request body
/// format are determined by `provider_type`. `tools` is the enabled tool set;
/// when non-empty it is embedded in the top-level `tools` array of the request
/// body (provider-specific wire shape) — omitted entirely when empty.
/// `generate_reasoning` is the reasoning-generation toggle (plan 0052): on the
/// OpenAI path it selects the request knob `reasoning_effort`
/// (`"medium"` on / `"none"` off, always explicit). It only governs
/// GENERATION — a turn's reasoning blocks are persisted and re-fed regardless
/// of the toggle.
pub async fn call_llm(
    client: &Client,
    provider_type: ProviderType,
    api_key: &str,
    base_url: &str,
    model: &str,
    messages: &[Message],
    tools: &[ToolSpec],
    generate_reasoning: bool,
) -> Result<LlmAssistantTurn, AppError> {
    // Mock provider: a deterministic, stateless function of `messages`.
    // No HTTP call is made.
    //
    // Test-only tool-calling protocol (inert for the chat/branch flows —
    // their user messages never carry these markers): the FIRST User
    // message (the /analyze prompt) is scanned for markers, in this
    // precedence:
    //
    //   1. `[MOCK_ANTHROPIC]`    -> drive the REAL Anthropic-dialect path:
    //      build the REAL wire body via `anthropic_body` (the same function
    //      the real `AnthropicCompatible` send arm uses), pass it through the
    //      pure `mock_anthropic_endpoint` (a fake Anthropic endpoint, a pure
    //      function of the wire body), and parse its response with the REAL
    //      `parse_anthropic_response`. The reply is an echo
    //      `anthropic: K:<knob> <role>:<kinds> …` — `K:` is the wire thinking
    //      knob value, then one token per WIRE message (letter from the wire
    //      role + block kinds), so a test proves the exact bytes the real arm
    //      would send. The marker is scanned in `first_user` (like the other
    //      first-user gates) and wins over `[MOCK_SHAPE]`.
    //   2. `[MOCK_SHAPE]`        -> respond with the input shape as
    //      `shape: <role>:<kinds> …` — one token per input message, tokens
    //      joined by single spaces. Derived role per message: S=System;
    //      C when the message carries ANY ToolUse block; R when it carries
    //      ANY ToolResult block (and no ToolUse); else the converted role
    //      A=Assistant / U=User. `kinds` lists the block kinds IN ORDER,
    //      joined with "+": t=Text, r=Reasoning, tu=ToolUse, tr=ToolResult. E.g.
    //      [System, user, tool_use, tool_result, assistant, user] ->
    //      `shape: S:t U:t C:tu R:tr A:t U:t`. The marker is scanned in the
    //      Text blocks of ANY User-role message (not just the first — the
    //      trailing user message of a tool round carries no text, and
    //      /analyze-style inputs end in tool_result user messages), and the
    //      check takes precedence over the native-tool gate below.
    //   3. `[MOCK_TOOL_EMPTY]`   -> respond `[TOOL_CALL: execute_sql:]`
    //   4. `[MOCK_TOOL_UNKNOWN]` -> respond `[TOOL_CALL: fetch_web: https://example.com]`
    //   5. `[MOCK_TOOLS: s1 | s2 | ...]` -> scripted tool-call sequence:
    //      respond `[TOOL_CALL: execute_sql: <steps[n]>]` where `n` is the
    //      number of existing **Assistant** messages whose content contains
    //      `[TOOL_CALL: execute_sql:`; once `n == steps.len()` all steps
    //      have been issued and the mock falls through to the plain echo.
    //   6. no marker             -> the echo below; when the input already
    //      contains an Assistant message (any chat/branch continuation) the
    //      LAST assistant's content is appended as a `[context: …]` suffix so
    //      the output reveals which path the handler walked. First-round
    //      inputs (conversation-creating chat, first /analyze round) carry
    //      no assistant and stay the plain echo, byte-for-byte. The suffix
    //      source is skipped when it is a tool-call message — echoing a raw
    //      `[TOOL_CALL:` marker would be re-parsed as a fresh call by the
    //      handler (substring extraction) and loop the /analyze tool round.
    //
    // `[MOCK_REASONING]` (an orthogonal modifier, not a precedence level):
    // when the FIRST user message carries it, the mock prepends a
    // deterministic Reasoning block ("mock reasoning trace") to the native
    // tool branch's replies (both rounds) and to the plain echo — the hook
    // for reasoning persistence / re-feed (plan 0052). The `[MOCK_SHAPE]`
    // gate is unaffected: the shape echo simply reports the reasoning kind
    // as `r` (proving a re-fed turn reaches the next call). Under
    // `[MOCK_ANTHROPIC]` the marker instead RIDES THE WIRE: the fake endpoint
    // scans the wire body's user text blocks for it (as does the orthogonal
    // `[MOCK_REDACTED]` marker) and decides whether to emit a thinking block.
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
            .map(|m| m.text())
            .unwrap_or_default();
        // [MOCK_REASONING]: orthogonal modifier — prepend a deterministic
        // Reasoning block to the native-tool and plain-echo replies (see the
        // doc block above).
        let reasoning = first_user.contains("[MOCK_REASONING]");

        // [MOCK_ANTHROPIC] gate — runs BEFORE the [MOCK_SHAPE] gate so it
        // wins (doc precedence above): the REAL body construction + REAL
        // parser, driven by a pure fake endpoint (plan 0052, inc 3). The
        // marker is scanned in `first_user`, so a follow-up chat in the same
        // conversation stays in the dialect (the root user message carries it).
        if first_user.contains("[MOCK_ANTHROPIC]") {
            let body = anthropic_body(model, messages, tools, generate_reasoning);
            let resp = mock_anthropic_endpoint(&body)?;
            return parse_anthropic_response(&resp);
        }

        // [MOCK_SHAPE] gate — runs BEFORE the native-tool gate so it wins
        // even when tools are enabled and a native marker is present (doc
        // precedence above). Marker scope: the Text blocks of ANY User-role
        // message (not just the first — see the doc block).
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
                    let has_tool_use = m
                        .content
                        .iter()
                        .any(|b| matches!(b, ContentBlock::ToolUse { .. }));
                    let has_tool_result = m
                        .content
                        .iter()
                        .any(|b| matches!(b, ContentBlock::ToolResult { .. }));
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
                            // Unreachable: System handled above.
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
                            ContentBlock::ToolResult { .. } => "tr",
                        })
                        .collect();
                    format!("{derived}:{}", kinds.join("+"))
                })
                .collect();
            return Ok(LlmAssistantTurn {
                blocks: vec![ContentBlock::Text {
                    text: format!("shape: {}", tokens.join(" ")),
                }],
            });
        }

        // NATIVE tool-calling branch (Phase 2): when a tool set is enabled AND
        // the first user message carries `[MOCK_NATIVE_TOOL]`, the mock drives
        // a deterministic 2-round loop. `done` = the number of ToolResult
        // blocks already in the input (i.e. how many tool rounds completed).
        //   done == 0 -> emit one ToolUse (the first enabled tool), input
        //                {"text":"poc-echo-arg"}; the handler executes it and
        //                feeds the result back.
        //   done  >= 1 -> emit a final Text incorporating the LAST tool result,
        //                "poc final: echoed <content>" — the loop terminates.
        // This makes the mock a pure function of `messages`, so a test can
        // assert the round-trip without any real provider.
        //
        // `[MOCK_NATIVE_TOOL_MIXED]` reproduces the REAL provider shape:
        // Anthropic emits the assistant's tool_use message as a MIXED block
        // array — a text block (often an empty preamble) alongside the
        // tool_use block. The done==0 reply then carries [Text(""), ToolUse];
        // the rest of the loop is identical. (The marker is a distinct
        // literal — it does not match the bare `[MOCK_NATIVE_TOOL]`.)
        let mixed = first_user.contains("[MOCK_NATIVE_TOOL_MIXED]");
        if !tools.is_empty()
            && (first_user.contains("[MOCK_NATIVE_TOOL]") || mixed)
        {
            let tool_result_contents: Vec<String> = messages
                .iter()
                .flat_map(|m| m.content.iter())
                .filter_map(|b| match b {
                    ContentBlock::ToolResult { content, .. } => Some(content.clone()),
                    _ => None,
                })
                .collect();
            let done = tool_result_contents.len();
            if done == 0 {
                // `mixed`: the real-provider shape — a text preamble (empty
                // string, like Anthropic's) alongside the tool block.
                let mut blocks: Vec<ContentBlock> = Vec::new();
                if reasoning {
                    blocks.push(mock_reasoning_block());
                }
                if mixed {
                    blocks.push(ContentBlock::Text {
                        text: String::new(),
                    });
                }
                blocks.push(ContentBlock::ToolUse {
                    id: "mock_tu_1".to_string(),
                    name: tools[0].name.clone(),
                    input: json!({ "text": "poc-echo-arg" }),
                });
                return Ok(LlmAssistantTurn { blocks });
            }
            // done >= 1: the last tool result drives the final text. `last`
            // is guaranteed Some here; surface the impossible case rather than
            // assuming it away.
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
            blocks.push(ContentBlock::Text {
                text: format!("poc final: echoed {echoed}"),
            });
            return Ok(LlmAssistantTurn { blocks });
        }

        if first_user.contains("[MOCK_TOOL_EMPTY]") {
            return Ok(LlmAssistantTurn {
                blocks: vec![ContentBlock::Text {
                    text: "[TOOL_CALL: execute_sql:]".to_string(),
                }],
            });
        }

        if first_user.contains("[MOCK_TOOL_UNKNOWN]") {
            return Ok(LlmAssistantTurn {
                blocks: vec![ContentBlock::Text {
                    text: "[TOOL_CALL: fetch_web: https://example.com]".to_string(),
                }],
            });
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
                .filter(|m| m.text().contains("[TOOL_CALL: execute_sql:"))
                .count();
            if let Some(step) = steps.get(issued) {
                return Ok(LlmAssistantTurn {
                    blocks: vec![ContentBlock::Text {
                        text: format!("[TOOL_CALL: execute_sql: {step}]"),
                    }],
                });
            }
        }

        let user_content = messages
            .iter()
            .rev()
            .find(|m| matches!(m.role, MessageRole::User))
            .map(|m| m.text())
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
            .filter(|a| !a.text().contains("[TOOL_CALL:"))
            .map(|m| m.text());
        let mut blocks: Vec<ContentBlock> = Vec::new();
        if reasoning {
            blocks.push(mock_reasoning_block());
        }
        blocks.push(ContentBlock::Text {
            text: match last_assistant {
                Some(assistant) => format!(
                    "mock llm response for user message: {user_content} [context: {assistant}]"
                ),
                None => format!("mock llm response for user message: {user_content}"),
            },
        });
        return Ok(LlmAssistantTurn { blocks });
    }

    let base = base_url
        .parse::<url::Url>()
        .map_err(|e| AppError::InternalError(anyhow::anyhow!("Invalid API URL: {}", e)))?;
    let url = base
        .join(provider_type.chat_path())
        .map_err(|e| AppError::InternalError(anyhow::anyhow!("Invalid API URL: {}", e)))?;

    // Build the request body based on provider type. Each provider's wire
    // format differs in how it carries content blocks:
    //  - Anthropic: send the canonical block array verbatim as `content`.
    //  - OpenAI-compatible: decompose blocks into the chat-completions shape
    //    (assistant ToolUse -> `tool_calls`, ToolResult -> separate
    //    `{role:"tool"}` messages, plain text -> `content`).
    let body = match provider_type {
        ProviderType::AnthropicCompatible => {
            // Shared with the [MOCK_ANTHROPIC] mock gate (plan 0052, inc 3):
            // the REAL wire body is built by one function, so the mock
            // exercises the exact bytes the real arm sends.
            anthropic_body(model, messages, tools, generate_reasoning)
        }
        ProviderType::OpenAiCompatible => {
            let mut api_messages: Vec<serde_json::Value> = Vec::new();
            for m in messages {
                api_messages.extend(openai_messages_for(m.role, &m.content)?);
            }
            // Reasoning generation knob (plan 0052): on -> "medium", off ->
            // "none" — always EXPLICIT, never omitted (an omitted knob lets
            // the provider apply its own default). The on-level "medium" is
            // pending LM Studio per-request verification (plan 0052 open Q1);
            // the mock provider ignores the knob entirely.
            let reasoning_effort = if generate_reasoning { "medium" } else { "none" };
            let mut body = json!({
                "model": model,
                "max_tokens": 4096,
                "messages": api_messages,
                "temperature": 0.7,
                "reasoning_effort": reasoning_effort
            });
            // OpenAI tool shape: {"type":"function","function":{...,"parameters"}}.
            if !tools.is_empty() {
                body["tools"] = json!(tools.iter().map(|t| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": t.name,
                            "description": t.description,
                            "parameters": t.input_schema
                        }
                    })
                }).collect::<Vec<_>>());
            }
            body
        }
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

    // Parse the response into a canonical block array, per provider wire format.
    let turn = match provider_type {
        ProviderType::AnthropicCompatible => parse_anthropic_response(&json),
        ProviderType::OpenAiCompatible => parse_openai_response(&json),
        ProviderType::Mock => unreachable!("mock returns before this point"),
    }?;

    Ok(turn)
}

/// The mock's deterministic Reasoning block (the `[MOCK_REASONING]` hook,
/// plan 0052): a fixed trace text, no provider signature (the OpenAI path
/// carries none).
fn mock_reasoning_block() -> ContentBlock {
    ContentBlock::Reasoning {
        text: "mock reasoning trace".to_string(),
        signature: None,
    }
}

/// The wire `role` string for a message role.
fn role_str(role: MessageRole) -> &'static str {
    match role {
        MessageRole::System => "system",
        MessageRole::User => "user",
        MessageRole::Assistant => "assistant",
    }
}

/// The `budget_tokens` for the Anthropic thinking knob (plan 0052, inc 3).
/// Must stay below `max_tokens` (4096). The local provider's actual honoring
/// of the budget is unverified — same open status as the OpenAI path's
/// `reasoning_effort` "medium" level (plan 0052 open Q1).
const THINKING_BUDGET_TOKENS: u64 = 2048;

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
fn anthropic_body(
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
                    ContentBlock::ToolResult { tool_use_id, content } => json!({
                        "type": "tool_result",
                        "tool_use_id": tool_use_id,
                        "content": content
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
            json!({ "role": role_str(m.role), "content": blocks })
        })
        .collect();
    let mut body = json!({
        "model": model,
        "max_tokens": 4096,
        "messages": api_messages,
        "temperature": 0.7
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
        body["tools"] = json!(tools.iter().map(|t| {
            json!({ "name": t.name, "description": t.description, "input_schema": t.input_schema })
        }).collect::<Vec<_>>());
    }
    body
}

/// The fake Anthropic endpoint for the `[MOCK_ANTHROPIC]` mock gate (plan
/// 0052, inc 3): a pure function of the WIRE body produced by
/// `anthropic_body`. It emits the response the REAL `parse_anthropic_response`
/// will consume, so a test proves the full round trip (real body construction
/// → fake endpoint → real parser) over the public API.
///
/// Echo: `anthropic: K:<knob> <token> …` where
///  - `K:<knob>` is read from the wire body's `thinking` knob
///    (`body["thinking"]["type"]`). A missing/non-string knob is a bug in
///    `anthropic_body` — surfaced as an error, never guessed.
///  - one `<token>` per WIRE message: `{letter}:{kinds}`. `letter` is derived
///    from the WIRE role (system → S; any `tool_use` block → C; any
///    `tool_result` block with no `tool_use` → R; else assistant → A / user →
///    U). `kinds` lists the wire block `type`s IN ORDER, joined with "+":
///    thinking → r, text → t, tool_use → tu, tool_result → tr. For each input
///    `thinking` block the `r` kind carries its signature as
///    `r(sig=<signature>)` when the wire block has a `signature` string, or
///    `r(sig=-)` when it does not — so a re-fed turn's signature round-trips
///    visibly in the echo.
///
/// Response emission (also a pure function of the wire body): the endpoint
/// scans the wire body's `user` messages' `text` blocks for markers.
///  - `[MOCK_REASONING]` present AND the knob is enabled → emit a
///    `{"type":"thinking","thinking":"mock anthropic thinking",
///    "signature":"mock-sig-1"}` block BEFORE the text block (a real
///    Anthropic response interleaves thinking then text). Knob disabled → NO
///    thinking block (the knob gates generation — this is what makes the
///    off-case testable). Absent marker → text-only.
///  - `[MOCK_REDACTED]` present (and a thinking block is emitted) → insert a
///    `{"type":"redacted_thinking","data":"opaque","signature":"mock-sig-r"}`
///    block between the thinking block and the text block (models the real
///    provider's opaque redacted_thinking block, which the parser skips).
///
/// Only the top-level `content` array is emitted — the real parser reads
/// nothing else from the response.
fn mock_anthropic_endpoint(body: &serde_json::Value) -> Result<serde_json::Value, AppError> {
    // The wire thinking knob (always explicit per anthropic_body).
    let knob = body
        .get("thinking")
        .and_then(|t| t.get("type"))
        .and_then(|t| t.as_str())
        .ok_or_else(|| {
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

        let has_tool_use = content
            .iter()
            .any(|b| b.get("type").and_then(|t| t.as_str()) == Some("tool_use"));
        let has_tool_result = content
            .iter()
            .any(|b| b.get("type").and_then(|t| t.as_str()) == Some("tool_result"));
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
                    // Signature round-trips visibly: r(sig=<sig>) / r(sig=-).
                    let sig = block
                        .get("signature")
                        .and_then(|s| s.as_str())
                        .unwrap_or("-");
                    kinds.push(format!("r(sig={sig})"));
                }
                "text" => kinds.push("t".to_string()),
                "tool_use" => kinds.push("tu".to_string()),
                "tool_result" => kinds.push("tr".to_string()),
                other => {
                    return Err(AppError::InternalError(anyhow::anyhow!(
                        "mock [MOCK_ANTHROPIC]: unexpected wire block type: {other}"
                    )))
                }
            }
        }
        tokens.push(format!("{letter}:{}", kinds.join("+")));

        // Collect the user text blocks — the marker scan rides the wire.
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

    // The real parser reads only the top-level `content` array.
    Ok(json!({ "content": blocks }))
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
fn openai_messages_for(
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
                    AppError::InternalError(anyhow::anyhow!(
                        "failed to serialize tool input to `arguments`: {e}"
                    ))
                })?;
                tool_calls.push(json!({
                    "id": id,
                    "type": "function",
                    "function": { "name": name, "arguments": arguments }
                }));
            }
            ContentBlock::ToolResult { tool_use_id, content } => {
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

/// Parse an Anthropic Messages-API response into a canonical block array.
/// Iterates the top-level `content` array: `text` blocks -> `Text`,
/// `tool_use` blocks -> `ToolUse`, `thinking` blocks -> `Reasoning` (pushed
/// FIRST, matching the OpenAI path's emit order; `signature` optional -> None
/// when absent, plan 0052 Q4), and `redacted_thinking` blocks are skipped
/// (opaque — nothing persisted). Any other block type is a clear error.
fn parse_anthropic_response(json: &serde_json::Value) -> Result<LlmAssistantTurn, AppError> {
    let content = json.get("content").and_then(|c| c.as_array()).ok_or_else(|| {
        AppError::InternalError(anyhow::anyhow!(
            "LLM response missing expected 'content' array"
        ))
    })?;

    let mut blocks: Vec<ContentBlock> = Vec::new();
    for (i, block) in content.iter().enumerate() {
        let btype = block.get("type").and_then(|t| t.as_str()).unwrap_or("");
        match btype {
            "text" => {
                let text = block.get("text").and_then(|t| t.as_str()).ok_or_else(|| {
                    AppError::InternalError(anyhow::anyhow!(
                        "LLM response content[{i}] is a text block but missing 'text' field"
                    ))
                })?;
                blocks.push(ContentBlock::Text { text: text.to_string() });
            }
            "tool_use" => {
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
                let input = block
                    .get("input")
                    .cloned()
                    .unwrap_or(serde_json::Value::Object(serde_json::Map::new()));
                blocks.push(ContentBlock::ToolUse {
                    id: id.to_string(),
                    name: name.to_string(),
                    input,
                });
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
                let signature = block
                    .get("signature")
                    .and_then(|s| s.as_str())
                    .map(|s| s.to_string());
                blocks.push(ContentBlock::Reasoning {
                    text: text.to_string(),
                    signature,
                });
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

    Ok(LlmAssistantTurn { blocks })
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
fn parse_openai_response(json: &serde_json::Value) -> Result<LlmAssistantTurn, AppError> {
    let message = json
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .ok_or_else(|| {
            AppError::InternalError(anyhow::anyhow!(
                "LLM response missing expected 'choices[0].message' field"
            ))
        })?;

    let mut blocks: Vec<ContentBlock> = Vec::new();

    // `reasoning_content` (OpenAI dialect, a string) -> Reasoning block FIRST
    // (see the doc). An empty string carries no trace — skipped like `null`
    // content.
    if let Some(serde_json::Value::String(r)) = message.get("reasoning_content") {
        if !r.is_empty() {
            blocks.push(ContentBlock::Reasoning {
                text: r.clone(),
                signature: None,
            });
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
            let id = tc.get("id").and_then(|t| t.as_str()).ok_or_else(|| {
                AppError::InternalError(anyhow::anyhow!(
                    "LLM response tool_calls[{i}] missing 'id'"
                ))
            })?;
            let function = tc.get("function").ok_or_else(|| {
                AppError::InternalError(anyhow::anyhow!(
                    "LLM response tool_calls[{i}] missing 'function'"
                ))
            })?;
            let name = function.get("name").and_then(|n| n.as_str()).ok_or_else(|| {
                AppError::InternalError(anyhow::anyhow!(
                    "LLM response tool_calls[{i}].function missing 'name'"
                ))
            })?;
            let arguments = function
                .get("arguments")
                .and_then(|a| a.as_str())
                .unwrap_or("");
            let input = if arguments.is_empty() {
                serde_json::Value::Object(serde_json::Map::new())
            } else {
                serde_json::from_str(arguments).map_err(|e| {
                    AppError::InternalError(anyhow::anyhow!(
                        "LLM response tool_calls[{i}].function.arguments is not valid JSON: {e}; arguments = {arguments}"
                    ))
                })?
            };
            blocks.push(ContentBlock::ToolUse {
                id: id.to_string(),
                name: name.to_string(),
                input,
            });
        }
    }

    if !saw_content {
        return Err(AppError::InternalError(anyhow::anyhow!(
            "LLM response choices[0].message carried neither text content nor tool_calls"
        )));
    }

    Ok(LlmAssistantTurn { blocks })
}

/// Build a messages array for LLM consumption.
///
/// Prepends a system message (system prompt + user background) if non-empty,
/// then appends all history pairs. If `trailing_user_message` is provided,
/// it is appended as the final user message.
///
/// `history` carries `(role, content_type, blocks)` per message. `content_type`
/// is the DB discriminator (carried for fidelity / Phase-2 validation); the
/// blocks already encode the full message, so they drive the LLM body.
///
/// Role mapping (history role string → provider `MessageRole`):
///  - "system"    → System
///  - "user"      → User
///  - "assistant" → Assistant
///  - "tool_use"    → Assistant (the C node: the assistant's tool-call turn)
///  - "tool_result" → User      (the R node: the tool result fed back)
///
/// build_messages is the ONLY place where role-specific (tool_use/tool_result)
/// DB rows are converted to provider roles (tool_use→Assistant,
/// tool_result→User); everything downstream sees plain provider roles.
pub async fn build_messages(
    state: &std::sync::Arc<crate::db::AppState>,
    history: &[(String, String, Vec<ContentBlock>)],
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
            content: vec![ContentBlock::Text { text: system_text }],
        });
    }

    // Append conversation history. Roles are written only by the backend
    // ("user"/"assistant"/"tool_use"/"tool_result", plan 0050 two-axis
    // model); anything else is data corruption, not a client
    // error — reject it instead of defaulting.
    for (role, _content_type, blocks) in history {
        let msg_role = match role.as_str() {
            "system" => MessageRole::System,
            "user" => MessageRole::User,
            "assistant" => MessageRole::Assistant,
            "tool_use" => MessageRole::Assistant,
            "tool_result" => MessageRole::User,
            other => {
                return Err(AppError::InternalError(anyhow::anyhow!(
                    "unknown role in history: {other}"
                )))
            }
        };
        messages.push(Message {
            role: msg_role,
            content: blocks.clone(),
        });
    }

    // Append optional trailing user message (for new chat turns).
    if let Some(text) = trailing_user_message {
        messages.push(Message {
            role: MessageRole::User,
            content: vec![ContentBlock::Text {
                text: text.to_string(),
            }],
        });
    }

    Ok(messages)
}
