//! The deterministic mock provider: a pure function of `messages` (and the
//! offered `tools`) — no HTTP call. The full test-marker protocol contract is
//! documented on `mock_call`.

use serde_json::json;

use crate::content::ContentBlock;
use crate::error::AppError;
use crate::tools::ToolSpec;

use super::anthropic::{anthropic_body, parse_anthropic_response};
use super::{LlmAssistantTurn, Message, MessageRole};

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
/// `[MOCK_APP_REFETCH: <uuid1>[, <uuid2>...]]` (0043 Inc 7a): the mock
/// re-fetches stale applications — a pure function of `messages` + the
/// offered `tools`. It acts only when `get_application` is in the offered
/// set (else it falls through). Per uuid: `notified_rev` is the max
/// `notified:<n>` across `@@jd-app <u> notice …` lines in Text blocks (any
/// role); `read_rev` is the max `observed:<r>` across `@@jd-app <u> read
/// observed:<r>` lines in ToolResult contents (both default 0). The fetch
/// set is { u : notified_rev > read_rev OR read_rev == 0 } in marker order;
/// non-empty -> one ToolUse per uuid (ids mock_tu_1, mock_tu_2, …, name
/// get_application, input {"id": u}); empty -> the terminal text "app data
/// is up to date". A Reasoning block is prepended when `reasoning` (the
/// native-branch convention). The branch runs after
/// `[MOCK_HALLUCINATED_TOOL]` and before `[MOCK_TOOL_EMPTY]`.
///
/// `[MOCK_APP_UPDATE: <uuid>]` (0078 Inc 4): the mock drives an
/// `update_application` write against the staleness guard — a pure
/// function of `messages` + the offered `tools`, mirroring
/// `[MOCK_APP_REFETCH:]`. It acts only when `update_application` is in
/// the offered set (else it falls through). `read` is the max `observed`
/// across `@@jd-app <u> read observed:<r>` lines in ToolResult contents;
/// `notified` is the max `notified` across `@@jd-app <u> notice …` lines
/// in Text blocks; `write` is the max `observed` across `@@jd-app <u>
/// write observed:<w>` lines in ToolResult contents (all default 0);
/// `blocked` when a ToolResult carries the guard's failure text
/// ("Application <u> changed since you last saw it"). Behavior:
///   blocked              -> terminal text "mock app update: run ended
///                            (write was blocked)"
///   read == 0            -> ToolUse get_application {"id": u} (observe
///                            first — the guard's re-fetch-first contract)
///   notified > read      -> with a `[MOCK_APP_REFETCH:]` marker also
///                            present: fall through to that gate (the
///                            re-fetch runs first, then the fresh branch
///                            below writes); without it: ToolUse
///                            update_application — the BLIND write the
///                            guard must block
///   fresh + noticed +    -> ToolUse update_application {"id": u,
///   write < read           "fields": {"score": 12}} — the guard-passing
///                            write after a re-fetch
///   otherwise            -> fall through (the REFETCH gate's "app data
///                            is up to date", or the plain echo when no
///                            REFETCH marker is present)
/// A Reasoning block is prepended when `reasoning` (the
/// native-branch convention). The branch runs after
/// `[MOCK_HALLUCINATED_TOOL]` and before `[MOCK_APP_REFETCH:]`.
///
/// `[MOCK_APP_QUERY: <json>]` (0077): the mock drives a
/// `query_applications` native tool call — a pure function of `messages` +
/// the offered `tools`, mirroring `[MOCK_APP_REFETCH:]`. It acts only when
/// `query_applications` is in the offered set (else it falls through) AND
/// the first user message carries the gate with a non-empty payload. Two
/// calls per round (the native-branch convention): when no ToolResult block
/// is present yet it emits one ToolUse (id mock_tu_1, name
/// query_applications, input {"filters": <payload>}); once a ToolResult is
/// present it emits the terminal text echoing the last result. The payload
/// (the text after the colon, up to the first `]`) is the filter object,
/// passed through VERBATIM as `filters`. Unparseable JSON is a loud internal
/// error — the raw payload and the parse error are surfaced (no default, no
/// fallback, no generic message). A Reasoning block is prepended when
/// `reasoning`. The branch runs after `[MOCK_APP_REFETCH:]` and before
/// `[MOCK_TOOL_EMPTY]`.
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
///
/// 0045 gates (all run after `[MOCK_APP_QUERY:]` and before
/// `[MOCK_TOOL_EMPTY]`; all prepend a Reasoning block when `reasoning`;
/// "turn start" means the latest User message carrying a Text block has no
/// ToolResult block after it — the first LLM call of a chat turn or branch
/// run):
///
/// `[MOCK_APP_CREATE:]`: acts when `create_application` is offered. No
/// ToolResult yet -> ToolUse create_application {"fields": {"company":
/// "Mock Co"}}; a ToolResult present -> the terminal "mock app create: run
/// ended".
///
/// `[MOCK_APP_TOUCH: <uuid>]`: acts when BOTH `get_application` and
/// `update_application` are offered. Turn start -> ToolUse get_application
/// {"id": u}; a `@@jd-app u read` marker with no `@@jd-app u write` marker
/// -> ToolUse update_application {"id": u, "fields": {"score": 12}};
/// otherwise the terminal "mock app touch: run ended".
///
/// `[MOCK_APP_TAKE: <uuid>]`: acts when `get_application` is offered. Turn
/// start -> ToolUse get_application {"id": u, "take_ownership": true} (a
/// `write` marker — the take_ownership claim); exactly one `@@jd-app u
/// write` marker line AND `update_application` offered -> ToolUse
/// update_application {"id": u, "fields": {"score": 12}} — the write guard
/// must pass off the take marker alone (no re-get); otherwise the terminal
/// "mock app take: run ended".
///
/// `[MOCK_APP_RETAKE: <uuid>]`: acts when `get_application` is offered.
/// Turn start -> ToolUse get_application {"id": u, "take_ownership": true}
/// (one touch per turn — a re-touch after a soft-unlink re-links);
/// otherwise the terminal "mock app retake: run ended".
///
/// `[MOCK_APP_QUERY_LINKED:]`: acts when `query_applications` is offered.
/// No ToolResult yet -> ToolUse query_applications {"filters": {},
/// "linked_only": true} (empty filters are legal in linked_only mode); a
/// ToolResult present -> the terminal text echoing the last result ("mock
/// app query result: …").
pub(crate) async fn mock_call(
    model: &str,
    messages: &[Message],
    tools: &[ToolSpec],
    generate_reasoning: bool,
) -> Result<LlmAssistantTurn, AppError> {
    let first_user =
        messages.iter().find(|m| matches!(m.role, MessageRole::User)).map(|m| m.text()).unwrap_or_default();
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
    if first_user.contains("[MOCK_ECHO_SYSTEM]") {
        let system_text = match messages.iter().find(|m| matches!(m.role, MessageRole::System)) {
            Some(m) => m.text(),
            None => {
                return Err(AppError::InternalError(anyhow::anyhow!(
                    "mock [MOCK_ECHO_SYSTEM]: no System message in the LLM input"
                )))
            }
        };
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
                input: json!({ "code": native_code }),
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
            return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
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
            return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
        }
        let mut blocks: Vec<ContentBlock> = Vec::new();
        if reasoning {
            blocks.push(mock_reasoning_block());
        }
        blocks.push(ContentBlock::Text { text: "lock open (mock solved it)".to_string() });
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
    // continuation-tool marker. Acts only when the test-only continuation
    // tool `mock_calibrate` is in the offered set. It emits a turn ENDING on
    // `mock_calibrate`'s tool_use — a continuation pause (D4) — for `<depth>`
    // rounds, then a terminal Text once the answer(s) are in. The continue
    // endpoint's advance loop persists each such C and PAUSES (it never
    // executes a continuation tool); the next continue supplies the answer as
    // the tool_result payload, which is fed back and advances the round.
    //   `<depth>` (default 1) = the number of continuation pauses before the
    //   run completes — a single pause (1) or a chained one (2, 3, …).
    //   `done` = the number of ToolResult blocks already in the input. The
    //   marker emits no other tools, so `done` counts exactly the answers so
    //   far.
    //   done <  depth -> ToolUse mock_calibrate { question } (a pause), id
    //                    `mock_tu_<done+1>` (distinct per round, like
    //                    [MOCK_PUZZLE]).
    //   done >= depth -> final Text "mock continuation completed: <answer>".
    let cont = first_user.contains("[MOCK_CONTINUATION]") || first_user.contains("[MOCK_CONTINUATION:");
    if tools.iter().any(|t| t.name == "mock_calibrate") && cont {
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
                name: "mock_calibrate".to_string(),
                input: json!({ "question": format!("mock continuation question (pause {}/{} of the run)", done + 1, depth) }),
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

    // `[MOCK_STALE:<uuid>:<pauses>]` — plan 0099 inc 3 (D10, notice on resume):
    // the mock drives a run that FIRST reads an application (writing a
    // `@@jd-app <uuid> write observed:<rev>` staleness marker onto the resume
    // path) and THEN emits `<pauses>` chained continuation pauses
    // (mock_calibrate), then a terminal Text. Acts only when the marker is in
    // the first user message AND BOTH `get_application` (the marker-producing
    // tool) AND `mock_calibrate` (the continuation tool) are offered — a
    // missing tool or an absent marker keeps the seam silent (existing
    // behavior), so it cannot fire in an unrelated test.
    //
    // `done` = the number of ToolResult blocks already in the LLM input:
    //   done == 0            -> ToolUse get_application { id, take_ownership:
    //                            true } (writes the `write observed:<rev>`
    //                            marker and links the conversation to the app).
    //   done in [1..=pauses] -> ToolUse mock_calibrate (a continuation pause),
    //                            id `mock_tu_<done>` (distinct per round).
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
        && tools.iter().any(|t| t.name == "mock_calibrate")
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
                name: "mock_calibrate".to_string(),
                input: json!({ "question": format!("mock stale continuation question (pause {done}/{pauses})") }),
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
    // `mock_calibrate` (the continuation tool) and `puzzle` (the
    // non-continuation tool) are in the offered set — a missing tool or an
    // absent marker keeps the seam silent (existing behavior). It emits ONE
    // assistant round with TWO tool_use blocks: `mock_calibrate` (id
    // `mock_tu_1`, the continuation pause) and `puzzle` (id `mock_tu_2`, input
    // `{"code": "P0C9"}` — the correct code, so the execution succeeds with
    // "lock open"). `done` = the number of ToolResult blocks already in the
    // input; once BOTH results are present (done >= 2 — the executed puzzle
    // result and the continuation answer) it emits the terminal Text "mock
    // mixed turn completed". The continue endpoint's advance loop executes
    // the puzzle (D8 unit 2), persists its R, and PAUSES on the still-pending
    // continuation tool_use (the D4 nail-down); the next continue supplies
    // the answer and the terminal round completes the run.
    if first_user.contains("[MOCK_MIXED]")
        && tools.iter().any(|t| t.name == "mock_calibrate")
        && tools.iter().any(|t| t.name == "puzzle")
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
                name: "mock_calibrate".to_string(),
                input: json!({ "question": "mock mixed-turn continuation question" }),
            });
            blocks.push(ContentBlock::ToolUse {
                id: "mock_tu_2".to_string(),
                name: "puzzle".to_string(),
                input: json!({ "code": "P0C9" }),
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
                        ContentBlock::ToolResult { content, .. } => Some(content.as_str()),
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
                    ContentBlock::ToolResult { content, .. } => {
                        content.contains(&format!("Application {uuid} changed since you last saw it"))
                    }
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
                    return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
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
                    return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
                }
                // Stale: with a REFETCH marker present, fall through to
                // that gate (the re-fetch runs first, then the fresh
                // branch below writes); without it, the model writes
                // BLIND — the guard must block. Fresh + noticed + no
                // write marker at or above the current read: the
                // guard-passing write after a re-fetch.
                let blind = notified_rev > read_rev && !first_user.contains("[MOCK_APP_REFETCH:");
                let fresh_write = notified_rev > 0 && notified_rev <= read_rev && write_rev < read_rev;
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
                    return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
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
                                ContentBlock::ToolResult { content, .. } => Some(content.as_str()),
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
                return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
            }
        }
    }

    // `[MOCK_APP_QUERY: <json>]` — 0077: the mock drives a
    // `query_applications` native tool call (see the doc block above). A
    // pure function of `messages` + the offered `tools`: it acts only when
    // `query_applications` is offered AND the first user message carries
    // the gate with a non-empty payload. Two calls per round (the
    // native-branch convention): no ToolResult yet -> emit the ToolUse; a
    // ToolResult present -> emit the terminal text echoing the last result.
    // The payload (after the colon, up to the first `]`) is the filter
    // object, passed through VERBATIM as the tool's `filters` value.
    // Unparseable JSON fails loudly — the raw payload and parse error are
    // surfaced (no default, no fallback, no generic message).
    if tools.iter().any(|t| t.name == "query_applications") {
        if let Some(after) = first_user.split("[MOCK_APP_QUERY:").nth(1) {
            let payload = after.split(']').next().unwrap_or_default().trim().to_string();
            if !payload.is_empty() {
                let tool_result_contents: Vec<String> = messages
                    .iter()
                    .flat_map(|m| m.content.iter())
                    .filter_map(|b| match b {
                        ContentBlock::ToolResult { content, .. } => Some(content.clone()),
                        _ => None,
                    })
                    .collect();
                if tool_result_contents.is_empty() {
                    // First call: drive the native tool. The payload is the
                    // filter object, passed through VERBATIM as `filters`.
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
                    return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
                }
                // Second call: a ToolResult is present -> the terminal text.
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
                return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
            }
        }
    }

    // `[MOCK_QUERY_SQL: <query>]` — 0046: the mock drives a `query_sql`
    // native tool call (see the doc block above). A pure function of `messages`
    // + the offered `tools`: it acts only when `query_sql` is offered AND the
    // first user message carries the gate with a non-empty payload. Two calls
    // per round (the native-branch convention): no ToolResult yet -> emit the
    // ToolUse; a ToolResult present -> emit the terminal text echoing the last
    // result. The payload (after the colon, up to the first `]`) is a raw SQL
    // string, passed through VERBATIM as the tool's `query` value (NO JSON
    // parse — the query is plain text, not a JSON object). Test queries must
    // not contain `]`.
    if tools.iter().any(|t| t.name == "query_sql") {
        if let Some(after) = first_user.split("[MOCK_QUERY_SQL:").nth(1) {
            let payload = after.split(']').next().unwrap_or_default().trim().to_string();
            if !payload.is_empty() {
                let tool_result_contents: Vec<String> = messages
                    .iter()
                    .flat_map(|m| m.content.iter())
                    .filter_map(|b| match b {
                        ContentBlock::ToolResult { content, .. } => Some(content.clone()),
                        _ => None,
                    })
                    .collect();
                if tool_result_contents.is_empty() {
                    // First call: drive the native tool. The payload is the raw
                    // SQL query, passed through VERBATIM as `query`.
                    let mut blocks: Vec<ContentBlock> = Vec::new();
                    if reasoning {
                        blocks.push(mock_reasoning_block());
                    }
                    blocks.push(ContentBlock::ToolUse {
                        id: "mock_tu_1".to_string(),
                        name: "query_sql".to_string(),
                        input: json!({ "query": payload }),
                    });
                    return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
                }
                // Second call: a ToolResult is present -> the terminal text.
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
                return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
            }
        }
    }

    // `[MOCK_APP_CREATE:]` — 0045: the mock drives a `create_application`
    // native tool call (see the doc block above). A pure function of
    // `messages` + the offered `tools`: it acts only when
    // `create_application` is in the offered set (else it falls through).
    // No ToolResult block yet -> emit the ToolUse; a ToolResult present ->
    // the terminal text (one create per run).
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
                input: json!({ "fields": { "company": "Mock Co" } }),
            });
        } else {
            blocks.push(ContentBlock::Text { text: "mock app create: run ended".to_string() });
        }
        return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
    }

    // `[MOCK_APP_TOUCH: <uuid>]` — 0045: the mock drives a get-then-update
    // pair against one application (the update arm's auto-link, test 2). It
    // acts only when BOTH `get_application` and `update_application` are in
    // the offered set (else it falls through). Turn start -> get; a
    // `read` marker for the uuid with no `write` marker yet -> update;
    // otherwise the terminal text.
    if tools.iter().any(|t| t.name == "get_application") && tools.iter().any(|t| t.name == "update_application") {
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
                        name: "update_application".to_string(),
                        input: json!({ "id": uuid, "fields": { "score": 12 } }),
                    });
                } else {
                    blocks.push(ContentBlock::Text { text: "mock app touch: run ended".to_string() });
                }
                return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
            }
        }
    }

    // `[MOCK_APP_TAKE: <uuid>]` — 0045: the mock drives a take_ownership get
    // and the update it unlocks (test 3: the take's `write` marker satisfies
    // the staleness write guard — no re-get needed). It acts only when
    // `get_application` is in the offered set (else it falls through). Turn
    // start -> the take_ownership get; exactly one `write` marker line for
    // the uuid AND `update_application` offered -> the update (a second
    // `write` line — the update's own marker — lands the run in the
    // terminal); otherwise the terminal text.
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
                    && tools.iter().any(|t| t.name == "update_application")
                {
                    blocks.push(ContentBlock::ToolUse {
                        id: "mock_tu_2".to_string(),
                        name: "update_application".to_string(),
                        input: json!({ "id": uuid, "fields": { "score": 12 } }),
                    });
                } else {
                    blocks.push(ContentBlock::Text { text: "mock app take: run ended".to_string() });
                }
                return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
            }
        }
    }

    // `[MOCK_APP_RETAKE: <uuid>]` — 0045: the mock re-touches one
    // application with a take_ownership get on every turn (test 6: a soft-
    // unlink is reversed by the next touch). It acts only when
    // `get_application` is in the offered set (else it falls through). Turn
    // start -> the take_ownership get (one touch per turn); otherwise the
    // terminal text (the run ends after the tool result).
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
                return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
            }
        }
    }

    // `[MOCK_APP_QUERY_LINKED:]` — 0045: the mock drives a
    // `query_applications` call in `linked_only` mode (test 4: empty
    // filters are legal there, and the result set is exactly the
    // conversation's linked applications). It acts only when
    // `query_applications` is in the offered set (else it falls through).
    // No ToolResult yet -> emit the ToolUse; a ToolResult present -> the
    // terminal text echoing the last result.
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
        return Ok(LlmAssistantTurn::with_derived_stop_reason(blocks));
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
        let idx = rest.find(&field_marker)?;
        let token: String = rest[idx + field_marker.len()..].chars().take_while(|c| !c.is_whitespace()).collect();
        return token.parse::<i64>().ok();
    }
    None
}

/// The contents of every ToolResult block in `messages`, in order (plan
/// 0045 mock gates).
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

/// Whether the latest User message carrying a Text block has no ToolResult
/// block after it (plan 0045 mock gates): true at the start of a turn (the
/// first LLM call of a chat turn or branch run), false once a tool result
/// has landed in this round. `false` when no such user message exists — a
/// loud miss for a gate that should have fired, never a guess.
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

/// Count `@@jd-app <uuid> <kind>` marker lines across `fragments` (plan
/// 0045 mock gates): a line-by-line prefix match on the marker grammar's
/// first three tokens — a marker line always carries an `observed:` field,
/// so the prefix is the complete existence test.
fn marker_lines(fragments: &[String], uuid: &str, kind: &str) -> usize {
    let prefix = format!("@@jd-app {uuid} {kind} ");
    fragments.iter().flat_map(|f| f.lines()).filter(|line| line.starts_with(prefix.as_str())).count()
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 0043 Inc 7a: the extractor pulls the `notified` value out of a notice
    /// line (the line also carries `observed` — the field argument selects).
    #[test]
    fn parse_marker_field_extracts_notified_from_notice_line() {
        let line = "@@jd-app 11111111-2222-3333-4444-555555555555 notice observed:1 notified:2";
        assert_eq!(
            parse_marker_field(line, "11111111-2222-3333-4444-555555555555", "notice", "notified"),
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
