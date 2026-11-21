//! Mock `[MOCK_*]` wire-marker builders (plan 0134 I9).
//!
//! One builder per `[MOCK_*]` stem, each returning the EXACT bare wire marker as a
//! `String`. The marker text is what lands verbatim in the DB `content` column / HTTP
//! body — the wire invariant. The mock provider scans `first_user` for these tokens
//! (`src/llm/mock.rs`, `src/llm/mock/apps.rs`), and `parse_force_staleness` reads
//! `[MOCK_FORCE_STALENESS:…]` from history (`src/staleness.rs`).
//!
//! Centralizing the spelling traps here (colon-in-literal, no-space-after-colon,
//! space-after-colon, two-colon) removes the hand-rolled literals scattered across the
//! suite. Every builder was verified against the parse code, not the plan or census
//! notes: where a note and the parser disagreed, the parser won.

/// Reasoning seam: the mock emits a reasoning block before its text.
pub fn reasoning() -> String {
    "[MOCK_REASONING]".to_string()
}

/// Truncation seam (`stop_reason:"max_tokens"`): `n` expected truncated turns (payload
/// is trimmed by the mock, so the value is parsed leniently).
pub fn trunc(n: usize) -> String {
    format!("[MOCK_TRUNC:{n}]")
}

/// Length-truncation seam (`stop_reason:"length"`): `n` expected truncated turns.
pub fn trunc_len(n: usize) -> String {
    format!("[MOCK_TRUNC_LEN:{n}]")
}

/// Provider-error seam: the mock rejects the request with a `BadGateway`.
pub fn error() -> String {
    "[MOCK_ERROR]".to_string()
}

/// Hang seam: the mock sleeps 3 s before responding.
pub fn hang() -> String {
    "[MOCK_HANG]".to_string()
}

/// Echo-system seam: the mock echoes the System message text as its reply.
pub fn echo_system() -> String {
    "[MOCK_ECHO_SYSTEM]".to_string()
}

/// Anthropic routing seam: the mock routes the call to its anthropic endpoint.
pub fn anthropic() -> String {
    "[MOCK_ANTHROPIC]".to_string()
}

/// Shape marker: the mock reports the content-kind shape of every message in the input.
pub fn shape() -> String {
    "[MOCK_SHAPE]".to_string()
}

/// Native-tool seam: `None` = the mock's default query, `Some(sql)` = an explicit query.
/// (The bare stem and the colon form are distinct gates in the parser.)
pub fn native_tool(sql: Option<&str>) -> String {
    match sql {
        Some(sql) => format!("[MOCK_NATIVE_TOOL:{sql}]"),
        None => "[MOCK_NATIVE_TOOL]".to_string(),
    }
}

/// Native-tool mixed seam: a distinct stem emitting an empty text block plus a tool use.
pub fn native_tool_mixed() -> String {
    "[MOCK_NATIVE_TOOL_MIXED]".to_string()
}

/// Hallucinated-tool seam: the mock emits a tool call outside the allowlist.
pub fn hallucinated_tool() -> String {
    "[MOCK_HALLUCINATED_TOOL]".to_string()
}

/// Continuation seam: `None` = depth 1, `Some(depth)` = `depth` calibration pauses.
/// (No space after the colon — the parser trims either way.)
pub fn continuation(depth: Option<u32>) -> String {
    match depth {
        Some(depth) => format!("[MOCK_CONTINUATION:{depth}]"),
        None => "[MOCK_CONTINUATION]".to_string(),
    }
}

/// Ask-calibration seam: `None` = depth 1, `Some(depth)` = `depth` calibration pauses.
///
/// Space after the colon matches the dominant test spelling (`[MOCK_ASK_CALIBRATION: 2]`).
/// The parser trims the space, so the no-space form parses identically — the space is
/// tolerated, not required.
pub fn ask_calibration(depth: Option<u32>) -> String {
    match depth {
        Some(depth) => format!("[MOCK_ASK_CALIBRATION: {depth}]"),
        None => "[MOCK_ASK_CALIBRATION]".to_string(),
    }
}

/// Multi-calibration seam: `n` calibration questions in a single assistant turn. The
/// colon is load-bearing — the bare `[MOCK_MULTI_CALIBRATION]` stem is not parsed.
pub fn multi_calibration(n: u32) -> String {
    format!("[MOCK_MULTI_CALIBRATION:{n}]")
}

/// Get-question seam: no space after the colon (the parser trims either way, but this
/// matches the existing test spelling).
pub fn get_question(uuid: &str) -> String {
    format!("[MOCK_GET_QUESTION:{uuid}]")
}

/// Query-questions seam: `None` = no query, `Some(q)` = a query. Space after the colon
/// matches the dominant test spelling; the parser trims it.
pub fn query_questions(q: Option<&str>) -> String {
    match q {
        Some(q) => format!("[MOCK_QUERY_QUESTIONS: {q}]"),
        None => "[MOCK_QUERY_QUESTIONS]".to_string(),
    }
}

/// Deep query-questions seam — the `[MOCK_QUERY_QUESTIONS_DEEP]` spelling the plan never
/// named (census-added). `None` = no query, `Some(q)` = a query. Space after the colon
/// matches the dominant test spelling; the parser trims it.
pub fn query_questions_deep(q: Option<&str>) -> String {
    match q {
        Some(q) => format!("[MOCK_QUERY_QUESTIONS_DEEP: {q}]"),
        None => "[MOCK_QUERY_QUESTIONS_DEEP]".to_string(),
    }
}

/// Stale-application seam: two-colon payload `[MOCK_STALE:<uuid>:<pauses>]`.
///
/// The parser REQUIRES the second colon: a single-colon `[MOCK_STALE:<uuid>]` splits to
/// an empty uuid and is rejected as malformed. `pauses` defaults to 1 (`None`) — the
/// parser's own default — so the builder never emits the malformed single-colon form.
pub fn stale(uuid: &str, pauses: Option<u32>) -> String {
    format!("[MOCK_STALE:{uuid}:{}]", pauses.unwrap_or(1))
}

/// Mixed-turn seam: a distinct stem mixing a calibration pause with a `query_sql` call.
pub fn mixed() -> String {
    "[MOCK_MIXED]".to_string()
}

/// Empty-tool seam: the mock emits an empty `query_sql` tool call.
///
/// Full-surface per plan 0134 I9 user override; no current test consumer.
#[allow(dead_code)]
pub fn tool_empty() -> String {
    "[MOCK_TOOL_EMPTY]".to_string()
}

/// Unknown-tool seam: the mock emits a `fetch_web` tool call.
///
/// Full-surface per plan 0134 I9 user override; no current test consumer.
#[allow(dead_code)]
pub fn tool_unknown() -> String {
    "[MOCK_TOOL_UNKNOWN]".to_string()
}

/// Multi-tool-call seam: `|`-separated `query_sql` steps, one emitted per assistant turn.
///
/// Full-surface per plan 0134 I9 user override; no current test consumer.
#[allow(dead_code)]
pub fn tools(sqls: &[&str]) -> String {
    format!("[MOCK_TOOLS:{}]", sqls.join("|"))
}

/// Redacted-thinking seam (anthropic endpoint only).
pub fn redacted() -> String {
    "[MOCK_REDACTED]".to_string()
}

/// App-update seam: an `update_application` write against `uuid`.
pub fn app_update(uuid: &str) -> String {
    format!("[MOCK_APP_UPDATE:{uuid}]")
}

/// App-refetch seam: a comma list of application uuids to refetch.
pub fn app_refetch(uuids: &[&str]) -> String {
    format!("[MOCK_APP_REFETCH:{}]", uuids.join(","))
}

/// App-query seam: a JSON filters payload (validated as JSON by the mock).
pub fn app_query(json: &str) -> String {
    format!("[MOCK_APP_QUERY:{json}]")
}

/// Query-sql seam: an explicit `query_sql` query.
pub fn query_sql(query: &str) -> String {
    format!("[MOCK_QUERY_SQL:{query}]")
}

/// App-create seam: the colon is part of the literal (the bare `[MOCK_APP_CREATE]` is not
/// parsed — the parser gates on `contains("[MOCK_APP_CREATE:]")`).
pub fn app_create() -> String {
    "[MOCK_APP_CREATE:]".to_string()
}

/// App-touch seam: a read-then-write touch against `uuid`.
pub fn app_touch(uuid: &str) -> String {
    format!("[MOCK_APP_TOUCH:{uuid}]")
}

/// App-take seam: a `take_ownership` read against `uuid`.
pub fn app_take(uuid: &str) -> String {
    format!("[MOCK_APP_TAKE:{uuid}]")
}

/// App-retake seam: a repeated `take_ownership` read against `uuid`.
pub fn app_retake(uuid: &str) -> String {
    format!("[MOCK_APP_RETAKE:{uuid}]")
}

/// App-query-linked seam: the colon is part of the literal (the bare
/// `[MOCK_APP_QUERY_LINKED]` is not parsed — the parser gates on
/// `contains("[MOCK_APP_QUERY_LINKED:]")`).
pub fn app_query_linked() -> String {
    "[MOCK_APP_QUERY_LINKED:]".to_string()
}

/// Force-staleness seam: a comma list of application ids whose staleness is forced.
/// Parsed by production `staleness.rs::parse_force_staleness` (the Mock guard), not
/// `mock.rs` — preserve the exact `[MOCK_FORCE_STALENESS:<a1>,<a2>]` comma-join.
pub fn force_staleness(app_ids: &[&str]) -> String {
    format!("[MOCK_FORCE_STALENESS:{}]", app_ids.join(","))
}
