//! The application-tool mock gates: the `[MOCK_APP_*]` + `[MOCK_QUERY_SQL]`
//! group of `mock_call`'s gate chain (extracted in plan 0077 pass 9).
//! `apps_gate` runs the nine gates in their original internal order and
//! returns `Some(turn)` when one matched, `Ok(None)` to fall through —
//! `mock_call` stays the dispatcher and calls this once, between its
//! `[MOCK_MIXED]` and `[MOCK_TOOL_EMPTY]` gates, so the global gate
//! precedence is unchanged.
//!
//! Marker protocol (moved verbatim from `mock_call`'s doc):
//!
//! `[MOCK_APP_REFETCH: <uuid1>[, <uuid2>...]]` (0043 Inc 7a): the mock
//! re-fetches stale applications — a pure function of `messages` + the
//! offered `tools`. It acts only when `get_application` is in the offered
//! set (else it falls through). Per uuid: `notified_rev` is the max
//! `notified:<n>` across `@@jd-app <u> notice …` lines in Text blocks (any
//! role); `read_rev` is the max `observed:<r>` across `@@jd-app <u> read
//! observed:<r>` lines in ToolResult contents (both default 0). The fetch
//! set is { u : notified_rev > read_rev OR read_rev == 0 } in marker order;
//! non-empty -> one ToolUse per uuid (ids mock_tu_1, mock_tu_2, …, name
//! get_application, input {"id": u}); empty -> the terminal text "app data
//! is up to date". A Reasoning block is prepended when `reasoning` (the
//! native-branch convention). The branch runs after
//! `[MOCK_HALLUCINATED_TOOL]` and before `[MOCK_TOOL_EMPTY]`.
//!
//! `[MOCK_APP_UPDATE: <uuid>]` (0078 Inc 4): the mock drives an
//! `update_application` write against the staleness guard — a pure
//! function of `messages` + the offered `tools`, mirroring
//! `[MOCK_APP_REFETCH:]`. It acts only when `update_application` is in
//! the offered set (else it falls through). `read` is the max `observed`
//! across `@@jd-app <u> read observed:<r>` lines in ToolResult contents;
//! `notified` is the max `notified` across `@@jd-app <u> notice …` lines
//! in Text blocks; `write` is the max `observed` across `@@jd-app <u>
//! write observed:<w>` lines in ToolResult contents (all default 0);
//! `blocked` when a ToolResult carries the guard's failure text
//! ("Application <u> changed since you last saw it"). Behavior:
//!   blocked              -> terminal text "mock app update: run ended
//!                            (write was blocked)"
//!   read == 0            -> ToolUse get_application {"id": u} (observe
//!                            first — the guard's re-fetch-first contract)
//!   notified > read      -> with a `[MOCK_APP_REFETCH:]` marker also
//!                            present: fall through to that gate (the
//!                            re-fetch runs first, then the fresh branch
//!                            below writes); without it: ToolUse
//!                            update_application — the BLIND write the
//!                            guard must block
//!   fresh + noticed +    -> ToolUse update_application {"id": u,
//!   write < read           "fields": {"score": 12}} — the guard-passing
//!                            write after a re-fetch
//!   otherwise            -> fall through (the REFETCH gate's "app data
//!                            is up to date", or the plain echo when no
//!                            REFETCH marker is present)
//! A Reasoning block is prepended when `reasoning` (the
//! native-branch convention). The branch runs after
//! `[MOCK_HALLUCINATED_TOOL]` and before `[MOCK_APP_REFETCH:]`.
//!
//! `[MOCK_APP_QUERY: <json>]` (0077): the mock drives a
//! `query_applications` native tool call — a pure function of `messages` +
//! the offered `tools`, mirroring `[MOCK_APP_REFETCH:]`. It acts only when
//! `query_applications` is in the offered set (else it falls through) AND
//! the first user message carries the gate with a non-empty payload. Two
//! calls per round (the native-branch convention): when no ToolResult block
//! is present yet it emits one ToolUse (id mock_tu_1, name
//! query_applications, input {"filters": <payload>}); once a ToolResult is
//! present it emits the terminal text echoing the last result. The payload
//! (the text after the colon, up to the first `]`) is the filter object,
//! passed through VERBATIM as `filters`. Unparseable JSON is a loud internal
//! error — the raw payload and the parse error are surfaced (no default, no
//! fallback, no generic message). A Reasoning block is prepended when
//! `reasoning`. The branch runs after `[MOCK_APP_REFETCH:]` and before
//! `[MOCK_TOOL_EMPTY]`.
//!
//! 0045 gates (all run after `[MOCK_APP_QUERY:]` and before
//! `[MOCK_TOOL_EMPTY]`; all prepend a Reasoning block when `reasoning`;
//! "turn start" means the latest User message carrying a Text block has no
//! ToolResult block after it — the first LLM call of a chat turn or branch
//! run):
//!
//! `[MOCK_APP_CREATE:]`: acts when `create_application` is offered. No
//! ToolResult yet -> ToolUse create_application {"fields": {"company":
//! "Mock Co"}}; a ToolResult present -> the terminal "mock app create: run
//! ended".
//!
//! `[MOCK_APP_TOUCH: <uuid>]`: acts when BOTH `get_application` and
//! `update_application` are offered. Turn start -> ToolUse get_application
//! {"id": u}; a `@@jd-app u read` marker with no `@@jd-app u write` marker
//! -> ToolUse update_application {"id": u, "fields": {"score": 12}};
//! otherwise the terminal "mock app touch: run ended".
//!
//! `[MOCK_APP_TAKE: <uuid>]`: acts when `get_application` is offered. Turn
//! start -> ToolUse get_application {"id": u, "take_ownership": true} (a
//! `write` marker — the take_ownership claim); exactly one `@@jd-app u
//! write` marker line AND `update_application` offered -> ToolUse
//! update_application {"id": u, "fields": {"score": 12}} — the write guard
//! must pass off the take marker alone (no re-get); otherwise the terminal
//! "mock app take: run ended".
//!
//! `[MOCK_APP_RETAKE: <uuid>]`: acts when `get_application` is offered.
//! Turn start -> ToolUse get_application {"id": u, "take_ownership": true}
//! (one touch per turn — a re-touch after a soft-unlink re-links);
//! otherwise the terminal "mock app retake: run ended".
//!
//! `[MOCK_APP_QUERY_LINKED:]`: acts when `query_applications` is offered.
//! No ToolResult yet -> ToolUse query_applications {"filters": {},
//! "linked_only": true} (empty filters are legal in linked_only mode); a
//! ToolResult present -> the terminal text echoing the last result ("mock
//! app query result: …").

use serde_json::json;

use crate::content::ContentBlock;
use crate::error::AppError;
use crate::llm::{LlmAssistantTurn, Message, MessageRole};
use crate::tools::ToolSpec;

use super::{mock_reasoning_block, tool_result_contents};

/// The application-tool gate group (plan 0077 pass 9): runs the nine
/// `[MOCK_APP_*]` + `[MOCK_QUERY_SQL]` gates in their original internal
/// precedence order — APP_UPDATE, APP_REFETCH, APP_QUERY, QUERY_SQL,
/// APP_CREATE, APP_TOUCH, APP_TAKE, APP_RETAKE, APP_QUERY_LINKED — and
/// returns `Some(turn)` when a gate matched, `Ok(None)` to fall through.
/// `mock_call` invokes this exactly once, between its `[MOCK_MIXED]` gate
/// and its `[MOCK_TOOL_EMPTY]` gate, so the global gate precedence is
/// preserved verbatim.
pub(crate) async fn apps_gate(
    messages: &[Message],
    tools: &[ToolSpec],
    reasoning: bool,
    first_user: &str,
) -> Result<Option<LlmAssistantTurn>, AppError> {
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
                    return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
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
                    return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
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
                    return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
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
                return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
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
                    return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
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
                return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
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
                    return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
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
                return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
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
        return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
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
                return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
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
                return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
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
                return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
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
        return Ok(Some(LlmAssistantTurn::with_derived_stop_reason(blocks)));
    }

    Ok(None)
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
