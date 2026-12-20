//! Mock `[MOCK_*]` wire-marker builders: one builder per stem, each returning the EXACT
//! bare wire marker as a `String` — the marker text is what lands verbatim in the DB
//! `content` column / HTTP body (the wire invariant). The parsers are the source of truth
//! for the spelling: `src/llm/mock.rs`, `src/llm/mock/apps.rs`, `src/staleness.rs`.

pub fn reasoning() -> String {
    "[MOCK_REASONING]".to_string()
}

pub fn trunc(n: usize) -> String {
    format!("[MOCK_TRUNC:{n}]")
}

pub fn trunc_len(n: usize) -> String {
    format!("[MOCK_TRUNC_LEN:{n}]")
}

pub fn error() -> String {
    "[MOCK_ERROR]".to_string()
}

pub fn hang() -> String {
    "[MOCK_HANG]".to_string()
}

pub fn echo_system() -> String {
    "[MOCK_ECHO_SYSTEM]".to_string()
}

pub fn anthropic() -> String {
    "[MOCK_ANTHROPIC]".to_string()
}

pub fn shape() -> String {
    "[MOCK_SHAPE]".to_string()
}

pub fn native_tool(sql: Option<&str>) -> String {
    match sql {
        Some(sql) => format!("[MOCK_NATIVE_TOOL:{sql}]"),
        None => "[MOCK_NATIVE_TOOL]".to_string(),
    }
}

pub fn native_tool_mixed() -> String {
    "[MOCK_NATIVE_TOOL_MIXED]".to_string()
}

pub fn tool_loop(k: usize, eval_answer: &str) -> String {
    format!("[MOCK_TOOL_LOOP:{k}:{eval_answer}]")
}

pub fn hallucinated_tool() -> String {
    "[MOCK_HALLUCINATED_TOOL]".to_string()
}

pub fn continuation(depth: Option<u32>) -> String {
    match depth {
        Some(depth) => format!("[MOCK_CONTINUATION:{depth}]"),
        None => "[MOCK_CONTINUATION]".to_string(),
    }
}

pub fn ask_calibration(depth: Option<u32>) -> String {
    match depth {
        Some(depth) => format!("[MOCK_ASK_CALIBRATION: {depth}]"),
        None => "[MOCK_ASK_CALIBRATION]".to_string(),
    }
}

pub fn discuss_import(depth: Option<u32>) -> String {
    match depth {
        Some(depth) => format!("[MOCK_DISCUSS_IMPORT: {depth}]"),
        None => "[MOCK_DISCUSS_IMPORT]".to_string(),
    }
}

pub fn tool_calls(payload: &str) -> String {
    format!("[MOCK_TOOL_CALLS:{payload}]")
}

pub fn fetch_extract(payload: &str) -> String {
    format!("[MOCK_FETCH_EXTRACT:{payload}]")
}

pub fn fetch_extract_fenced(payload: &str) -> String {
    format!("[MOCK_FETCH_EXTRACT_FENCED:{payload}]")
}

/// Colon form only — the bare stem is NOT parsed (unlike the `continuation` / `ask_calibration` siblings).
pub fn multi_calibration(n: u32) -> String {
    format!("[MOCK_MULTI_CALIBRATION:{n}]")
}

pub fn get_question(uuid: &str) -> String {
    format!("[MOCK_GET_QUESTION:{uuid}]")
}

pub fn query_questions(q: Option<&str>) -> String {
    match q {
        Some(q) => format!("[MOCK_QUERY_QUESTIONS: {q}]"),
        None => "[MOCK_QUERY_QUESTIONS]".to_string(),
    }
}

pub fn query_questions_deep(q: Option<&str>) -> String {
    match q {
        Some(q) => format!("[MOCK_QUERY_QUESTIONS_DEEP: {q}]"),
        None => "[MOCK_QUERY_QUESTIONS_DEEP]".to_string(),
    }
}

pub fn stale(uuid: &str, pauses: Option<u32>) -> String {
    format!("[MOCK_STALE:{uuid}:{}]", pauses.unwrap_or(1))
}

pub fn mixed() -> String {
    "[MOCK_MIXED]".to_string()
}

#[allow(dead_code)]
pub fn tool_empty() -> String {
    "[MOCK_TOOL_EMPTY]".to_string()
}

#[allow(dead_code)]
pub fn tool_unknown() -> String {
    "[MOCK_TOOL_UNKNOWN]".to_string()
}

#[allow(dead_code)]
pub fn tools(sqls: &[&str]) -> String {
    format!("[MOCK_TOOLS:{}]", sqls.join("|"))
}

pub fn redacted() -> String {
    "[MOCK_REDACTED]".to_string()
}

pub fn app_update(uuid: &str) -> String {
    format!("[MOCK_APP_UPDATE:{uuid}]")
}

/// Payload must not contain `]`; keep array-valued inputs out of scripted markers.
pub fn app_write(tool: &str, input: &serde_json::Value) -> String {
    format!("[MOCK_APP_WRITE:{}]", serde_json::json!({ "tool": tool, "input": input }))
}

pub fn app_refetch(uuids: &[&str]) -> String {
    format!("[MOCK_APP_REFETCH:{}]", uuids.join(","))
}

/// Bare `filters` object payload; array values survive via the balanced-brace scan in
/// `src/llm/mock/apps.rs::extract_query_payload`.
pub fn app_query(json: &str) -> String {
    format!("[MOCK_APP_QUERY:{json}]")
}

/// Complete query_applications tool input (filters + order_by / linked_only); unlike `app_query`,
/// which scripts only the bare `filters` payload.
pub fn app_query_input(json: &str) -> String {
    format!("[MOCK_APP_QUERY_INPUT:{json}]")
}

/// Complete import_application tool input (full dossier shape); full-input
/// scripting like `app_query_input` above.
pub fn app_import(json: &str) -> String {
    format!("[MOCK_APP_IMPORT:{json}]")
}

pub fn query_sql(query: &str) -> String {
    format!("[MOCK_QUERY_SQL:{query}]")
}

pub fn app_create() -> String {
    "[MOCK_APP_CREATE:]".to_string()
}

pub fn app_touch(uuid: &str) -> String {
    format!("[MOCK_APP_TOUCH:{uuid}]")
}

pub fn app_take(uuid: &str) -> String {
    format!("[MOCK_APP_TAKE:{uuid}]")
}

pub fn app_retake(uuid: &str) -> String {
    format!("[MOCK_APP_RETAKE:{uuid}]")
}

pub fn app_query_linked() -> String {
    "[MOCK_APP_QUERY_LINKED:]".to_string()
}

/// Parsed by `staleness.rs::parse_force_staleness` (the Mock guard), not `mock.rs` — the exact comma-join is load-bearing.
pub fn force_staleness(app_ids: &[&str]) -> String {
    format!("[MOCK_FORCE_STALENESS:{}]", app_ids.join(","))
}
