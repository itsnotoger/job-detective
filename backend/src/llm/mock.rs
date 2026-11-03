//! The deterministic mock provider: a pure function of `messages` (and the
//! offered `tools`) — no HTTP call. The full test-marker protocol contract is
//! documented on `mock_call`.

use serde_json::json;

use crate::content::ContentBlock;
use crate::error::AppError;
use crate::tools::ToolSpec;

use super::anthropic::{anthropic_body, parse_anthropic_response};
use super::{LlmAssistantTurn, Message, MessageRole};

mod apps;

/// The `[MOCK_NATIVE_TOOL]` default query: deterministic success — it passes
/// `validate_query` (a plain SELECT against an allowed table) and always
/// returns "[]" (zero rows), so the loop-mechanics tests keep a one-round
/// success run without depending on DB contents.
const MOCK_NATIVE_DEFAULT_QUERY: &str = "SELECT 1 AS one FROM applications LIMIT 0";

/// Mock provider: a deterministic, stateless function of `messages` (and the
/// offered `tools`). No HTTP call is made.
///
/// Test-only tool-calling protocol (inert for the chat/branch flows —
/// their user messages never carry these markers): the FIRST User
/// message (the /analyze prompt) is scanned for markers, in this
/// precedence:
///
///   1. `[MOCK_ANTHROPIC]`    -> drive the REAL Anthropic-dialect path:
///      build the REAL wire body via `anthropic_body` (the same function
///      the real `AnthropicCompatible` send arm uses), pass it through the
///      pure `mock_anthropic_endpoint` (a fake Anthropic endpoint, a pure
///      function of the wire body), and parse its response with the REAL
///      `parse_anthropic_response`. The reply is an echo
///      `anthropic: K:<knob> <role>:<kinds> …` — `K:` is the wire thinking
///      knob value, then one token per WIRE message (letter from the wire
///      role + block kinds), so a test proves the exact bytes the real arm
///      would send. The marker is scanned in `first_user` (like the other
///      first-user gates) and wins over `[MOCK_SHAPE]`.
///   2. `[MOCK_SHAPE]`        -> respond with the input shape as
///      `shape: <role>:<kinds> …` — one token per input message, tokens
///      joined by single spaces. Derived role per message: S=System;
///      C when the message carries ANY ToolUse block; R when it carries
///      ANY ToolResult block (and no ToolUse); else the converted role
///      A=Assistant / U=User / N=Synthetic (the 0043 staleness notice —
///      a DISTINCT letter so the echo distinguishes it from the real
///      system prompt). `kinds` lists the block kinds IN ORDER,
///      joined with "+": t=Text, r=Reasoning, tu=ToolUse, tr=ToolResult
///      (a success) / tr!=ToolResult (a failure, is_error: true). E.g.
///      [System, user, tool_use, tool_result, assistant, user] ->
///      `shape: S:t U:t C:tu R:tr A:t U:t`. The marker is scanned in the
///      Text blocks of ANY User-role message (not just the first — the
///      trailing user message of a tool round carries no text, and
///      /analyze-style inputs end in tool_result user messages), and the
///      check takes precedence over the native-tool gate below.
///   3. `[MOCK_TOOL_EMPTY]`   -> respond `[TOOL_CALL: query_sql:]`
///   4. `[MOCK_TOOL_UNKNOWN]` -> respond `[TOOL_CALL: fetch_web: https://example.com]`
///   5. `[MOCK_TOOLS: s1 | s2 | ...]` -> scripted tool-call sequence:
///      respond `[TOOL_CALL: query_sql: <steps[n]>]` where `n` is the
///      number of existing **Assistant** messages whose content contains
///      `[TOOL_CALL: query_sql:`; once `n == steps.len()` all steps
///      have been issued and the mock falls through to the plain echo.
///   6. no marker             -> the echo below; when the input already
///      contains an Assistant message (any chat/branch continuation) the
///      LAST assistant's content is appended as a `[context: …]` suffix so
///      the output reveals which path the handler walked. First-round
///      inputs (conversation-creating chat, first /analyze round) carry
///      no assistant and stay the plain echo, byte-for-byte. The suffix
///      source is skipped when it is a tool-call message — echoing a raw
///      `[TOOL_CALL:` marker would be re-parsed as a fresh call by the
///      handler (substring extraction) and loop the /analyze tool round.
///
/// `[MOCK_REASONING]` (an orthogonal modifier, not a precedence level):
/// when the FIRST user message carries it, the mock prepends a
/// deterministic Reasoning block ("mock reasoning trace") to the native
/// tool branch's replies (both rounds) and to the plain echo — the hook
/// for reasoning persistence / re-feed (plan 0052). The `[MOCK_SHAPE]`
/// gate is unaffected: the shape echo simply reports the reasoning kind
/// as `r` (proving a re-fed turn reaches the next call). Under
/// `[MOCK_ANTHROPIC]` the marker instead RIDES THE WIRE: the fake endpoint
/// scans the wire body's user text blocks for it (as does the orthogonal
/// `[MOCK_REDACTED]` marker) and decides whether to emit a thinking block.
///
/// Protocol constraints (for test authors):
///   - scripted steps must not contain `|` or `]`: steps are split on
///     `|`, and the handler's extraction truncates at the first `]`;
///   - the step counter counts **Assistant** messages only: the /analyze
///     system prompt contains the literal `[TOOL_CALL: query_sql: …]`
///     and counting all messages would inflate the count.
///
/// The application-tool gate group — `[MOCK_APP_UPDATE:]`,
/// `[MOCK_APP_REFETCH:]`, `[MOCK_APP_QUERY:]`, `[MOCK_QUERY_SQL:]`,
/// `[MOCK_APP_CREATE:]`, `[MOCK_APP_TOUCH:]`, `[MOCK_APP_TAKE:]`,
/// `[MOCK_APP_RETAKE:]`, `[MOCK_APP_QUERY_LINKED:]` (0043 Inc 7a /
/// 0045 / 0046 / 0077 / 0078 Inc 4) — is extracted to the `apps`
/// submodule (plan 0077 pass 9); its full marker contract is documented
/// in `apps.rs`. `mock_call` calls `apps::apps_gate` exactly once, at
/// this group's original chain position (after `[MOCK_MIXED]`, before
/// `[MOCK_TOOL_EMPTY]`), so the global gate precedence is unchanged.
///
/// `[MOCK_FORCE_STALENESS: <uuid1>[, <uuid2>...]]` (0103): a test-only
/// seam that forces a REAL 0043 staleness notice without an actual
/// `@@jd-app` marker on the path. It is handled in `staleness.rs`
/// (`parse_force_staleness`, called from `compute_notice`), NOT here:
/// under the mock provider each uuid seeds a default `{observed: 0,
/// notified: 0}` record in the path scan, after which the real pipeline
/// (`live_revisions` → `decide_notices`) fires a real notice line whenever
/// the app's live revision > 0. The marker is scanned in the Text blocks
/// of ANY role (not just the first user message — the DD5 scan path is
/// `[N_user, U1]`), mirroring the `[MOCK_APP_REFETCH:]` format; malformed
/// segments (empty, non-UUID) are skipped. The mock drives no response of
/// its own — it simply echoes (e.g. under `[MOCK_SHAPE]` the forced
/// notice shows up as an extra `N` token).
pub(crate) async fn mock_call(
    model: &str,
    messages: &[Message],
    tools: &[ToolSpec],
    generate_reasoning: bool,
) -> Result<LlmAssistantTurn, AppError> {
    let first_user =
        messages.iter().find(|m| matches!(m.role, MessageRole::User)).map(|m| m.text()).unwrap_or_default();
    // The System message's text (plan 0128 Inc 4): the derive and inclusion
    // passes resolve their prompt templates into the System message (the
    // dynamic content — a question row's text, or the save's content — travels
    // through test-owned DB content resolved into the template), so the
    // `[MOCK_ERROR]` and `[MOCK_ECHO_SYSTEM]` test markers are ALSO honored
    // when they appear in the System message (the plain-echo path still keys
    // off `first_user`; `[MOCK_HANG]` is deliberately NOT extended).
    let system_text =
        messages.iter().find(|m| matches!(m.role, MessageRole::System)).map(|m| m.text()).unwrap_or_default();
    // [MOCK_REASONING]: orthogonal modifier — prepend a deterministic
    // Reasoning block to the native-tool and plain-echo replies (see the
    // doc block above).
    let reasoning = first_user.contains("[MOCK_REASONING]");

    // `[MOCK_TRUNC:<N>]` — plan 0099 D13 (the token-limit resume seam): the
    // mock drives an assistant turn that the token limit TRUNCATES
    // (`max_tokens`) for `<N>` rounds, then completes (`end_turn`). It is a
    // first-user gate (scanned in `first_user`, like `[MOCK_HANG]`), so it
    // applies on every round of the run and wins over the shape/native gates
    // below. STATELESS: the round is counted by the number of truncation
    // notices (Synthetic-role messages carrying `TRUNCATION_NOTICE_BODY`)
    // already in the LLM input — each auto-continue the backend performs
    // injects exactly one such notice (a synthetic run-member), so the count
    // is the number of truncations already applied.
    //   count <  N -> a truncated turn: (a Reasoning block when
    //                  `[MOCK_REASONING]` is present) + a partial Text block,
    //                  `stop_reason Some("max_tokens")`. The backend's auto-
    //                  continue injects the notice and re-invokes (looping).
    //   count >= N -> the complete turn: a Text block, `stop_reason
    //                  Some("end_turn")`. The run finishes at this terminal A.
    // If N exceeds the backend's auto-continue cap (`MAX_AUTO_CONTINUE_TURNS`),
    // the backend stops at the cap at a truncated A leaf (resumable via the
    // `continue` endpoint) instead of ever reaching the complete turn — the
    // seam is what makes the cap + explicit-continue path testable. A
    // truncated turn is thinking-only or thinking+partial-text and NEVER
    // carries a `tool_use`, so it is always a text-only A node.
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
            // A truncated (thinking + partial-text) turn — the token limit
            // ended it before it finished. `notices` is the count BEFORE this
            // truncation (0 on the first), so the partial text is distinct per
            // round (a pure function of the input, as the mock requires).
            blocks.push(ContentBlock::Text {
                text: format!("mock truncated turn {notices} (partial — the token limit ended it mid-thought)"),
            });
            return Ok(LlmAssistantTurn { blocks, stop_reason: Some("max_tokens".to_string()) });
        }
        // The budget was not exhausted: the run ends here at a terminal A.
        blocks.push(ContentBlock::Text { text: format!("mock truncation completed after {n} truncated turn(s)") });
        return Ok(LlmAssistantTurn { blocks, stop_reason: Some("end_turn".to_string()) });
    }

    // `[MOCK_TRUNC_LEN:<N>]` — a sibling of `[MOCK_TRUNC:<N>]` that drives the
    // IDENTICAL truncation run (same first-user gate, same stateless count of
    // `TRUNCATION_NOTICE_BODY` synthetic notices, same N-truncated-then-complete
    // logic) but emits `stop_reason Some("length")` on its truncated turns
    // instead of `Some("max_tokens")`. It exists to exercise the OpenAI `length`
    // dialect of truncation (plan 0099 D13 provider-faithful stop_reason): both
    // `max_tokens` (Anthropic) and `length` (OpenAI) mean "token-limit
    // truncated", so every truncation decision must treat them identically.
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
            // A truncated (thinking + partial-text) turn — the token limit
            // ended it before it finished, reported with the OpenAI `length`
            // finish_reason. `notices` is the count BEFORE this truncation (0 on
            // the first), so the partial text is distinct per round (a pure
            // function of the input, as the mock requires).
            blocks.push(ContentBlock::Text {
                text: format!("mock truncated turn {notices} (partial — the token limit ended it mid-thought)"),
            });
            return Ok(LlmAssistantTurn { blocks, stop_reason: Some("length".to_string()) });
        }
        // The budget was not exhausted: the run ends here at a terminal A.
        blocks.push(ContentBlock::Text { text: format!("mock truncation completed after {n} truncated turn(s)") });
        return Ok(LlmAssistantTurn { blocks, stop_reason: Some("end_turn".to_string()) });
    }

    // `[MOCK_ERROR]` — a test-only fault-injection seam (plan 0114): the
    // mock FAILS the LLM call with a provider-style error so an integration
    // test can exercise the mid-run error path (the stream ends with an
    // `error` line and NO final line). A first-user gate (scanned in
    // `first_user`, like `[MOCK_HANG]`), placed before the HANG gate so the
    // failure is immediate (no sleep) and wins over every response gate
    // below.
    if first_user.contains("[MOCK_ERROR]") || system_text.contains("[MOCK_ERROR]") {
        return Err(AppError::BadGateway(
            "mock provider error ([MOCK_ERROR] seam): the provider rejected the request".to_string(),
        ));
    }

    // [MOCK_HANG]: a test-only fault-injection seam (plan 0099 inc 1, O2).
    // When present, the mock BLOCKS its LLM call for a bounded duration so an
    // integration test can DROP THE HTTP REQUEST mid-run and verify that the
    // per-unit nodes already committed survive a client disconnect. The sleep
    // is bounded so a test that never drops still completes (no hang leak).
    // Scanned in `first_user` so it applies on every round of the run (the run
    // halts at the first unit boundary after the drop, so only the first
    // round's sleep elapses in the disconnect test).
    if first_user.contains("[MOCK_HANG]") {
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    }

    // `[MOCK_ECHO_SYSTEM]` — plan 0048 inc 4 (D6): a test-only seam that proves
    // the approved user background reaches the provider's System message. The
    // System message is NOT persisted to the DB (only the system prompt is
    // un-stored), so the mock is the ONLY observable for whether the background
    // reached the provider. When the first user message carries
    // `[MOCK_ECHO_SYSTEM]`, the mock echoes the received System message's text
    // back as the assistant reply — so a test that sets a sentinel background
    // via `PUT /user-background` and chats with this trigger can assert the
    // sentinel round-tripped into the provider's System message. A first-user
    // gate (scanned in `first_user`, like `[MOCK_HANG]`); it wins over the
    // shape/anthropic/native gates below. No System message present is a bug
    // (the backend always prepends one when the system prompt is non-empty) —
    // surfaced loudly, never a silent default.
    if first_user.contains("[MOCK_ECHO_SYSTEM]") || system_text.contains("[MOCK_ECHO_SYSTEM]") {
        if system_text.is_empty() {
            return Err(AppError::InternalError(anyhow::anyhow!(
                "mock [MOCK_ECHO_SYSTEM]: no System message in the LLM input"
            )));
        }
        let blocks = vec![ContentBlock::Text { text: system_text }];
        return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
    }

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
        let blocks = vec![ContentBlock::Text { text: format!("shape: {}", tokens.join(" ")) }];
        return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
    }

    // NATIVE tool-calling branch (Phase 2): when a tool set is enabled AND
    // the first user message carries one of the native-tool markers, the
    // mock drives a deterministic tool loop. `done` = the number of
    // ToolResult blocks already in the input (i.e. how many tool rounds
    // completed). This makes the mock a pure function of `messages`, so a
    // test can assert the round-trip without any real provider.
    //
    // `[MOCK_NATIVE_TOOL]` (the loop-mechanics workhorse) — drives the REAL
    // `query_sql` tool: the tests enable `query_sql`, so `tools[0]` is
    // `query_sql` and the emitted ToolUse is executed FOR REAL by the handler
    // (the result is then echoed in the final text).
    //   done == 0 -> emit one ToolUse (the first enabled tool), input
    //                {"query": <the query>}; the handler executes it and
    //                feeds the result back (a success or a failed result).
    //   done  >= 1 -> emit a final Text incorporating the LAST tool result,
    //                "poc final: <content>" — the loop terminates.
    // The marker MAY carry a query override — `[MOCK_NATIVE_TOOL: <query>]`
    // — so the TEST picks the query the model emits (the tool then runs it):
    // e.g. a write query rejected by `validate_query` → a failed
    // tool_result carrying the validation message (the failure-transport
    // tests). Absent payload (bare marker) → the default query
    // `MOCK_NATIVE_DEFAULT_QUERY` (deterministic success: it passes
    // `validate_query` and always returns "[]").
    //
    // `[MOCK_NATIVE_TOOL_MIXED]` reproduces the REAL provider shape:
    // Anthropic emits the assistant's tool_use message as a MIXED block
    // array — a text block (often an empty preamble) alongside the
    // tool_use block. The done==0 reply then carries [Text(""), ToolUse];
    // the rest of the loop is identical. (The marker is a distinct
    // literal — it does not match the bare `[MOCK_NATIVE_TOOL]`; it uses
    // the default query.)
    //
    // `[MOCK_HALLUCINATED_TOOL]`: a native tool_use for a tool NOT in the
    // offered set — the name is `poc_echo`, the deliberate "tool that no
    // longer exists" fixture (removed from the registry in plan 0069). The
    // guard transports a failed tool_result; the run ends in a final text
    // (no correction / second round).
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
                blocks.push(ContentBlock::Text { text: String::new() });
            }
            blocks.push(ContentBlock::ToolUse {
                id: "mock_tu_1".to_string(),
                name: tools[0].name.clone(),
                input: json!({ "query": native_query }),
            });
            return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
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
        blocks.push(ContentBlock::Text { text: format!("poc final: {echoed}") });
        return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
    }

    // `[MOCK_HALLUCINATED_TOOL]` — a native tool_use for a tool NOT in the
    // offered set (the name `poc_echo` is the deliberate "tool that no
    // longer exists" fixture — it is NOT in the registry after plan 0069,
    // so the guard transports a failed tool_result). Follow-up turns: a
    // final text (no correction / second round).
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
                // `poc_echo` is the deliberate removed-tool fixture (it is
                // not in the offered set), not a typo — see the doc block.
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

    // `[MOCK_CONTINUATION[: <depth>]]` — plan 0099 D6 / O3: the test-only
    // continuation-tool marker, driving the PRODUCTION continuation tool
    // `ask_calibration` (0048). Acts only when `ask_calibration` is in the
    // offered set. It emits a turn ENDING on `ask_calibration`'s tool_use —
    // a continuation pause (D4) — for `<depth>` rounds, then a terminal
    // Text once the answer(s) are in. The continue endpoint's advance loop
    // persists each such C and PAUSES (it never executes a continuation
    // tool); the next continue supplies the answer as the tool_result
    // payload, which is fed back and advances the round.
    // `ask_calibration` is `records_calibration: true`, so each answered
    // pause is recorded into `calibration_questions` by the continue path.
    //   `<depth>` (default 1) = the number of continuation pauses before the
    //   run completes — a single pause (1) or a chained one (2, 3, …).
    //   `done` = the number of ToolResult blocks already in the input. The
    //   marker emits no other tools, so `done` counts exactly the answers so
    //   far.
    //   done <  depth -> ToolUse ask_calibration { question, choices } (a
    //                    pause), id `mock_tu_<done+1>` (distinct per round).
    //   done >= depth -> final Text "mock continuation completed: <answer>".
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
                ContentBlock::ToolResult { content, .. } => Some(content.clone()),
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

    // `[MOCK_ASK_CALIBRATION[: <depth>]]` — plan 0048 inc 3a: the test-only
    // marker that drives the PRODUCTION continuation tool `ask_calibration`
    // (the mock emits an `ask_calibration` tool_use; the recorded-Q&A path is
    // exercised end-to-end through the public API). Acts only when the marker
    // is in the first user message AND `ask_calibration` is in the offered
    // set — a missing tool or an absent marker keeps the seam silent (existing
    // behavior), so it cannot fire in an unrelated test.
    //   `<depth>` (default 1) = the number of continuation pauses before the
    //   run completes. `done` = the number of ToolResult blocks already in the
    //   input (the marker emits no other tools, so it counts exactly the
    //   answers so far).
    //   done <  depth -> ToolUse ask_calibration { question, choices } (a
    //                    pause), id `mock_tu_<done+1>` (distinct per round).
    //   done >= depth -> final Text "mock ask_calibration completed: <answer>".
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
                ContentBlock::ToolResult { content, .. } => Some(content.clone()),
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

    // `[MOCK_MULTI_CALIBRATION: <n>]` — plan 0115 Inc 0 (the batched wire):
    // the test-only marker that makes the mock emit n PARALLEL
    // `ask_calibration` tool_uses in ONE round (the mock emits the PRODUCTION
    // continuation tool; the batched continue — N answers in ONE request — is
    // exercised end-to-end through the public API). Acts only when the marker
    // is in the first user message AND `ask_calibration` is in the offered
    // set — a missing tool or an absent marker keeps the seam silent
    // (existing behavior), so it cannot fire in an unrelated test.
    //   `done` = the number of ToolResult blocks already in the input (the
    //   marker emits no other tools, so it counts exactly the answers so
    //   far). The advance loop re-invokes the LLM only when the pending set
    //   is complete, so `done` is 0 or ≥ n in practice.
    //   done <  n -> n ToolUse ask_calibration { question, choices } (ONE
    //                pause, all pending), ids `mock_tu_1..n` (in order).
    //   done >= n -> final Text "mock multi ask_calibration completed:
    //                <answer 1> | <answer 2> | …" (the merged, STAMPED
    //                tool_result contents in the C's order — wire = DB).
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
                ContentBlock::ToolResult { content, .. } => Some(content.clone()),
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

    // `[MOCK_GET_QUESTION: <uuid>]` — plan 0109 inc 3 (D3): the test-only
    // marker that drives the PRODUCTION scoped getter `get_question` (the
    // mock emits a `get_question` tool_use with the marker's id; the lookup
    // is exercised end-to-end through the public API). Acts only when the
    // marker is in the first user message AND `get_question` is in the
    // offered set — a missing tool or an absent marker keeps the seam silent
    // (existing behavior), so it cannot fire in an unrelated test.
    //   `done` = the number of ToolResult blocks already in the input (the
    //   marker emits no other tools, so it counts exactly the get_question
    //   results so far).
    //   done == 0  -> ToolUse get_question { id: <uuid> }, id `mock_tu_1`.
    //   done >= 1  -> final Text "mock get_question completed: <result>" —
    //                 the result is the tool's output (the answer + metadata
    //                 JSON — plan 0118 Inc 2: no question) or the failed
    //                 tool_result's raw error text (unknown id —
    //                 the 0069 Err transport), which the test asserts on.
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

    // `[MOCK_QUERY_QUESTIONS...]` — plan 0116 D3: the test-only markers that
    // drive the PRODUCTION `query_questions` search (the mock emits a
    // `query_questions` tool_use carrying the marker's fields; the search is
    // exercised end-to-end through the public API). Acts only when the
    // marker is in the first user message AND `query_questions` is in the
    // offered set — a missing tool or an absent marker keeps the seam silent
    // (existing behavior), so it cannot fire in an unrelated test (in
    // particular, `POST /calibration/derive` offers NO tools, so these
    // markers never leak into the derive flow).
    //   Variants (payload = text after the marker prefix, up to the first `]`):
    //   `[MOCK_QUERY_QUESTIONS]`               -> {} (bare)
    //   `[MOCK_QUERY_QUESTIONS: <query>]`      -> {"query": <query>}
    //   `[MOCK_QUERY_QUESTIONS_DEEP]`          -> {"search_deep": true}
    //   `[MOCK_QUERY_QUESTIONS_DEEP: <query>]` -> {"search_deep": true, "query": <query>}
    //   `done` = the number of ToolResult blocks already in the input.
    //   done == 0  -> ToolUse query_questions (only the present fields), id `mock_tu_1`.
    //   done >= 1  -> final Text "mock query_questions completed: <result>" —
    //                 the tool's output (the `{"truncated", "limit", "questions"}`
    //                 JSON), which the test asserts on.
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

    // `[MOCK_STALE:<uuid>:<pauses>]` — plan 0099 inc 3 (D10, notice on resume):
    // the mock drives a run that FIRST reads an application (writing a
    // `@@jd-app <uuid> write observed:<rev>` staleness marker onto the resume
    // path) and THEN emits `<pauses>` chained continuation pauses
    // (ask_calibration), then a terminal Text. Acts only when the marker is
    // in the first user message AND BOTH `get_application` (the
    // marker-producing tool) AND `ask_calibration` (the continuation tool)
    // are offered — a missing tool or an absent marker keeps the seam silent
    // (existing behavior), so it cannot fire in an unrelated test.
    //
    // `done` = the number of ToolResult blocks already in the LLM input:
    //   done == 0            -> ToolUse get_application { id, take_ownership:
    //                            true } (writes the `write observed:<rev>`
    //                            marker and links the conversation to the app).
    //   done in [1..=pauses] -> ToolUse ask_calibration (a continuation
    //                            pause), id `mock_tu_<done>` (distinct per
    //                            round). `ask_calibration` has
    //                            `records_calibration: true`, so each
    //                            answered pause is recorded into
    //                            `calibration_questions`.
    //   done >= pauses + 1   -> final Text "mock stale completed: <answer>".
    //
    // The marker sits on the resume path, so the continue endpoint's D10
    // re-evaluation (compute_notice at the resume point) can observe a
    // divergence (the test bumps the application's revision while the run is
    // paused) and emit a staleness notice. A second resume against the SAME
    // revision is quiet — the first notice's `notified:<rev>` raises the
    // per-uuid notified maximum, so `db_rev > notified_rev` fails.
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

    // `[MOCK_MIXED]` — plan 0099 D4 (the mixed-turn nail-down): a C carrying
    // BOTH a continuation tool_use AND a non-continuation tool_use in one
    // round. Acts only when the marker is in the first user message AND BOTH
    // `ask_calibration` (the continuation tool) and `query_sql` (the
    // non-continuation tool) are in the offered set — a missing tool or an
    // absent marker keeps the seam silent (existing behavior). It emits ONE
    // assistant round with TWO tool_use blocks: `ask_calibration` (id
    // `mock_tu_1`, the continuation pause) and `query_sql` (id `mock_tu_2`,
    // input `{"query": <MOCK_NATIVE_DEFAULT_QUERY>}` — a deterministic
    // success, so the execution returns "[]"). `done` = the number of
    // ToolResult blocks already in the input; once BOTH results are present
    // (done >= 2 — the executed query_sql result and the continuation
    // answer) it emits the terminal Text "mock mixed turn completed". The
    // continue endpoint's advance loop executes the query_sql (D8 unit 2),
    // persists its R, and PAUSES on the still-pending continuation tool_use
    // (the D4 nail-down); the next continue supplies the answer and the
    // terminal round completes the run.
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

    // The application-tool gate group (0043 Inc 7a / 0045 / 0046 / 0077 /
    // 0078 Inc 4) — extracted to the `apps` submodule (plan 0077 pass 9):
    // it runs its nine gates in their original internal order, at this
    // chain position (after `[MOCK_MIXED]`, before `[MOCK_TOOL_EMPTY]`),
    // so global gate precedence is unchanged; `None` falls through to
    // the gates below.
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
            Some(assistant) => format!("mock llm response for user message: {user_content} [context: {assistant}]"),
            None => format!("mock llm response for user message: {user_content}"),
        },
    });
    Ok(LlmAssistantTurn::with_derived_stop_reason(blocks))
}

/// The mock's deterministic Reasoning block (the `[MOCK_REASONING]` hook,
/// plan 0052): a fixed trace text, no provider signature (the OpenAI path
/// carries none).
fn mock_reasoning_block() -> ContentBlock {
    ContentBlock::Reasoning { text: "mock reasoning trace".to_string(), signature: None }
}

/// The contents of every ToolResult block in `messages`, in order (plan
/// 0045 mock gates; used by the `[MOCK_STALE]` gate here and by the
/// application-tool gates in the `apps` submodule).
fn tool_result_contents(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .flat_map(|m| m.content.iter())
        .filter_map(|b| match b {
            ContentBlock::ToolResult { content, .. } => Some(content.clone()),
            _ => None,
        })
        .collect()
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
                    // Signature round-trips visibly: r(sig=<sig>) / r(sig=-).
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

    // The real parser reads the top-level `content` array AND the `stop_reason`
    // field (plan 0099 D13). The fake endpoint's turn is always text-only (a
    // thinking block, when emitted, plus a text block — never a `tool_use`),
    // so it is a terminal A node and carries the default reason, `end_turn`.
    // (A NULL here would trip the role-based CHECK and the run loop would
    // error loudly — the parser surfaces a missing field as `None`.)
    Ok(json!({ "content": blocks, "stop_reason": "end_turn" }))
}
