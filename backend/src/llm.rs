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
    /// The 0043 staleness notice (DB `role="synthetic"`). A DISTINCT canonical
    /// wire role (0081 follow-up): provider-specialization decides how each
    /// provider renders it (Anthropic → `system`, OpenAI → `user`).
    /// `build_messages` renders it in the DB tree's order — the notice is
    /// inserted after the trailing user turn (chat.rs / branching.rs), so it
    /// is the last wire entry in both flows.
    Synthetic,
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
/// (`null` on / `"none"` off, always present). It only governs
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
    //      A=Assistant / U=User / N=Synthetic (the 0043 staleness notice —
    //      a DISTINCT letter so the echo distinguishes it from the real
    //      system prompt). `kinds` lists the block kinds IN ORDER,
    //      joined with "+": t=Text, r=Reasoning, tu=ToolUse, tr=ToolResult
    //      (a success) / tr!=ToolResult (a failure, is_error: true). E.g.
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
    //
    // `[MOCK_APP_REFETCH: <uuid1>[, <uuid2>...]]` (0043 Inc 7a): the mock
    // re-fetches stale applications — a pure function of `messages` + the
    // offered `tools`. It acts only when `get_application` is in the offered
    // set (else it falls through). Per uuid: `notified_rev` is the max
    // `notified:<n>` across `@@jd-app <u> notice …` lines in Text blocks (any
    // role); `read_rev` is the max `observed:<r>` across `@@jd-app <u> read
    // observed:<r>` lines in ToolResult contents (both default 0). The fetch
    // set is { u : notified_rev > read_rev OR read_rev == 0 } in marker order;
    // non-empty -> one ToolUse per uuid (ids mock_tu_1, mock_tu_2, …, name
    // get_application, input {"id": u}); empty -> the terminal text "app data
    // is up to date". A Reasoning block is prepended when `reasoning` (the
    // native-branch convention). The branch runs after
    // `[MOCK_HALLUCINATED_TOOL]` and before `[MOCK_TOOL_EMPTY]`.
    //
    // `[MOCK_APP_UPDATE: <uuid>]` (0078 Inc 4): the mock drives an
    // `update_application` write against the staleness guard — a pure
    // function of `messages` + the offered `tools`, mirroring
    // `[MOCK_APP_REFETCH:]`. It acts only when `update_application` is in
    // the offered set (else it falls through). `read` is the max `observed`
    // across `@@jd-app <u> read observed:<r>` lines in ToolResult contents;
    // `notified` is the max `notified` across `@@jd-app <u> notice …` lines
    // in Text blocks; `write` is the max `observed` across `@@jd-app <u>
    // write observed:<w>` lines in ToolResult contents (all default 0);
    // `blocked` when a ToolResult carries the guard's failure text
    // ("Application <u> changed since you last saw it"). Behavior:
    //   blocked              -> terminal text "mock app update: run ended
    //                            (write was blocked)"
    //   read == 0            -> ToolUse get_application {"id": u} (observe
    //                            first — the guard's re-fetch-first contract)
    //   notified > read      -> with a `[MOCK_APP_REFETCH:]` marker also
    //                            present: fall through to that gate (the
    //                            re-fetch runs first, then the fresh branch
    //                            below writes); without it: ToolUse
    //                            update_application — the BLIND write the
    //                            guard must block
    //   fresh + noticed +    -> ToolUse update_application {"id": u,
    //   write < read           "fields": {"score": 12}} — the guard-passing
    //                            write after a re-fetch
    //   otherwise            -> fall through (the REFETCH gate's "app data
    //                            is up to date", or the plain echo when no
    //                            REFETCH marker is present)
    // A Reasoning block is prepended when `reasoning` (the
    // native-branch convention). The branch runs after
    // `[MOCK_HALLUCINATED_TOOL]` and before `[MOCK_APP_REFETCH:]`.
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
                            // The staleness notice gets a DISTINCT letter so
                            // the shape echo can tell it from the real system
                            // prompt (`S`) and the user turns (`U`).
                            MessageRole::Synthetic => "N",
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
                            // A failed tool result (plan 0069) gets a distinct
                            // token so an assertion can tell an error from a
                            // success (the shape echo proves the failure
                            // content reached the next LLM call).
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
            return Ok(LlmAssistantTurn {
                blocks: vec![ContentBlock::Text {
                    text: format!("shape: {}", tokens.join(" ")),
                }],
            });
        }

        // NATIVE tool-calling branch (Phase 2): when a tool set is enabled AND
        // the first user message carries one of the native-tool markers, the
        // mock drives a deterministic tool loop. `done` = the number of
        // ToolResult blocks already in the input (i.e. how many tool rounds
        // completed). This makes the mock a pure function of `messages`, so a
        // test can assert the round-trip without any real provider.
        //
        // `[MOCK_NATIVE_TOOL]` (the loop-mechanics workhorse) — repointed at
        // the `puzzle` tool (plan 0069), correct-first, optionally parametric:
        //   done == 0 -> emit one ToolUse (the first enabled tool), input
        //                {"code": <the code>}; the handler executes it and
        //                feeds the result back (a success or a failed result).
        //   done  >= 1 -> emit a final Text incorporating the LAST tool result,
        //                "poc final: <content>" — the loop terminates.
        // The marker MAY carry the round-1 code — `[MOCK_NATIVE_TOOL: ABCD]` —
        // so the TEST picks the input the model emits (the tool then runs it):
        // a correct code → a success run, a wrong code → a failed result.
        // Absent payload (bare marker) → the correct code "P0C9" (correct-first:
        // the loop-mechanics tests need a one-round SUCCESS run to keep their
        // pinned shapes; failure tests opt in by carrying a wrong code).
        //
        // `[MOCK_NATIVE_TOOL_MIXED]` reproduces the REAL provider shape:
        // Anthropic emits the assistant's tool_use message as a MIXED block
        // array — a text block (often an empty preamble) alongside the
        // tool_use block. The done==0 reply then carries [Text(""), ToolUse];
        // the rest of the loop is identical. (The marker is a distinct
        // literal — it does not match the bare `[MOCK_NATIVE_TOOL]`; it uses
        // the default correct code.)
        //
        // `[MOCK_PUZZLE]` (the failure→correction solver; the mock-as-model
        // reads the puzzle's error hints and corrects itself):
        //   done == 0 -> ToolUse { code: "XXXX" } (deliberately wrong).
        //   done  == 1, last tool_result is the error template -> parse the
        //                `pos {i} expected '{c}'` clauses, build the corrected
        //                code, -> ToolUse { id: "mock_tu_2", code: <corrected> }.
        //   last tool_result is a success (or done >= 2, defensive) -> final
        //                text "lock open (mock solved it)".
        //
        // `[MOCK_HALLUCINATED_TOOL]`: a native tool_use for a tool NOT in the
        // offered set — the name is `poc_echo`, the deliberate "tool that no
        // longer exists" fixture (removed from the registry in plan 0069). The
        // guard transports a failed tool_result; the run ends in a final text
        // (no correction / second round).
        // `[MOCK_NATIVE_TOOL]` may carry the round-1 code: `[MOCK_NATIVE_TOOL: ABCD]`
        // (the test picks the input the model emits — the tool then runs it).
        // Absent payload (bare marker) or the `[MOCK_NATIVE_TOOL_MIXED]`
        // variant → the correct code "P0C9".
        let native_code = match first_user.split("[MOCK_NATIVE_TOOL:").nth(1) {
            Some(after) => {
                let payload = after.split(']').next().unwrap_or_default().trim();
                if payload.is_empty() {
                    "P0C9".to_string()
                } else {
                    payload.to_string()
                }
            }
            None => "P0C9".to_string(),
        };
        let native = first_user.contains("[MOCK_NATIVE_TOOL]")
            || first_user.contains("[MOCK_NATIVE_TOOL:");
        let mixed = first_user.contains("[MOCK_NATIVE_TOOL_MIXED]");
        if !tools.is_empty() && (native || mixed) {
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
                    input: json!({ "code": native_code }),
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
                text: format!("poc final: {echoed}"),
            });
            return Ok(LlmAssistantTurn { blocks });
        }

        // `[MOCK_PUZZLE]` — the failure→correction solver (plan 0069). The
        // mock-as-model reads the puzzle's error hints and corrects itself.
        if !tools.is_empty() && first_user.contains("[MOCK_PUZZLE]") {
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
                let mut blocks: Vec<ContentBlock> = Vec::new();
                if reasoning {
                    blocks.push(mock_reasoning_block());
                }
                blocks.push(ContentBlock::ToolUse {
                    id: "mock_tu_1".to_string(),
                    name: tools[0].name.clone(),
                    input: json!({ "code": "XXXX" }),
                });
                return Ok(LlmAssistantTurn { blocks });
            }
            let last = match tool_result_contents.last() {
                Some(c) => c.clone(),
                None => {
                    return Err(AppError::InternalError(anyhow::anyhow!(
                        "mock [MOCK_PUZZLE]: expected a ToolResult block but found none"
                    )))
                }
            };
            // The error template carries `pos {i} expected '{c}'` clauses; the
            // mock reads the hints and corrects (the "model figures it out"
            // stand-in). A success ("lock open") or a defensive done >= 2 has
            // no parseable clauses → the final text.
            if let Some(corrected) = mock_puzzle_corrected_code(&last) {
                let mut blocks: Vec<ContentBlock> = Vec::new();
                if reasoning {
                    blocks.push(mock_reasoning_block());
                }
                blocks.push(ContentBlock::ToolUse {
                    id: "mock_tu_2".to_string(),
                    name: tools[0].name.clone(),
                    input: json!({ "code": corrected }),
                });
                return Ok(LlmAssistantTurn { blocks });
            }
            let mut blocks: Vec<ContentBlock> = Vec::new();
            if reasoning {
                blocks.push(mock_reasoning_block());
            }
            blocks.push(ContentBlock::Text {
                text: "lock open (mock solved it)".to_string(),
            });
            return Ok(LlmAssistantTurn { blocks });
        }

        // `[MOCK_HALLUCINATED_TOOL]` — a native tool_use for a tool NOT in the
        // offered set (the name `poc_echo` is the deliberate "tool that no
        // longer exists" fixture — it is NOT in the registry after plan 0069,
        // so the guard transports a failed tool_result). Follow-up turns: a
        // final text (no correction / second round).
        if !tools.is_empty() && first_user.contains("[MOCK_HALLUCINATED_TOOL]") {
            let has_tool_result = messages
                .iter()
                .any(|m| m
                    .content
                    .iter()
                    .any(|b| matches!(b, ContentBlock::ToolResult { .. })));
            if !has_tool_result {
                let mut blocks: Vec<ContentBlock> = Vec::new();
                if reasoning {
                    blocks.push(mock_reasoning_block());
                }
                blocks.push(ContentBlock::ToolUse {
                    id: "mock_tu_1".to_string(),
                    // `poc_echo` is the deliberate removed-tool fixture (it is
                    // not in the offered set), not a typo — see the doc block.
                    name: "poc_echo".to_string(),
                    input: json!({ "code": "XXXX" }),
                });
                return Ok(LlmAssistantTurn { blocks });
            }
            let mut blocks: Vec<ContentBlock> = Vec::new();
            if reasoning {
                blocks.push(mock_reasoning_block());
            }
            blocks.push(ContentBlock::Text {
                text: "mock hallucinated tool: run ended (no correction)".to_string(),
            });
            return Ok(LlmAssistantTurn { blocks });
        }

        // `[MOCK_APP_UPDATE: <uuid>]` — 0078 Inc 4: the mock drives an
        // `update_application` write against the staleness guard (see the
        // doc block above for the full behavior table). A pure function of
        // `messages` + the offered `tools`: it acts only when
        // `update_application` is offered. The read/write/notified maxima
        // read the `@@jd-app` marker lines the handler already round-tripped
        // into the history, exactly like `[MOCK_APP_REFETCH:]`; `blocked`
        // reads the guard's failure text out of the ToolResult contents.
        if tools.iter().any(|t| t.name == "update_application") {
            if let Some(after) = first_user.split("[MOCK_APP_UPDATE:").nth(1) {
                let uuid = after.split(']').next().unwrap_or_default().trim().to_string();
                if !uuid.is_empty() {
                    let (read_rev, write_rev) = messages
                        .iter()
                        .flat_map(|m| m.content.iter())
                        .filter_map(|b| match b {
                            ContentBlock::ToolResult { content, .. } => {
                                Some(content.as_str())
                            }
                            _ => None,
                        })
                        .fold((0i64, 0i64), |(read, write), t| {
                            (
                                read.max(
                                    parse_marker_field(t, &uuid, "read", "observed")
                                        .unwrap_or(0),
                                ),
                                write.max(
                                    parse_marker_field(t, &uuid, "write", "observed")
                                        .unwrap_or(0),
                                ),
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
                    let blocked = messages
                        .iter()
                        .flat_map(|m| m.content.iter())
                        .any(|b| match b {
                            ContentBlock::ToolResult { content, .. } => content
                                .contains(&format!(
                                    "Application {uuid} changed since you last saw it"
                                )),
                            _ => false,
                        });
                    if blocked {
                        let mut blocks: Vec<ContentBlock> = Vec::new();
                        if reasoning {
                            blocks.push(mock_reasoning_block());
                        }
                        blocks.push(ContentBlock::Text {
                            text: "mock app update: run ended (write was blocked)"
                                .to_string(),
                        });
                        return Ok(LlmAssistantTurn { blocks });
                    }
                    if read_rev == 0 {
                        // Never observed: fetch first (the guard's own
                        // re-fetch-first contract) — same shape as the
                        // REFETCH gate's read == 0 rule.
                        let mut blocks: Vec<ContentBlock> = Vec::new();
                        if reasoning {
                            blocks.push(mock_reasoning_block());
                        }
                        blocks.push(ContentBlock::ToolUse {
                            id: "mock_tu_1".to_string(),
                            name: "get_application".to_string(),
                            input: json!({ "id": uuid }),
                        });
                        return Ok(LlmAssistantTurn { blocks });
                    }
                    // Stale: with a REFETCH marker present, fall through to
                    // that gate (the re-fetch runs first, then the fresh
                    // branch below writes); without it, the model writes
                    // BLIND — the guard must block. Fresh + noticed + no
                    // write marker at or above the current read: the
                    // guard-passing write after a re-fetch.
                    let blind = notified_rev > read_rev
                        && !first_user.contains("[MOCK_APP_REFETCH:");
                    let fresh_write = notified_rev > 0
                        && notified_rev <= read_rev
                        && write_rev < read_rev;
                    if blind || fresh_write {
                        let mut blocks: Vec<ContentBlock> = Vec::new();
                        if reasoning {
                            blocks.push(mock_reasoning_block());
                        }
                        blocks.push(ContentBlock::ToolUse {
                            id: "mock_tu_1".to_string(),
                            name: "update_application".to_string(),
                            input: json!({ "id": uuid, "fields": { "score": 12 } }),
                        });
                        return Ok(LlmAssistantTurn { blocks });
                    }
                    // else: fall through — the `[MOCK_APP_REFETCH:]` gate
                    // (re-fetch when stale, "app data is up to date" when
                    // fresh) or the plain echo handles the turn.
                }
            }
        }

        // `[MOCK_APP_REFETCH: <uuid1>[, <uuid2>...]]` — 0043 Inc 7a: the mock
        // re-fetches stale applications (see the doc block above). A pure
        // function of `messages` + the offered `tools`: it acts only when
        // `get_application` is offered, and the per-uuid fetch decision reads
        // the `@@jd-app` marker lines the handler already round-tripped into
        // the history (the synthetic notice's `notified` lines and the
        // `get_application` tool's `read observed` markers).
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
                                    ContentBlock::ToolResult { content, .. } => {
                                        Some(content.as_str())
                                    }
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
                        blocks.push(ContentBlock::Text {
                            text: "app data is up to date".to_string(),
                        });
                    } else {
                        for (i, u) in fetch.iter().enumerate() {
                            blocks.push(ContentBlock::ToolUse {
                                id: format!("mock_tu_{}", i + 1),
                                name: "get_application".to_string(),
                                input: json!({ "id": u }),
                            });
                        }
                    }
                    return Ok(LlmAssistantTurn { blocks });
                }
            }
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
            // Reasoning generation knob (plan 0052): only an ON/OFF is
            // supported — no effort LEVELS (those were never signed off).
            //  - on  (generate_reasoning): `null` — leave the effort to the
            //    provider's model-tailored default (no "medium" level sent).
            //  - off: `"none"` — explicitly request no reasoning.
            // The field is always present (never omitted); the mock provider
            // ignores the knob entirely.
            let reasoning_effort = if generate_reasoning {
                serde_json::Value::Null
            } else {
                json!("none")
            };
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

/// The `[MOCK_PUZZLE]` correction parse (plan 0069): fixed-format extraction
/// of the puzzle error template's `pos {i} expected '{c}'` clauses (the
/// contract `tools.rs` and the mock both rely on). Returns the corrected 4-char
/// code built from the expected chars, `Some` only when all four positions are
/// present (the `[MOCK_PUZZLE]` round-1 guess is all four positions wrong, so
/// the error lists all four). A non-error tool_result (a success) has no
/// `pos {i} expected` clauses → `None`.
fn mock_puzzle_corrected_code(err: &str) -> Option<String> {
    let mut code: Vec<Option<char>> = vec![None; 4];
    let mut rest = err;
    while let Some(idx) = rest.find("pos ") {
        let after = &rest[idx + "pos ".len()..];
        let mut chars = after.chars();
        let pos_digit = chars.next()?;
        if !pos_digit.is_ascii_digit() {
            return None;
        }
        let i = (pos_digit as u8 - b'0') as usize;
        if i > 3 {
            return None;
        }
        let tail = chars.as_str();
        let after_prefix = tail.strip_prefix(" expected '")?;
        let c = after_prefix.chars().next()?;
        code[i] = Some(c);
        rest = after_prefix;
    }
    let all: Vec<char> = code.into_iter().collect::<Option<Vec<char>>>()?;
    Some(all.into_iter().collect())
}

/// Extract one integer field from a single `@@jd-app` marker line within a
/// text fragment (plan 0043 Inc 7a, the `[MOCK_APP_REFETCH]` mock gate).
/// Scans `fragment` line by line for the FIRST line starting with
/// `@@jd-app <uuid> <kind> ` (kind `"notice"` or `"read"`), then finds the
/// `<field>:` token (field `"notified"` or `"observed"`) and parses the
/// integer immediately after it (up to the next whitespace or end of line).
/// Returns that integer; `None` when no line carries the uuid + kind prefix,
/// when the field is absent from the matching line, or when its value is
/// non-numeric (no silent default). The caller takes the max across
/// lines/blocks — the helper reports the single value of one matching line.
fn parse_marker_field(fragment: &str, uuid: &str, kind: &str, field: &str) -> Option<i64> {
    let prefix = format!("@@jd-app {uuid} {kind} ");
    let field_marker = format!("{field}:");
    for line in fragment.lines() {
        let rest = match line.strip_prefix(&prefix) {
            Some(rest) => rest,
            None => continue,
        };
        let idx = match rest.find(&field_marker) {
            Some(idx) => idx,
            // A matching-kind line that lacks the queried field: the value is
            // genuinely absent, never a default.
            None => return None,
        };
        let token: String = rest[idx + field_marker.len()..]
            .chars()
            .take_while(|c| !c.is_whitespace())
            .collect();
        return token.parse::<i64>().ok();
    }
    None
}

/// The wire `role` string for a message role.
///
/// `Synthetic` (the 0043 staleness notice) maps to `"user"` here — this is a
/// DOCUMENTED PROVIDER DEFAULT, not a silent fallback: the OpenAI path
/// intentionally renders the notice as a plain `user` text message (the
/// `developer` role is a later option, deliberately not adopted yet). The
/// Anthropic path OVERRIDES this mapping to `"system"` via
/// `anthropic_role` — the per-provider decision lives there, not here.
fn role_str(role: MessageRole) -> &'static str {
    match role {
        MessageRole::System => "system",
        MessageRole::User => "user",
        MessageRole::Assistant => "assistant",
        // Documented OpenAI provider default — see the doc above.
        MessageRole::Synthetic => "user",
    }
}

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

/// Total output budget for a single request, in tokens (128k). Signed-off
/// named constant — a raw `4096` literal in both provider bodies was silent
/// magic. Required by the real Anthropic API (it has no server default);
/// optional in the OpenAI dialect, where it is sent anyway for a uniform cap.
const MAX_TOKENS: u32 = 128 * 1024; // 131072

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
        // thinking (the generate_reasoning default, llm.rs `thinking` knob) is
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

/// Parse an Anthropic Messages-API response into a canonical block array.
/// Iterates the top-level `content` array: `text` blocks -> `Text`,
/// `tool_use` blocks -> `ToolUse`, `thinking` blocks -> `Reasoning` (pushed
/// FIRST, matching the OpenAI path's emit order; `signature` optional -> None
/// when absent, plan 0052 Q4), and `redacted_thinking` blocks are skipped
/// (opaque — nothing persisted). Any other block type is a clear error. A
/// `content` array carrying neither a text block nor a tool_use block is an
/// error (a thinking-only response is degenerate: it would persist an
/// assistant turn with empty visible text).
fn parse_anthropic_response(json: &serde_json::Value) -> Result<LlmAssistantTurn, AppError> {
    let content = json.get("content").and_then(|c| c.as_array()).ok_or_else(|| {
        AppError::InternalError(anyhow::anyhow!(
            "LLM response missing expected 'content' array"
        ))
    })?;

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

    if !saw_content {
        return Err(AppError::InternalError(anyhow::anyhow!(
            "LLM response content carried neither a text block nor a tool_use block"
        )));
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
///  - "synthetic"   → Synthetic (0043 staleness notice: a DISTINCT canonical
///                                wire role — 0081 follow-up. Provider
///                                specialization decides the wire rendering:
///                                Anthropic → `system`, OpenAI → `user`.
///                                Rendered in the DB tree's order — the notice
///                                is inserted after the trailing user turn, so
///                                it is the last wire entry in both flows:
///                                chat [.., A, U, N]; branch [.., U, N])
///
/// build_messages is the ONLY place where role-specific (tool_use/tool_result/
/// synthetic) DB rows are converted to provider roles (tool_use→Assistant,
/// tool_result→User, synthetic→Synthetic); everything downstream sees plain
/// provider roles. It renders in the order the history (the DB tree) supplies
/// — the notice's position is a DB insert-order property (chat.rs /
/// branching.rs insert it after the trailing user turn), NOT a render-time
/// transform.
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
    // ("user"/"assistant"/"tool_use"/"tool_result" per the plan 0050
    // two-axis model, plus "synthetic" for 0043 staleness notices);
    // anything else is data corruption, not a client
    // error — reject it instead of defaulting.
    for (role, _content_type, blocks) in history {
        let msg_role = match role.as_str() {
            "system" => MessageRole::System,
            "user" => MessageRole::User,
            "assistant" => MessageRole::Assistant,
            "tool_use" => MessageRole::Assistant,
            "tool_result" => MessageRole::User,
            // 0043 staleness notice: a `synthetic` node is transparent
            // internally but a DISTINCT canonical wire role (0081 follow-up):
            // it must not read as the model's own prior output (0078 F3 saw
            // the model echo the notice's markers verbatim and emit degenerate
            // empty/thinking-only responses). Provider specialization decides
            // the wire rendering (Anthropic → `system`, OpenAI → `user`).
            // The notice is rendered in the DB tree's order — it is inserted
            // after the trailing user turn (chat.rs / branching.rs), so it is
            // the LAST wire entry in BOTH flows (chat: A, U, N; branch: U, N)
            // and generation stays well-formed.
            "synthetic" => MessageRole::Synthetic,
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

    // No repositioning: the wire is rendered in the order the history (the DB
    // tree) supplies. The staleness notice's position — the LAST entry,
    // immediately after the trailing user turn (chat: [.., Assistant, User,
    // Synthetic]; branch: [.., User, Synthetic]) — is a DB insert-order
    // property established by chat.rs / branching.rs, so the Anthropic
    // mid-conversation `system` placement rule (immediately follows a user
    // turn and is last) holds in both flows without any render-time transform.

    Ok(messages)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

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
            content: "Internal error: puzzle: 4 of 4 positions wrong".to_string(),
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
                "content": "Internal error: puzzle: 4 of 4 positions wrong"
            })
        );
        // The load-bearing assertion: no `is_error` key on the wire.
        assert!(
            msgs[0].get("is_error").is_none(),
            "OpenAI tool message must not leak the canonical is_error marker"
        );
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
                content: "Internal error: puzzle: 4 of 4 positions wrong".to_string(),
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
                "content": "Internal error: puzzle: 4 of 4 positions wrong",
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

    /// (plan 0043, Inc 1; flipped by 0081; distinct-role re-pin, 0081
    /// follow-up) The `synthetic` role — the staleness-notice node,
    /// transparent internally — must map to the DISTINCT
    /// `MessageRole::Synthetic` in `build_messages`, rendered in the DB tree's
    /// order (NO render-time repositioning — the notice's position is a DB
    /// insert-order property, established by chat.rs / branching.rs). The
    /// load-bearing invariant holds in BOTH flows: the notice lands AFTER the
    /// trailing user turn, so the wire ends on it and generation stays
    /// well-formed, and the provider decides the notice's wire rendering
    /// (Anthropic → `system`, OpenAI → `user`) with IDENTICAL message order.
    /// Chat flow (assistant leaf → new user turn → notice) yields wire roles
    /// `[.., Assistant, User, Synthetic]`; branch flow (user turn → notice →
    /// generation) yields `[.., User, Synthetic]`. The fixtures SUPPLY the DB
    /// order; `build_messages` renders it verbatim. The notice must not read
    /// as the model's own prior output (0078 F3).
    #[tokio::test]
    async fn synthetic_role_renders_distinct_in_tree_order() {
        // build_messages → load_user_background performs a real query, so the
        // test builds the same AppState the binary does (main.rs flow): .env
        // from CARGO_MANIFEST_DIR, production DB in ./data (repo convention:
        // local flows run against the live DB).
        let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        dotenvy::from_path(manifest_dir.join(".env")).ok();
        let database_url = std::env::var("DATABASE_URL").expect(
            "DATABASE_URL must be set in backend/.env — run `setup.sh` to configure the environment",
        );
        let database_url = crate::resolve_sqlite_url(&database_url, manifest_dir);
        let connect = || {
            sqlx::sqlite::SqliteConnectOptions::from_str(&database_url)
                .expect("invalid DATABASE_URL")
                .foreign_keys(true)
        };
        let db = sqlx::SqlitePool::connect_with(connect())
            .await
            .expect("failed to connect to production database");
        let db_ro = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::from_str(&database_url)
                .expect("invalid DATABASE_URL")
                .read_only(true)
                .create_if_missing(false),
        )
        .await
        .expect("failed to connect to read-only pool");
        let state = std::sync::Arc::new(crate::db::AppState {
            db,
            db_ro,
            api_key: "test".to_string(),
            api_url: "http://localhost:1234".to_string(),
            provider_type: ProviderType::Mock,
            client: reqwest::Client::new(),
            // Empty system prompt: the only possible System prefix is the
            // documented user-background one (see the assertion below).
            system_prompt: String::new(),
            default_model: None,
        });

        // assistant leaf → new user turn → synthetic notice (the 0081
        // follow-up DB order: A_leaf → U_new → N). build_messages renders
        // this verbatim — no repositioning.
        let history: Vec<(String, String, Vec<ContentBlock>)> = vec![
            (
                "assistant".to_string(),
                "text".to_string(),
                vec![ContentBlock::Text {
                    text: "assistant leaf".to_string(),
                }],
            ),
            (
                "user".to_string(),
                "text".to_string(),
                vec![ContentBlock::Text {
                    text: "new user turn".to_string(),
                }],
            ),
            (
                "synthetic".to_string(),
                "text".to_string(),
                vec![ContentBlock::Text {
                    text: "staleness notice".to_string(),
                }],
            ),
        ];

        let msgs = build_messages(&state, &history, None)
            .await
            .expect("build_messages failed");

        let roles: Vec<MessageRole> = msgs.iter().map(|m| m.role).collect();
        // build_messages prepends ONE System message iff (system prompt +
        // user background) is non-empty; the live background decides, and
        // this test must not depend on it. Strip that documented optional
        // prefix and pin the history mapping exactly.
        let history_roles = match roles.first() {
            Some(&MessageRole::System) => &roles[1..],
            _ => &roles[..],
        };
        assert_eq!(
            history_roles,
            &[MessageRole::Assistant, MessageRole::User, MessageRole::Synthetic],
            "synthetic must be a distinct wire role positioned after the trailing user turn (chat: A, U, N)"
        );

        // Branch flow: user turn → synthetic notice → generation (no trailing
        // user turn). The wire ends on the synthetic notice here too —
        // immediately after the user turn, so the shape is [.., User, N].
        let branch_history: Vec<(String, String, Vec<ContentBlock>)> = vec![
            (
                "user".to_string(),
                "text".to_string(),
                vec![ContentBlock::Text {
                    text: "user turn".to_string(),
                }],
            ),
            (
                "synthetic".to_string(),
                "text".to_string(),
                vec![ContentBlock::Text {
                    text: "staleness notice".to_string(),
                }],
            ),
        ];

        let branch_msgs = build_messages(&state, &branch_history, None)
            .await
            .expect("build_messages failed");

        let branch_roles: Vec<MessageRole> = branch_msgs
            .iter()
            .map(|m| m.role)
            .collect();
        let branch_history_roles = match branch_roles.first() {
            Some(&MessageRole::System) => &branch_roles[1..],
            _ => &branch_roles[..],
        };
        assert_eq!(
            branch_history_roles,
            &[MessageRole::User, MessageRole::Synthetic],
            "synthetic must be a distinct wire role and the branch-flow wire must end on the notice (branch: U, N)"
        );
    }

    /// (0081 follow-up) Per-provider WIRE role of the synthetic staleness
    /// notice: the DISTINCT canonical role survives into
    /// provider-specialization, and each provider renders it its own way —
    /// Anthropic as an in-array `{"role":"system",...}` message (mid-
    /// conversation system message; no `mid_conv_system` block, no beta
    /// header), OpenAI as a plain `{"role":"user",...}` text message
    /// (documented provider default — `developer` is a later option). Pinned
    /// at the body-construction seam: `anthropic_body` (the exact wire body
    /// the real Anthropic send arm builds, shared with the `[MOCK_ANTHROPIC]`
    /// gate) and `openai_messages_for` (the per-message OpenAI wire
    /// decomposition).
    #[test]
    fn synthetic_role_wire_rendering_is_provider_specific() {
        let notice_text = "[System notice] Application data changed since you last saw it:";
        let notice = Message {
            role: MessageRole::Synthetic,
            content: vec![ContentBlock::Text {
                text: notice_text.to_string(),
            }],
        };

        // Anthropic wire: the notice renders as role "system", last entry.
        let msgs = vec![
            Message {
                role: MessageRole::User,
                content: vec![ContentBlock::Text {
                    text: "new user turn".to_string(),
                }],
            },
            notice,
        ];
        let body = anthropic_body("mock-model", &msgs, &[], false);
        let wire = body["messages"].as_array().expect("messages array");
        assert_eq!(wire.len(), 2, "the notice stays a single wire message");
        assert_eq!(
            wire[1],
            json!({
                "role": "system",
                "content": [{ "type": "text", "text": notice_text }]
            }),
            "Anthropic must render the synthetic notice as an in-array role:\"system\" message, positioned last"
        );

        // OpenAI wire: the same canonical notice renders as a plain user
        // text message (the documented provider default).
        let notice = Message {
            role: MessageRole::Synthetic,
            content: vec![ContentBlock::Text {
                text: notice_text.to_string(),
            }],
        };
        let wire = openai_messages_for(notice.role, &notice.content).expect("openai wire");
        assert_eq!(
            wire,
            vec![json!({ "role": "user", "content": notice_text })],
            "OpenAI must render the synthetic notice as a plain role:\"user\" text message"
        );
    }

    /// 0043 Inc 7a: the extractor pulls the `notified` value out of a notice
    /// line (the line also carries `observed` — the field argument selects).
    #[test]
    fn parse_marker_field_extracts_notified_from_notice_line() {
        let line =
            "@@jd-app 11111111-2222-3333-4444-555555555555 notice observed:1 notified:2";
        assert_eq!(
            parse_marker_field(
                line,
                "11111111-2222-3333-4444-555555555555",
                "notice",
                "notified"
            ),
            Some(2),
            "the notified value of a matching notice line must be extracted"
        );
    }

    /// 0043 Inc 7a: the `observed` value comes out of a read line.
    #[test]
    fn parse_marker_field_extracts_observed_from_read_line() {
        let line = "@@jd-app u1 read observed:3";
        assert_eq!(
            parse_marker_field(line, "u1", "read", "observed"),
            Some(3),
            "the observed value of a matching read line must be extracted"
        );
    }

    /// 0043 Inc 7a: a line whose uuid differs from the queried one does not
    /// match — the helper is uuid-specific, not a free-text scan.
    #[test]
    fn parse_marker_field_ignores_other_uuids() {
        let line = "@@jd-app other-uuid read observed:7";
        assert_eq!(
            parse_marker_field(line, "u1", "read", "observed"),
            None,
            "a line with a different uuid must not satisfy the query"
        );
    }

    /// 0043 Inc 7a: a matching-kind line that lacks the queried field is
    /// `None` (no silent default) — `notified` is not on a read line.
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
