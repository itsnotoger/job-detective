//! Native tool-calling registry + executor (plan 0041 / Phase 2).
//!
//! A canonical registry of the tools the model may call, plus a pure
//! dispatcher. A failing tool (e.g. `query_sql` on a rejected write) yields a
//! clear, machine-readable `AppError` whose `Display` text carries the raw
//! diagnostic, so a (real or mock) model can read the error and correct
//! itself — the fixture for the failure-transport matrix (plan 0069). Unknown
//! tool names are a clear `AppError` — never a silent ignore/fallback.

use serde::Serialize;

use crate::content::ContentBlock;
use crate::error::AppError;
use crate::handlers::apps::{
    apply_application_update, assert_application_exists, create_application_row, escape_like, fetch_application,
    fetch_application_revision, link_conversation_application, query_applications,
};
use crate::llm::Message;
use crate::models::{Application, ApplicationQuery};
use crate::staleness::scan_block_lists;
use sqlx::sqlite::{SqliteConnection, SqlitePool};

/// A tool the model may call. Mirrors the provider wire shape (name +
/// description + JSON-schema input), which is exactly what `call_llm` embeds in
/// the top-level `tools` array (per provider). Bag identity is a UI concern
/// that must NOT leak into this spec (plan 0047 D1) — `GET /tools` nests these
/// under their bag's `tools` array, and the wire's `tools: string[]` stays a
/// list of bare tool names.
#[derive(Debug, Clone, Serialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
    /// Continuation-tool designation (plan 0099 D6 / O3): when `true`, the run
    /// may legally END on this tool's pending `tool_use` — a `continue` request
    /// answers it as the `tool_result` payload and resumes the same turn. 0099
    /// ships the machinery with **no production continuation tools** (every
    /// production spec is `false`; 0048 registers `ask_calibration` as the
    /// first). `GET /tools` exposes the flag (it serializes this struct) so the
    /// frontend knows a pending `tool_use` is an answerable continuation point.
    pub continues: bool,
    /// Calibration-record designation (plan 0048 D3): when `true`, the
    /// continue path records a `calibration_questions` row when this tool's
    /// `tool_result` is processed — the question from the answered `tool_use`'s
    /// `question` input, the answer from the `tool_result` content verbatim
    /// (D10 — the DB stays wire-format, so a skip stores the skip signal
    /// `[skipped]` exactly as sent). Only `ask_calibration` is `true`; every
    /// other spec is `false`, so 0099's continuation machinery stays
    /// record-free. Mirrors the `continues`
    /// registry-designation precedent (a flag the continue path reads, never a
    /// tool-name match). `GET /tools` exposes the flag (it serializes this
    /// struct).
    pub records_calibration: bool,
}

/// A bag of related tools (plan 0047): the frontend's per-category toggle
/// unit. `name` + `description` are user-facing (the bag identity never
/// appears in the provider-facing [`ToolSpec`] — D1); `tools` are the bag's
/// member specs in [`all_specs`] order. `Serialize` is the `GET /tools` wire
/// shape — the response is `{"bags": [ToolBagSpec, ...]}`.
#[derive(Debug, Clone, Serialize)]
pub struct ToolBagSpec {
    pub name: String,
    pub description: String,
    pub tools: Vec<ToolSpec>,
}

/// The `GET /tools` response (plan 0047 D2): the bag tree under `bags`
/// (was a bare array of `ToolSpec`s).
#[derive(Debug, Serialize)]
pub struct ToolsResponse {
    pub bags: Vec<ToolBagSpec>,
}

/// The `query_applications` model-bound result cap (plan 0078 Inc 2): at most
/// this many matching records are returned. The tool fetches `N+1` rows and
/// flags `truncated` when more matched, so the model pages in with narrower
/// filters instead of receiving the whole table. `22 fields/row × 10` keeps
/// the payload small for the local model (the in-repo `ROW_CAP = 1000` in
/// apps.rs governs raw SQL, not model-bound tool output).
pub const QUERY_RESULT_LIMIT: usize = 10;

/// The `query_sql` model-bound row cap (plan 0046 D2): at most this many
/// rows of a raw-SQL result are returned to the model. 10 (`QUERY_RESULT_LIMIT`)
/// is sized for filtered record lists; the 1000-row `ROW_CAP` is a human-display
/// cap (the `/query` Data explorer). 100 keeps a model-bound SQL result bounded
/// while still covering aggregate-shaped answers, and stays cheaply seedable for
/// the truncation integration test (D7). When `total > SQL_ROW_CAP` the tool
/// result appends the exact `/analyze`-precedent marker line:
/// `// [truncated: showing first 100 of {total} rows]`.
pub const SQL_ROW_CAP: usize = 100;

/// The `fields` sub-schema shared by the `update_application` and
/// `create_application` specs (plan 0043 Inc 5): one property per writable
/// `ApplicationInput`/`ApplicationUpdate` field, in field order, each a bare
/// `{"type": ...}`. The values are validated by the backend on deserialize —
/// the schema tells the model the shape. `serde_json::json!` preserves
/// property order, so the GET /tools wire shape is stable.
///
/// `numbers_nullable` (0121 D9): when true, the five numeric fields advertise
/// `["integer", "null"]` — the tri-state `ApplicationUpdate` contract where
/// an explicit `null` clears the column to NULL (used by
/// `update_application`). `create_application` passes false: on create, a
/// `null` is just another way to omit a field, so plain `"integer"` stands.
fn field_props(numbers_nullable: bool) -> serde_json::Value {
    let number_type: serde_json::Value =
        if numbers_nullable { serde_json::json!(["integer", "null"]) } else { serde_json::json!("integer") };
    serde_json::json!({
        "company": { "type": "string" },
        "company_score": { "type": number_type },
        "llm_score": { "type": number_type },
        "source": { "type": "string" },
        "resume_version": { "type": "string" },
        "job_title": { "type": "string" },
        "job_description": { "type": "string" },
        "applicants": { "type": number_type },
        "cover_letter": { "type": "string" },
        "response_delay": { "type": number_type },
        "initial_response": { "type": "string" },
        "interview_invite": { "type": "boolean" },
        "code_challenge": { "type": "boolean" },
        "first_interview": { "type": "boolean" },
        "tech_interview": { "type": "boolean" },
        "declined_referred": { "type": "boolean" },
        "score": { "type": number_type },
        "reasons": { "type": "string" },
        "job_type": { "type": "string" },
        "extra_stats": { "type": "string" }
    })
}

/// The full canonical registry — every tool the app knows about. The client's
/// enabled subset is resolved against this via [`specs_for`].
pub fn all_specs() -> Vec<ToolSpec> {
    vec![ToolSpec {
        name: "get_application".to_string(),
        description: "Fetches the full record of a single application by id: company, role, every score, the pipeline stage, and extra stats. Call this to reason about the current state of one application.".to_string(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "id": { "type": "string", "description": "The application id (UUID) to fetch." },
                "take_ownership": {
                    "type": "boolean",
                    "description": "When true, also links this application to this conversation."
                }
            },
            "required": ["id"]
        }),
        continues: false,
        records_calibration: false,
    }, ToolSpec {
        name: "update_application".to_string(),
        description: "Partially updates an existing application. Only the fields present in `fields` are changed: an absent field is untouched, a value sets the column, and an explicit null on a numeric field clears the column to NULL (on the other fields, null behaves like absent). Any real change — including a clear — bumps the application's revision, a no-op does not. Returns the updated record. Updating an application also links it to this conversation.".to_string(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "id": { "type": "string", "description": "The application id (UUID) to update." },
                "fields": {
                    "type": "object",
                    "description": "The fields to set; only listed fields are changed.",
                    "properties": field_props(true)
                }
            },
            "required": ["id", "fields"]
        }),
        continues: false,
        records_calibration: false,
    }, ToolSpec {
        name: "create_application".to_string(),
        description: "Creates a new application record from the given fields, links it to this conversation, and returns the created record. Linking is a user convenience: it lets the user find, from an application, the conversations about it (a conversation's links are listed by query_applications with linked_only). Linking is non-authoritative — it does not track the application or deliver updates; the application's revision and your own observations govern. Links can also be removed by the user from the UI at any time; a missing link is not an error.".to_string(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "fields": {
                    "type": "object",
                    "description": "The application fields to create.",
                    "properties": field_props(false),
                    "required": ["company"]
                }
            },
            "required": ["fields"]
        }),
        continues: false,
        records_calibration: false,
    }, ToolSpec {
        name: "query_applications".to_string(),
        description: "Searches applications by structured property filters (NOT raw SQL): case-insensitive substring matches on company / job_title / job_type / source, a score range, an apply_date range, and exact matches on the pipeline-stage booleans. Returns up to 10 matching records in id order (the result is flagged truncated if more match) and stamps each returned one as read at its current revision — narrow your filters to page in. At least one filter is required unless linked_only is true.".to_string(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "linked_only": {
                    "type": "boolean",
                    "description": "When true, limit results to the applications this conversation is linked to. Filters are optional in this mode."
                },
                "filters": {
                    "type": "object",
                    "description": "The property filters; every field is optional, at least one is required unless linked_only is true.",
                    "properties": {
                        "company": { "type": "string", "description": "Case-insensitive substring match on company." },
                        "job_title": { "type": "string", "description": "Case-insensitive substring match on job_title." },
                        "job_type": { "type": "string", "description": "Case-insensitive substring match on job_type." },
                        "source": { "type": "string", "description": "Case-insensitive substring match on source." },
                        "score_min": { "type": "integer", "description": "Inclusive lower bound on score (score >= value)." },
                        "score_max": { "type": "integer", "description": "Inclusive upper bound on score (score <= value)." },
                        "apply_date_from": { "type": "string", "description": "Inclusive lower bound on apply_date (YYYY-MM-DD, optionally with HH:MM:SS, UTC)." },
                        "apply_date_to": { "type": "string", "description": "Inclusive upper bound on apply_date (YYYY-MM-DD, optionally with HH:MM:SS, UTC)." },
                        "interview_invite": { "type": "boolean", "description": "Exact match on interview_invite." },
                        "code_challenge": { "type": "boolean", "description": "Exact match on code_challenge." },
                        "first_interview": { "type": "boolean", "description": "Exact match on first_interview." },
                        "tech_interview": { "type": "boolean", "description": "Exact match on tech_interview." },
                        "declined_referred": { "type": "boolean", "description": "Exact match on declined_referred." }
                    }
                }
            }
        }),
        continues: false,
        records_calibration: false,
    }, ToolSpec {
        name: "query_sql".to_string(),
        description: "Runs a read-only SQL SELECT against the Job Detective database (the applications, calibration_questions, conversations, conversation_messages, conversation_applications, and user_background tables) and returns the matching rows as a JSON array (capped at 100 rows, with a truncation marker when more match). Use it to mine insights — patterns and statistics — across your applications and conversations — e.g. counts, distributions, and recent activity. Only SELECT statements are allowed; any write is rejected and the rejection message is returned for you to read.".to_string(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "A single read-only SQL SELECT statement (no trailing semicolons). Must target the applications, calibration_questions, conversations, conversation_messages, conversation_applications, or user_background tables." }
            },
            "required": ["query"]
        }),
        continues: false,
        records_calibration: false,
    }, ToolSpec {
        // Production continuation tool (plan 0048 D2 / D9): the embedded
        // in-chat calibration Q&A. `continues: true` is the registry
        // designation (0099 D6) — the run may legally END on this tool's
        // pending tool_use (a continuation pause resumed by the continue
        // endpoint, which supplies the user's answer as the tool_result).
        // `records_calibration: true` (0048 D3) — the continue path records
        // the Q&A into `calibration_questions` when the answer is processed
        // (question from the tool_use, answer from the tool_result verbatim,
        // D10). The skip is the user's cancel choice: the frontend sends the
        // concise skip signal `[skipped]` as the answer, which is recorded
        // verbatim like any other answer and fed back to the model as the
        // tool_result. The optional `preamble` (the conversational lead-in
        // shown in chat before the question) and `tab_name` (the input tab's
        // label when several questions are asked at once) are NON-persisted
        // like `choices`: the handler reads only `question`, and the record
        // INSERT writes only `(id, question, answer)` (plan 0116 D6/D7).
        name: "ask_calibration".to_string(),
        description: "Asks the user a calibration question to learn about their preferences and priorities. Provide the `question` to pose and a `choices` list of option labels the user can pick from (you compose the labels). Optionally provide a `preamble` (the conversational lead-in shown in chat before the question) and a `tab_name` (the input tab's label when several questions are asked at once) — neither is saved to the questions library. The run pauses until the user answers; the tool result is the user's answer verbatim — either the label of the choice they picked, their free-form text, or the skip signal `[skipped]` if they chose to skip. A `[skipped]` result means the user declined to answer: proceed without that information. Use this to calibrate your advice to the user's stated preferences.".to_string(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "preamble": {
                    "type": "string",
                    "description": "An optional conversational lead-in shown in chat before the question (why you're asking, a transition). Kept out of `question` so the questions library stays clean; not saved to the library."
                },
                "question": { "type": "string", "description": "The calibration question to pose to the user." },
                "choices": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "The option labels the user can pick from (you compose these)."
                },
                "tab_name": {
                    "type": "string",
                    "description": "A label for the input tab; useful only when several questions are asked at once. Not saved to the questions library."
                }
            },
            "required": ["question", "choices"]
        }),
        continues: true,
        records_calibration: true,
    }, ToolSpec {
        // Plan 0109 D3: the scoped calibration-library getter. Read-only via
        // the `db_ro` pool (like `query_sql`) — it fetches the recorded
        // ANSWER of one calibration question by id (plan 0118 Inc 2: answer
        // + metadata, latest state — a user edit via
        // `PATCH /calibration/questions/:id` is reflected; the question text
        // is NOT repeated — the model already has it from `query_questions`).
        // The id is the question id stamped into the answered tool_result at
        // record time (D4) — the only id the model can see, so the getter is
        // keyed on it. `continues: false` / `records_calibration: false`: a
        // plain read tool (no pause, no recording). Unknown ids are a clear
        // 404-shaped ValidationError (surfaced as a failed
        // tool_result via the 0069 Err transport) — no fallback, no
        // text-match fallback.
        name: "get_question".to_string(),
        description: "Fetches the recorded answer of a single calibration question by id: the current answer (latest state — any edit the user has made since it was asked is reflected) and its metadata (created_at, derived, created_by — the provenance: 'user' for a manual record, the model id for a model-derived row, null when unknown). The question text is not repeated — you already have it from `query_questions` (id + question). Use the question id from the `(question_id: ...)` line stamped into the tool result of a recorded calibration answer. Call this to recall exactly what the user answered before reasoning about it.".to_string(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "id": { "type": "string", "description": "The calibration question id (UUID) to fetch." }
            },
            "required": ["id"]
        }),
        continues: false,
        records_calibration: false,
    }, ToolSpec {
        // Plan 0116 D3: the calibration-library search. Read-only via the
        // `db_ro` pool (like `query_sql` / `get_question`). Returns ids +
        // question texts ONLY (no answers — the model pairs this with
        // `get_question` for the recorded answer of one question; no
        // staleness marker — the question text is static). Capped at
        // `QUERY_RESULT_LIMIT` with the N+1-fetch `truncated` flag (the
        // `query_applications` precedent). The default predicate is
        // `derived = 0` — the restriction IS the tool (not a list endpoint:
        // a bare call returns the questions still awaiting derivation);
        // `search_deep: true` deliberately lifts it. `continues: false` /
        // `records_calibration: false`: a plain read tool (no pause, no
        // recording).
        name: "query_questions".to_string(),
        description: "Search the calibration library for questions matching an optional case-insensitive substring (over the question text only). Returns {\"truncated\": bool, \"limit\": 10, \"questions\": [{\"id\": string, \"question\": string}]} — at most 10 questions in insertion order, truncated: true when more matched; no answer (call get_question with an id for the full record) and no staleness marker (the question text is static). By default the search is restricted to questions not yet derived (derived = 0): the flag means a successful derive ran over the row, which is an approximation — the user may have discarded the draft, and the actual background text is in the system prompt. The restriction is the point of the tool (a bare call returns the questions still awaiting derivation), so this is not a list endpoint; search_deep: true deliberately lifts the restriction to search the whole library, including derived rows.".to_string(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Optional case-insensitive substring to match against the question text (answers are not searched)."
                },
                "search_deep": {
                    "type": "boolean",
                    "description": "When true, include already-derived questions. The default (false) is restricted to questions not yet derived. Defaults to false."
                }
            }
        }),
        continues: false,
        records_calibration: false,
    }]
}

/// The bag registry (plan 0047 D5): one entry per bag, in the order
/// `GET /tools` serves them — named bags first, the DEFAULT bag last. A
/// named bag (`Some(members)`) lists its members explicitly; the default
/// bag (`None`) collects every registered tool NOT named in any named bag,
/// which makes the D1 invariant hold structurally — every tool is a member
/// of exactly one bag, and a newly registered tool (with no bag metadata at
/// all) is toggleable from day one, landing in the default bag.
const TOOL_BAGS: &[(&str, &str, Option<&[&str]>)] = &[
    (
        "Applications",
        "Work with the job applications you're tracking: look them up, create new ones, and record updates (stage, scores, notes).",
        Some(&[
            "get_application",
            "update_application",
            "create_application",
            "query_applications",
        ]),
    ),
    (
        "Insights",
        "Query your Job Detective database directly with read-only SQL to mine patterns and statistics across your applications and conversations.",
        Some(&["query_sql"]),
    ),
    (
        "Calibration",
        "Learn about the user's preferences and priorities through embedded in-chat Q&A — the recorded answers build the durable calibration library.",
        Some(&["ask_calibration", "get_question", "query_questions"]),
    ),
    (
        "Miscellaneous",
        "Uncategorized tools: demos and tools not yet in a named bag.",
        None,
    ),
];

/// The full bag tree (plan 0047 D2): named bags in registry order, the
/// default bag last; tools within a bag in [`all_specs`] order — so the
/// flattened (bag-tree) order is deterministic (the frontend rebuilds
/// `enabledTools` from it, keeping the wire's `tools` array, and hence the
/// prompt-cache key, stable). Built FROM [`all_specs`] so the tool specs
/// are never duplicated. A named bag listing a tool the registry does not
/// know panics — an internal-invariant violation the unit test below
/// pins, never a runtime input.
pub fn all_bags() -> Vec<ToolBagSpec> {
    let specs = all_specs();
    // The "assigned" set is the union of the named bags' explicit member
    // lists; whatever the registry knows that is not in it lands in the
    // default bag (D1).
    let assigned: Vec<&str> = TOOL_BAGS.iter().flat_map(|entry| entry.2).flatten().copied().collect();
    TOOL_BAGS
        .iter()
        .map(|(name, description, members)| {
            let tools: Vec<ToolSpec> = match members {
                Some(members) => members
                    .iter()
                    .map(|member| {
                        specs.iter().find(|s| s.name == *member).cloned().unwrap_or_else(|| {
                            panic!(
                                "bag registry: bag {name} lists unknown tool {member} (registry knows: {})",
                                specs.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")
                            )
                        })
                    })
                    .collect(),
                None => specs.iter().filter(|s| !assigned.contains(&s.name.as_str())).cloned().collect(),
            };
            ToolBagSpec { name: (*name).to_string(), description: (*description).to_string(), tools }
        })
        .collect()
}

/// The `query_applications` tool result (plan 0043 Inc 6; plan 0078 Inc 2
/// capped + object payload) — the marker-first-lines + JSON-after convention
/// of `get_application`, generalized to N apps: one `read` marker line per
/// RETURNED app (`@@jd-app {id} read observed:{revision}`, in slice order —
/// the query's `ORDER BY id`) joined by newlines, then a newline, then a
/// compact JSON **object** `{"truncated": <bool>, "limit": N, "apps": [ …full
/// Application objects… ]}` (was a bare array — a contract change). The
/// `truncated` flag reports whether more matches were cut by the cap; apps
/// truncated away are not returned and therefore not marker-stamped (they stay
/// untracked, consistent with the ≥1-marker rule). An empty match is the bare
/// object with `"apps": []` and no marker lines. `fetched` is the tool's `N+1`
/// fetch; the function slices to the returned first `N` — markers cover exactly
/// that slice. Pure (no I/O) — unit-tested
/// without a DB; `Err` only on the (unreachable for these plain `Serialize`
/// data types) serialization failure, matching the sibling `get_application`
/// arm's `.map_err` convention.
fn format_query_result(fetched: &[Application], truncated: bool) -> Result<String, AppError> {
    // `fetched` is at most `N+1` (the tool fetches `N+1`); the RETURNED slice
    // is its first `N`. Markers cover exactly this returned slice — truncated
    // away rows stay untracked (consistent with the ≥1-marker rule).
    let apps = &fetched[..fetched.len().min(QUERY_RESULT_LIMIT)];
    let markers = apps
        .iter()
        .map(|app| format!("@@jd-app {} read observed:{}", app.id, app.revision))
        .collect::<Vec<_>>()
        .join("\n");
    // The records are serialized DIRECTLY (`to_string`, not via `json!`):
    // `json!` would round-trip through a `serde_json::Value` whose object keys
    // sort alphabetically (BTreeMap), dropping the struct field order the
    // sibling `get_application` arm preserves. The object is assembled by
    // hand so the key order is exactly the spec: `truncated`, `limit`, `apps`.
    let apps_json = serde_json::to_string(apps)
        .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize applications: {e}")))?;
    let detail = format!("{{\"truncated\":{truncated},\"limit\":{},\"apps\":{apps_json}}}", QUERY_RESULT_LIMIT);
    if markers.is_empty() {
        return Ok(detail);
    }
    Ok(format!("{markers}\n{detail}"))
}

/// Resolve an enabled name set to its specs, preserving the client's order.
/// An unknown name is a clear `AppError` naming it — no silent ignore/fallback.
pub fn specs_for(names: &[String]) -> Result<Vec<ToolSpec>, AppError> {
    let all = all_specs();
    let mut out = Vec::with_capacity(names.len());
    for name in names {
        let spec = all.iter().find(|s| &s.name == name).cloned().ok_or_else(|| {
            AppError::ValidationError(format!(
                "unknown tool in enabled set: {name} (registry knows: {})",
                all.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")
            ))
        })?;
        out.push(spec);
    }
    Ok(out)
}

/// One row of a `query_questions` result (plan 0116 D3): the id and the
/// question text ONLY — no answer (the model pairs the id with
/// `get_question` for the recorded answer) and no staleness marker (the
/// question text is static). Serialized in field order, so
/// `serde_json::to_string` yields the pinned `{"id": ..., "question": ...}`
/// shape.
#[derive(sqlx::FromRow, serde::Serialize)]
struct QuestionRow {
    id: String,
    question: String,
}

/// One `get_question` result (plan 0118 Inc 2): the recorded ANSWER plus
/// metadata — the question text is deliberately NOT repeated (the model
/// already has it from `query_questions`, which returns id + question; the
/// question in an answer lookup was pure duplication). The shared wire model
/// `CalibrationQuestion` is unchanged (D6) — `GET /calibration/questions` and
/// the frontend keep the full row. `created_by` (plan 0127 Inc 1) is the
/// provenance: `'user'` for a manual record, the generating run's model id
/// for a model-derived row, `null` for unknown. Serialized in field order,
/// so `serde_json::to_string` yields the pinned
/// `{"id": ..., "answer": ..., "created_at": ..., "derived": ..., "created_by": ...}` shape.
#[derive(sqlx::FromRow, serde::Serialize)]
struct QuestionAnswer {
    id: String,
    answer: String,
    created_at: String,
    derived: bool,
    created_by: Option<String>,
}

/// Dispatch a tool call by name and return its string result. Stateful: the
/// run's unit-2 transaction `db` (plan 0099 inc 1, D8) is threaded through for
/// every tool that touches the DB — the writing tools' side effects (and their
/// reads, for consistency) run ON the unit-2 tx, so tool execution + its R
/// node + the side effects commit atomically. `db_ro` (the read-only pool)
/// serves `query_sql`'s, `get_question`'s, and `query_questions`'s guarded
/// SELECT-only reads, which have no side effects. `get_application` fetches the full row for `id`
/// (404-shaped
/// `AppError` when absent) and returns a first-line `read` marker
/// (`@@jd-app {id} read observed:{revision}`) followed by the full JSON
/// record. The write tools `update_application` and `create_application`
/// (plan 0043 Inc 5) run the SAME shared write paths as the UI handlers
/// (`apply_application_update` / `create_application_row`) and return a
/// first-line `write` marker (`@@jd-app {id} write observed:{revision}`)
/// followed by the updated / created JSON record. A missing / non-string
/// argument and an unknown tool name are clear `AppError`s with raw detail —
/// no fallback.
///
/// `messages` is the run's full model input at the call site (path history +
/// this run's tool results so far — the tool_result being built is not yet in
/// it). Only the `update_application` guard uses it (plan 0078 Inc 4): it
/// scans the input for `@@jd-app` markers of the target id and blocks the
/// write when the model's observed revision is below the live one. Test
/// callers that exercise no marker state pass `&[]`.
///
/// `conversation_id` (plan 0045 B) identifies the conversation this run is
/// growing into: the application tools auto-link it to the applications they
/// touch (`create_application` / `update_application` / `get_application`
/// with `take_ownership`), and `query_applications` in `linked_only` mode
/// restricts its result set to that conversation's links.
pub async fn execute_tool(
    db: &mut SqliteConnection,
    db_ro: &SqlitePool,
    name: &str,
    input: &serde_json::Value,
    messages: &[Message],
    conversation_id: &str,
) -> Result<String, AppError> {
    match name {
        "get_application" => {
            let id = input
                .get("id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| AppError::ValidationError("get_application requires a string `id`".to_string()))?;
            // Plan 0045 B: `take_ownership` claims the application as a member
            // of THIS conversation (idempotent link) and stamps the
            // observation as a `write` marker — a write marker counts as
            // observed by the staleness guard, so a subsequent update passes
            // without a re-fetch. Absent/false keeps today's plain read.
            let take_ownership = input.get("take_ownership").and_then(|v| v.as_bool()).unwrap_or(false);
            let app = fetch_application(&mut *db, id).await?;
            if take_ownership {
                link_conversation_application(&mut *db, conversation_id, &app.id).await?;
            }
            let category = if take_ownership { "write" } else { "read" };
            let marker = format!("@@jd-app {} {category} observed:{}", app.id, app.revision);
            let detail = serde_json::to_string(&app)
                .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize application: {e}")))?;
            Ok(format!("{marker}\n{detail}"))
        }
        "create_application" => {
            // `fields` must be a JSON object; a missing or non-object value is
            // a clear ValidationError before any DB call (no fallback).
            let fields_value = input.get("fields").filter(|v| v.is_object()).ok_or_else(|| {
                AppError::ValidationError("create_application requires an object `fields`".to_string())
            })?;
            let fields: crate::models::ApplicationInput = serde_json::from_value(fields_value.clone())
                .map_err(|e| AppError::ValidationError(format!("create_application: invalid `fields`: {e}")))?;
            // Shared write path (plan 0043 Inc 5): the same INSERT the
            // `POST /applications` handler runs, revision seeded to 1.
            let app_id = create_application_row(&mut *db, &fields).await?;
            // Plan 0045 B: the conversation that created an application owns
            // it — idempotent link, after the row exists.
            link_conversation_application(&mut *db, conversation_id, &app_id).await?;
            let app = fetch_application(&mut *db, &app_id).await?;
            let marker = format!("@@jd-app {} write observed:{}", app.id, app.revision);
            let detail = serde_json::to_string(&app)
                .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize application: {e}")))?;
            Ok(format!("{marker}\n{detail}"))
        }
        "update_application" => {
            let id = input
                .get("id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| AppError::ValidationError("update_application requires a string `id`".to_string()))?;
            // Absent `fields` is an empty object (a no-op update); a present
            // but non-object `fields` fails deserialization below with the
            // raw serde detail — no silent default.
            let fields_value =
                input.get("fields").cloned().unwrap_or(serde_json::Value::Object(serde_json::Map::new()));
            let fields: crate::models::ApplicationUpdate = serde_json::from_value(fields_value)
                .map_err(|e| AppError::ValidationError(format!("update_application: invalid `fields`: {e}")))?;
            // Staleness write guard (plan 0078 Inc 4): block the write when the
            // model's observed revision for this id is below the live one.
            // STRICT semantics: never-observed → observed 0 → blocked (the
            // model must call get_application first). `observed` is the max
            // read/write marker over the full model input — notice lines
            // contribute `notified` only, so being alerted to a change is NOT
            // seeing the data (only a fresh read/write marker unblocks).
            // `None` (unknown id) falls through: the pre-check
            // (`assert_application_exists`) emits the 404 `NotFound` with the
            // raw id.
            if let Some(live) = fetch_application_revision(&mut *db, id).await? {
                let block_lists: Vec<&[ContentBlock]> = messages.iter().map(|m| m.content.as_slice()).collect();
                let observed = scan_block_lists(&block_lists).get(id).map(|rec| rec.observed).unwrap_or(0);
                if observed < live {
                    return Err(AppError::ValidationError(format!(
                        "Application {id} changed since you last saw it (you observed revision {observed}, live is {live}) — call get_application first."
                    )));
                }
            }
            // Shared write path (plan 0043 Inc 5): the same whitelisted UPDATE
            // the `PUT /applications/:id` handler runs — bump-on-write, no-op
            // detection, and a 404 `NotFound` for a missing id (the pre-check)
            // all propagate via `?` (the returned count is not part of the
            // tool result). Both run on the unit-2 tx (plan 0099 inc 1).
            assert_application_exists(&mut *db, id).await?;
            apply_application_update(&mut *db, id, &fields).await?;
            // Plan 0045 B: touching an existing application with a write
            // claims it for this conversation (idempotent; a re-touch after a
            // soft-unlink re-links — the auto-link is the only link path now
            // that link-at-birth is gone).
            link_conversation_application(&mut *db, conversation_id, id).await?;
            let app = fetch_application(&mut *db, id).await?;
            let marker = format!("@@jd-app {} write observed:{}", app.id, app.revision);
            let detail = serde_json::to_string(&app)
                .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize application: {e}")))?;
            Ok(format!("{marker}\n{detail}"))
        }
        "query_applications" => {
            // Plan 0045 C: `linked_only` restricts the result set to this
            // conversation's linked applications; in that mode the filter
            // object is optional (the link restriction alone satisfies the
            // "no bare list" rule).
            let linked_only = input.get("linked_only").and_then(|v| v.as_bool()).unwrap_or(false);
            let query: ApplicationQuery = match input.get("filters") {
                Some(v) if v.is_object() => serde_json::from_value(v.clone())
                    .map_err(|e| AppError::ValidationError(format!("query_applications: invalid `filters`: {e}")))?,
                Some(_) if !linked_only => {
                    return Err(AppError::ValidationError(
                        "query_applications requires an object `filters`".to_string(),
                    ))
                }
                // Absent (or non-object when linked_only): the empty query —
                // legal only because the link restriction does the narrowing.
                _ => ApplicationQuery::default(),
            };
            // The "no list endpoint" rule (plan 0043): at least one filter
            // field must be present-and-non-null, checked before any DB call —
            // waived in linked_only mode, where the link set IS the restriction.
            if !linked_only && !query.has_any_filter() {
                return Err(AppError::ValidationError("query_applications requires at least one filter".to_string()));
            }
            // Cap (plan 0078 Inc 2): fetch `N+1` at the SQL level so we can
            // detect truncation without loading the whole matched set, then
            // return the first `N` and flag `truncated` when a `(N+1)`th row
            // exists. `format_query_result` slices to the returned `N` itself.
            let fetched = query_applications(
                &mut *db,
                &query,
                linked_only.then_some(conversation_id),
                Some((QUERY_RESULT_LIMIT + 1) as i64),
            )
            .await?;
            let truncated = fetched.len() > QUERY_RESULT_LIMIT;
            format_query_result(&fetched, truncated)
        }
        "query_sql" => {
            // Plan 0046 D1: the guard and pool carry over from /analyze unchanged —
            // `validate_query` shape-checks the query (rejects writes / non-SELECT /
            // unknown tables), and on acceptance the query runs on the read-only
            // pool `db_ro` (write prevention is engine-enforced, not just the
            // guard). On rejection the RAW validation message becomes the tool
            // result via the 0069 Err transport (the `Err`'s `Display` text is
            // surfaced as a failed tool_result the model reads back) — never
            // obfuscated, no fallback.
            let query = input
                .get("query")
                .and_then(|v| v.as_str())
                .ok_or_else(|| AppError::ValidationError("query_sql requires a string `query`".to_string()))?
                .to_string();
            crate::db::validate_query(&query)?;
            // Dynamic SQL (the user/model's query string) goes through
            // `QueryBuilder` — the same path the `/query` handler uses —
            // since `sqlx::query` requires a `&'static str` (the `SqlSafeStr`
            // bound) and a model-supplied string is never `'static`.
            let rows =
                sqlx::QueryBuilder::new(query).build().fetch_all(db_ro).await.map_err(AppError::DatabaseError)?;
            let total = rows.len();
            let values: Vec<serde_json::Value> =
                rows.iter().take(SQL_ROW_CAP).map(crate::db::row_to_json_value).collect();
            let mut result = serde_json::to_string(&values)
                .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize query_sql rows: {e}")))?;
            if total > SQL_ROW_CAP {
                result.push_str(&format!(" // [truncated: showing first {SQL_ROW_CAP} of {total} rows]"));
            }
            Ok(result)
        }
        // `ask_calibration` (plan 0048 D2 / D9) — the production continuation
        // tool. In the continue flow it is NEVER executed here: the run pauses
        // on its pending tool_use and the user's answer is supplied as the
        // tool_result payload by the continue endpoint (D4 / D5), which is also
        // where the Q&A is recorded (D3). This arm exists so the registry stays
        // complete (every `all_specs` tool has one); if a non-continue flow
        // ever executes it, it returns the posed question (a clear,
        // non-obfuscated string) rather than a misleading "unknown tool" error.
        "ask_calibration" => {
            let question = input
                .get("question")
                .and_then(|v| v.as_str())
                .ok_or_else(|| AppError::ValidationError("ask_calibration requires a string `question`".to_string()))?
                .to_string();
            Ok(format!("continuation question posed: {question}"))
        }
        // `get_question` (plan 0109 D3): the scoped calibration-library
        // getter — read-only via `db_ro` (like `query_sql`), returning the
        // recorded answer + metadata as JSON (plan 0118 Inc 2: the question
        // text is NOT repeated — the model has it from `query_questions`;
        // latest state: a user edit since recording is reflected). Unknown id
        // is a clear 404-shaped ValidationError (the 0069 Err transport
        // surfaces it as a failed tool_result) — no fallback, no
        // text-match fallback.
        "get_question" => {
            let id = input
                .get("id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| AppError::ValidationError("get_question requires a string `id`".to_string()))?;
            let answer = sqlx::query_as!(
                QuestionAnswer,
                "SELECT id, answer, created_at, derived, created_by FROM calibration_questions WHERE id = ?",
                id
            )
            .fetch_optional(db_ro)
            .await
            .map_err(AppError::DatabaseError)?
            .ok_or_else(|| {
                AppError::ValidationError(format!("no calibration question with id {id} — it may have been deleted"))
            })?;
            let detail = serde_json::to_string(&answer)
                .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize calibration question answer: {e}")))?;
            Ok(detail)
        }
        // `query_questions` (plan 0116 D3): the calibration-library search —
        // read-only via `db_ro` (like `query_sql` / `get_question`). Returns
        // ids + question texts only (no answers — the model pairs with
        // `get_question`; no staleness marker — the question is static),
        // capped at `QUERY_RESULT_LIMIT` with the N+1-fetch `truncated` flag
        // (the `query_applications` precedent). The default predicate is
        // `derived = 0` — the restriction IS the tool (not a list endpoint);
        // `search_deep: true` deliberately lifts it. `query` is a
        // case-insensitive substring over the QUESTION TEXT only (SQLite LIKE
        // is case-insensitive for ASCII; the pattern is `%` +
        // `escape_like`(query) + `%` with `ESCAPE '\'` so any `%`/`_`/`\` in
        // the probe matches literally — the wrapping `%`s are the only
        // wildcards). Four static
        // `query_as!` statements for the fixed 2x2 (search_deep, query)
        // shape keep every query compile-checked (project policy) — a
        // QueryBuilder build would be sanctioned only for genuinely dynamic
        // shapes (any-subset filters), which this is not.
        "query_questions" => {
            let query = input.get("query").and_then(|v| v.as_str()).map(str::to_string);
            let search_deep = input.get("search_deep").and_then(|v| v.as_bool()).unwrap_or(false);
            let n_plus_one = (QUERY_RESULT_LIMIT + 1) as i64;
            let rows = match (search_deep, query.as_deref()) {
                (false, None) => {
                    sqlx::query_as!(
                        QuestionRow,
                        "SELECT id, question FROM calibration_questions WHERE derived = 0 ORDER BY created_at ASC, rowid ASC LIMIT ?",
                        n_plus_one
                    )
                    .fetch_all(db_ro)
                    .await
                    .map_err(AppError::DatabaseError)?
                }
                (false, Some(q)) => {
                    // Substring match: wrap the escaped probe in `%…%` (the
                    // `ESCAPE '\'` clause makes any `%`/`_`/`\` in the probe
                    // match literally, so the wrapping `%`s are the only
                    // wildcards).
                    let pattern = format!("%{}%", escape_like(q));
                    sqlx::query_as!(
                        QuestionRow,
                        r#"SELECT id, question FROM calibration_questions WHERE derived = 0 AND question LIKE ? ESCAPE '\' ORDER BY created_at ASC, rowid ASC LIMIT ?"#,
                        pattern,
                        n_plus_one
                    )
                    .fetch_all(db_ro)
                    .await
                    .map_err(AppError::DatabaseError)?
                }
                (true, None) => {
                    sqlx::query_as!(
                        QuestionRow,
                        "SELECT id, question FROM calibration_questions ORDER BY created_at ASC, rowid ASC LIMIT ?",
                        n_plus_one
                    )
                    .fetch_all(db_ro)
                    .await
                    .map_err(AppError::DatabaseError)?
                }
                (true, Some(q)) => {
                    // Substring match: wrap the escaped probe in `%…%` (the
                    // `ESCAPE '\'` clause makes any `%`/`_`/`\` in the probe
                    // match literally, so the wrapping `%`s are the only
                    // wildcards).
                    let pattern = format!("%{}%", escape_like(q));
                    sqlx::query_as!(
                        QuestionRow,
                        r#"SELECT id, question FROM calibration_questions WHERE question LIKE ? ESCAPE '\' ORDER BY created_at ASC, rowid ASC LIMIT ?"#,
                        pattern,
                        n_plus_one
                    )
                    .fetch_all(db_ro)
                    .await
                    .map_err(AppError::DatabaseError)?
                }
            };
            let truncated = rows.len() > QUERY_RESULT_LIMIT;
            let rows: Vec<QuestionRow> = rows.into_iter().take(QUERY_RESULT_LIMIT).collect();
            let questions_json = serde_json::to_string(&rows)
                .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize query_questions rows: {e}")))?;
            Ok(format!("{{\"truncated\":{truncated},\"limit\":{QUERY_RESULT_LIMIT},\"questions\":{questions_json}}}",))
        }
        other => Err(AppError::InternalError(anyhow::anyhow!("unknown tool requested by model: {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{AppState, ProviderType};
    use sqlx::sqlite::SqliteTransaction;

    /// Throwaway `AppState` for the `execute_tool` unit tests. In-memory pools
    /// keep these unit tests independent of the live `./data` database (the
    /// validation-only cases error before any query runs).
    async fn test_state() -> AppState {
        let in_memory = || sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:");
        let db = in_memory().await.expect("failed to open in-memory sqlite pool");
        let db_ro = in_memory().await.expect("failed to open in-memory sqlite pool");
        AppState {
            db,
            db_ro,
            api_key: "test".to_string(),
            api_url: "http://localhost:1234".to_string(),
            provider_type: ProviderType::Mock,
            client: reqwest::Client::new(),
            system_prompt: String::new(),
            derive_prompt: String::new(),
            default_model: None,
            generations: std::sync::Arc::new(crate::generation::GenerationRegistry::new()),
        }
    }

    /// Begin a throwaway unit-2 transaction for the `execute_tool` calls
    /// (plan 0099 inc 1): the tool now writes through the tx, so each test
    /// opens ONE and holds it across its calls (the writes stay visible to
    /// later calls in the same test; the tx is a required parameter even for
    /// the validation-only cases, which error before any query runs).
    async fn tool_tx<'a>(state: &'a AppState) -> SqliteTransaction<'a> {
        state.db.begin().await.expect("failed to begin the tool test transaction")
    }

    #[test]
    fn specs_for_resolves_in_order_and_rejects_unknown() {
        let ok = specs_for(&["get_application".to_string()]).unwrap();
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].name, "get_application");

        // An unknown name is a clear error naming it — no silent drop.
        let err = specs_for(&["get_application".to_string(), "nope".to_string()]).unwrap_err();
        assert!(err.to_string().contains("nope"));
        // Even a lone unknown name fails (the whole call errors, not a filter).
        assert!(specs_for(&["nope".to_string()]).is_err());
    }

    /// The D1 invariant (plan 0047), asserted against the LIVE registry:
    /// flattening the bag tree yields exactly the registry's tool names,
    /// both directions — a tool missing from the tree would be silently
    /// un-toggleable (omission); a bag entry naming a tool the registry
    /// does not know is a phantom; a tool in two bags would duplicate a
    /// name. Sorted-multiset equality catches all three at once.
    #[test]
    fn all_bags_flatten_to_the_registry_exactly_once() {
        let mut flattened: Vec<String> =
            all_bags().iter().flat_map(|bag| bag.tools.iter().map(|tool| tool.name.clone())).collect();
        let mut registry: Vec<String> = all_specs().iter().map(|spec| spec.name.clone()).collect();
        flattened.sort();
        registry.sort();
        assert_eq!(
            flattened, registry,
            "flattened bag tree must equal the registry: no omissions, no phantoms, no tool in two bags"
        );
    }

    /// The four input-validation guards fire before any DB round-trip: a
    /// missing or wrong-typed required field is a ValidationError naming the
    /// contract, in every case erroring before the pool is ever touched. The
    /// mock provider can only emit well-formed app-tool inputs, so no
    /// integration test reaches these arms — this is the sole coverage.
    #[tokio::test]
    async fn execute_tool_validation_guards_reject_malformed_inputs() {
        let state = test_state().await;
        let mut tx = tool_tx(&state).await;
        let cases: [(&str, serde_json::Value, &str); 10] = [
            ("get_application", serde_json::json!({}), "get_application requires a string `id`"),
            ("get_application", serde_json::json!({"id": 42}), "get_application requires a string `id`"),
            ("update_application", serde_json::json!({"fields": {}}), "update_application requires a string `id`"),
            (
                "update_application",
                serde_json::json!({"id": 42, "fields": {}}),
                "update_application requires a string `id`",
            ),
            ("create_application", serde_json::json!({}), "create_application requires an object `fields`"),
            (
                "create_application",
                serde_json::json!({"fields": "acme"}),
                "create_application requires an object `fields`",
            ),
            // Absent `filters` (no `linked_only`): the "at least one filter"
            // rule fires — the object-shape error is only for a PRESENT
            // non-object `filters` (the next case).
            ("query_applications", serde_json::json!({}), "query_applications requires at least one filter"),
            (
                "query_applications",
                serde_json::json!({"filters": "acme"}),
                "query_applications requires an object `filters`",
            ),
            ("get_question", serde_json::json!({}), "get_question requires a string `id`"),
            ("get_question", serde_json::json!({"id": 42}), "get_question requires a string `id`"),
        ];
        for (tool, input, expected) in cases {
            let err = execute_tool(&mut tx, &state.db_ro, tool, &input, &[], "conv-test").await.unwrap_err();
            assert!(matches!(err, AppError::ValidationError(_)), "{tool} {input}");
            assert!(err.to_string().contains(expected), "{tool} {input}");
        }
    }

    /// The `get_question` arm's 404-shaped error (plan 0109 D3): an unknown
    /// id is a clear ValidationError (surfaced as a failed tool_result via
    /// the 0069 Err transport) — no fallback, no text-match fallback. The
    /// in-memory unit pool has no schema, so the (migrated) table is created
    /// at runtime first; the lookup then runs and finds nothing. (The
    /// end-to-end coverage lives in the `get_question` integration module
    /// over the live DB.)
    #[tokio::test]
    async fn execute_tool_get_question_unknown_id_is_a_404_validation_error() {
        let state = test_state().await;
        sqlx::query(
            "CREATE TABLE calibration_questions (id TEXT PRIMARY KEY, question TEXT NOT NULL, answer TEXT NOT NULL, created_at TEXT NOT NULL DEFAULT (datetime('now')), derived BOOLEAN NOT NULL DEFAULT 0, created_by TEXT)",
        )
        .execute(&state.db_ro)
        .await
        .expect("create the calibration_questions table in the in-memory pool");
        let mut tx = tool_tx(&state).await;
        let id = "00000000-0000-0000-0000-000000000000";
        let err =
            execute_tool(&mut tx, &state.db_ro, "get_question", &serde_json::json!({ "id": id }), &[], "conv-test")
                .await
                .unwrap_err();
        assert!(matches!(err, AppError::ValidationError(_)), "{err}");
        assert!(
            err.to_string().contains(&format!("no calibration question with id {id} — it may have been deleted")),
            "{err}"
        );
    }

    /// `get_question` returns the recorded answer + metadata ONLY (plan 0118
    /// Inc 2; + `created_by` plan 0127 Inc 1): the exact keys are
    /// `{id, answer, created_at, derived, created_by}` — the question text
    /// is NOT repeated (the model has it from `query_questions`), `derived`
    /// is `false` for a freshly recorded (never-derived) row, and
    /// `created_by` is `null` for the pre-column-shaped seeded rows.
    #[tokio::test]
    async fn get_question_returns_the_answer_without_the_question() {
        let state = seeded_query_questions_state(&[("q-not-1", "0116 unit not-derived one")], &[]).await;
        let mut tx = tool_tx(&state).await;
        let out = execute_tool(
            &mut tx,
            &state.db_ro,
            "get_question",
            &serde_json::json!({ "id": "q-not-1" }),
            &[],
            "conv-test",
        )
        .await
        .expect("the lookup of a seeded row succeeds");
        let row: serde_json::Value = serde_json::from_str(&out).expect("the output is a JSON object: {out}");
        let mut keys: Vec<&str> =
            row.as_object().expect("the output is a JSON object: {out}").keys().map(|s| s.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec!["answer", "created_at", "created_by", "derived", "id"],
            "the output carries exactly {{id, answer, created_at, derived, created_by}} — no question: {out}"
        );
        assert_eq!(row["id"], serde_json::json!("q-not-1"), "{out}");
        assert_eq!(row["answer"], serde_json::json!("ANSWER-ONLY-TOKEN"), "{out}");
        assert_eq!(row["derived"], serde_json::json!(false), "a freshly recorded row is not derived: {out}");
        assert_eq!(
            row["created_by"],
            serde_json::json!(null),
            "the pre-column-shaped seeded row has no provenance: {out}"
        );
        assert!(!row["created_at"].as_str().unwrap_or_default().is_empty(), "created_at is a non-empty string: {out}");
    }

    /// `query_questions` unit fixture (plan 0116 D3): a throwaway `AppState`
    /// with the `calibration_questions` table created on the in-memory
    /// `db_ro` pool (the search reads there, like `get_question`) and seeded
    /// with rows at KNOWN `derived` values. Unlike the live library (global,
    /// mutated by parallel tests' derives), the in-memory pool is private, so
    /// these assertions are exact. Every answer carries the
    /// `ANSWER-ONLY-TOKEN` to pin question-text-only matching.
    async fn seeded_query_questions_state(not_derived: &[(&str, &str)], derived: &[(&str, &str)]) -> AppState {
        let state = test_state().await;
        sqlx::query(
            "CREATE TABLE calibration_questions (id TEXT PRIMARY KEY, question TEXT NOT NULL, answer TEXT NOT NULL, created_at TEXT NOT NULL DEFAULT (datetime('now')), derived BOOLEAN NOT NULL DEFAULT 0, created_by TEXT)",
        )
        .execute(&state.db_ro)
        .await
        .expect("create the calibration_questions table in the in-memory pool");
        for (id, question) in not_derived {
            sqlx::query("INSERT INTO calibration_questions (id, question, answer, derived) VALUES (?, ?, 'ANSWER-ONLY-TOKEN', 0)")
                .bind(id)
                .bind(question)
                .execute(&state.db_ro)
                .await
                .expect("seed a not-derived row");
        }
        for (id, question) in derived {
            sqlx::query("INSERT INTO calibration_questions (id, question, answer, derived) VALUES (?, ?, 'ANSWER-ONLY-TOKEN', 1)")
                .bind(id)
                .bind(question)
                .execute(&state.db_ro)
                .await
                .expect("seed a derived row");
        }
        state
    }

    /// An (id, question) seed row.
    type SeedRow = (&'static str, &'static str);

    /// The shared five-row seed: three not-derived + two derived, in
    /// insertion order (ids `q-not-1..3`, `q-der-1..2`).
    fn five_rows() -> (Vec<SeedRow>, Vec<SeedRow>) {
        (
            vec![
                ("q-not-1", "0116 unit not-derived one"),
                ("q-not-2", "0116 unit not-derived two"),
                ("q-not-3", "0116 unit not-derived three"),
            ],
            vec![("q-der-1", "0116 unit derived one"), ("q-der-2", "0116 unit derived two")],
        )
    }

    /// Run `query_questions` on the fixture and parse the output (the
    /// `{"truncated", "limit", "questions"}` object — always JSON, so the
    /// parse cannot fail on a well-behaved run).
    async fn run_query_questions(state: &AppState, input: &serde_json::Value) -> serde_json::Value {
        let mut tx = tool_tx(state).await;
        let out = execute_tool(&mut tx, &state.db_ro, "query_questions", input, &[], "conv-test")
            .await
            .expect("query_questions succeeds on the seeded fixture");
        serde_json::from_str(&out).expect("the query_questions output is a JSON object")
    }

    /// Default (bare) call: the result is EXACTLY the `derived = 0` rows, in
    /// insertion order, with the pinned object shape — `truncated` false at
    /// this size, `limit` 10, and each question is `{id, question}` only
    /// (no answer — the model pairs the id with `get_question`).
    #[tokio::test]
    async fn query_questions_defaults_to_not_derived_only() {
        let (not_derived, derived) = five_rows();
        let state = seeded_query_questions_state(&not_derived, &derived).await;
        let result = run_query_questions(&state, &serde_json::json!({})).await;
        // The object has exactly the spec's three keys.
        let keys: Vec<&str> =
            result.as_object().expect("the output is a JSON object").keys().map(|s| s.as_str()).collect();
        let mut sorted_keys = keys.clone();
        sorted_keys.sort();
        assert_eq!(sorted_keys, vec!["limit", "questions", "truncated"], "{result}");
        assert_eq!(result["truncated"], false, "{result}");
        assert_eq!(result["limit"], 10, "{result}");
        let ids: Vec<&str> = result["questions"]
            .as_array()
            .expect("questions is an array")
            .iter()
            .map(|q| q["id"].as_str().expect("each question carries an id"))
            .collect();
        assert_eq!(ids, vec!["q-not-1", "q-not-2", "q-not-3"], "{result}");
        // Pinned per-question shape: id + question ONLY (no answer key).
        assert_eq!(
            result["questions"][0],
            serde_json::json!({ "id": "q-not-1", "question": "0116 unit not-derived one" }),
            "{result}"
        );
    }

    /// `search_deep: true` lifts the `derived = 0` restriction: the same
    /// fixture yields ALL five rows (the two derived rows appear, in
    /// insertion order after the not-derived ones).
    #[tokio::test]
    async fn query_questions_search_deep_lifts_the_derived_restriction() {
        let (not_derived, derived) = five_rows();
        let state = seeded_query_questions_state(&not_derived, &derived).await;
        let result = run_query_questions(&state, &serde_json::json!({ "search_deep": true })).await;
        assert_eq!(result["truncated"], false, "{result}");
        let ids: Vec<&str> = result["questions"]
            .as_array()
            .expect("questions is an array")
            .iter()
            .map(|q| q["id"].as_str().expect("each question carries an id"))
            .collect();
        assert_eq!(ids, vec!["q-not-1", "q-not-2", "q-not-3", "q-der-1", "q-der-2"], "{result}");
    }

    /// `query` is a case-insensitive substring over the QUESTION TEXT only:
    /// an upper-cased probe matches the not-derived rows in default mode and
    /// (with `search_deep`) all five rows; the answer-only token matches
    /// NOTHING in either mode (answers are not searched).
    #[tokio::test]
    async fn query_questions_query_is_a_case_insensitive_substring_of_question_text_only() {
        let (not_derived, derived) = five_rows();
        let state = seeded_query_questions_state(&not_derived, &derived).await;
        // Case-insensitive substring (default mode — not-derived only).
        let result = run_query_questions(&state, &serde_json::json!({ "query": "0116 UNIT NOT-DERIVED" })).await;
        let ids: Vec<&str> = result["questions"]
            .as_array()
            .expect("questions is an array")
            .iter()
            .map(|q| q["id"].as_str().expect("each question carries an id"))
            .collect();
        assert_eq!(ids, vec!["q-not-1", "q-not-2", "q-not-3"], "{result}");
        // The same probe in deep mode reaches the derived rows too.
        let result =
            run_query_questions(&state, &serde_json::json!({ "query": "0116 unit", "search_deep": true })).await;
        let ids: Vec<&str> = result["questions"]
            .as_array()
            .expect("questions is an array")
            .iter()
            .map(|q| q["id"].as_str().expect("each question carries an id"))
            .collect();
        assert_eq!(ids, vec!["q-not-1", "q-not-2", "q-not-3", "q-der-1", "q-der-2"], "{result}");
        // The answer-only token matches nothing (question text only).
        let result = run_query_questions(&state, &serde_json::json!({ "query": "ANSWER-ONLY-TOKEN" })).await;
        assert_eq!(result["questions"], serde_json::json!([]), "{result}");
        let result =
            run_query_questions(&state, &serde_json::json!({ "query": "ANSWER-ONLY-TOKEN", "search_deep": true }))
                .await;
        assert_eq!(result["questions"], serde_json::json!([]), "{result}");
    }

    /// LIKE metacharacters in `query` match LITERALLY (the `escape_like`
    /// contract): a bare `%` or `_` probe matches no row, instead of
    /// wildcard-matching every row.
    #[tokio::test]
    async fn query_questions_query_escapes_like_metacharacters() {
        let (not_derived, derived) = five_rows();
        let state = seeded_query_questions_state(&not_derived, &derived).await;
        for probe in ["%", "_"] {
            let result = run_query_questions(&state, &serde_json::json!({ "query": probe })).await;
            assert_eq!(result["questions"], serde_json::json!([]), "probe {probe}: {result}");
            let result = run_query_questions(&state, &serde_json::json!({ "query": probe, "search_deep": true })).await;
            assert_eq!(result["questions"], serde_json::json!([]), "deep probe {probe}: {result}");
        }
    }

    /// The cap: 11 not-derived rows → exactly 10 returned (the first 10 in
    /// insertion order, the 11th cut) with `truncated: true`. (Exact here —
    /// the in-memory pool has no parallel writers.)
    #[tokio::test]
    async fn query_questions_truncates_at_the_limit_with_the_flag() {
        let questions: Vec<String> = (1..=11).map(|i| format!("0116 unit truncation row {i}")).collect();
        let ids: Vec<String> = (1..=11).map(|i| format!("q-trunc-{i}")).collect();
        let not_derived: Vec<(&str, &str)> =
            ids.iter().zip(questions.iter()).map(|(id, q)| (id.as_str(), q.as_str())).collect();
        let state = seeded_query_questions_state(&not_derived, &[]).await;
        let result = run_query_questions(&state, &serde_json::json!({})).await;
        assert_eq!(result["truncated"], true, "{result}");
        assert_eq!(result["limit"], 10, "{result}");
        let returned: Vec<&str> = result["questions"]
            .as_array()
            .expect("questions is an array")
            .iter()
            .map(|q| q["id"].as_str().expect("each question carries an id"))
            .collect();
        assert_eq!(returned, (1..=10).map(|i| format!("q-trunc-{i}")).collect::<Vec<_>>(), "{result}");
        assert!(!returned.contains(&"q-trunc-11"), "the 11th row is cut: {result}");
    }

    #[tokio::test]
    async fn execute_tool_query_applications_requires_at_least_one_filter() {
        // Empty `filters` and all-null `filters` are the same: no field is
        // Some — the "no list endpoint" rule errors before any DB call.
        let state = test_state().await;
        let mut tx = tool_tx(&state).await;
        let err = execute_tool(
            &mut tx,
            &state.db_ro,
            "query_applications",
            &serde_json::json!({"filters": {}}),
            &[],
            "conv-test",
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::ValidationError(_)));
        assert!(err.to_string().contains("query_applications requires at least one filter"));
        let err = execute_tool(
            &mut tx,
            &state.db_ro,
            "query_applications",
            &serde_json::json!({
                "filters": {
                    "company": null, "job_title": null, "job_type": null, "source": null,
                    "score_min": null, "score_max": null,
                    "apply_date_from": null, "apply_date_to": null,
                    "interview_invite": null, "code_challenge": null,
                    "first_interview": null, "tech_interview": null, "declined_referred": null
                }
            }),
            &[],
            "conv-test",
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::ValidationError(_)));
        assert!(err.to_string().contains("query_applications requires at least one filter"));
    }

    /// A full `Application` for the pure formatter tests (no DB).
    fn sample_app(id: &str, score: i64, revision: i64) -> Application {
        Application {
            id: id.to_string(),
            company: format!("company-{id}"),
            company_score: None,
            llm_score: None,
            source: None,
            resume_version: None,
            job_title: None,
            job_description: None,
            applicants: None,
            cover_letter: None,
            response_delay: None,
            initial_response: None,
            interview_invite: Some(false),
            code_challenge: Some(false),
            first_interview: Some(false),
            tech_interview: Some(false),
            declined_referred: Some(false),
            score: Some(score),
            reasons: None,
            job_type: None,
            extra_stats: Some("{}".to_string()),
            revision,
        }
    }

    #[test]
    fn format_query_result_marks_each_app_then_the_json_object() {
        let apps = vec![sample_app("id-1", 1, 3), sample_app("id-2", 2, 7)];
        let out = format_query_result(&apps, false).expect("known-good sample apps serialize");
        let lines: Vec<&str> = out.split('\n').collect();
        assert_eq!(lines.len(), 3, "{out}");
        // One `read` marker line per app, in slice order (= the query's
        // ORDER BY id), at each app's current revision.
        assert_eq!(lines[0], "@@jd-app id-1 read observed:3");
        assert_eq!(lines[1], "@@jd-app id-2 read observed:7");
        // Then the compact JSON object (pinned field-for-field; the records
        // keep the struct field order the sibling `get_application` arm uses).
        // Compared as the raw line — re-serializing a parsed `Value` would
        // sort object keys alphabetically and hide the ordering we pin here.
        assert_eq!(
            lines[2],
            r#"{"truncated":false,"limit":10,"apps":[{"id":"id-1","company":"company-id-1","company_score":null,"llm_score":null,"source":null,"resume_version":null,"job_title":null,"job_description":null,"applicants":null,"cover_letter":null,"response_delay":null,"initial_response":null,"interview_invite":false,"code_challenge":false,"first_interview":false,"tech_interview":false,"declined_referred":false,"score":1,"reasons":null,"job_type":null,"extra_stats":"{}","revision":3},{"id":"id-2","company":"company-id-2","company_score":null,"llm_score":null,"source":null,"resume_version":null,"job_title":null,"job_description":null,"applicants":null,"cover_letter":null,"response_delay":null,"initial_response":null,"interview_invite":false,"code_challenge":false,"first_interview":false,"tech_interview":false,"declined_referred":false,"score":2,"reasons":null,"job_type":null,"extra_stats":"{}","revision":7}]}"#
        );
    }

    #[test]
    fn format_query_result_empty_match_is_the_bare_empty_object() {
        let out = format_query_result(&[], false).expect("empty vec serializes");
        let obj: serde_json::Value = serde_json::from_str(&out).expect("object parses");
        assert_eq!(obj["truncated"].as_bool(), Some(false), "{out}");
        assert_eq!(obj["limit"].as_i64(), Some(QUERY_RESULT_LIMIT as i64), "{out}");
        assert!(obj["apps"].as_array().expect("apps is an array").is_empty(), "{out}");
    }

    #[test]
    fn format_query_result_slices_to_the_cap_and_flags_truncated() {
        // Feed N+2 apps: the returned payload carries exactly the first N (in
        // slice order) and the flag is set. (The end-to-end cap is covered by
        // the DB-backed tests below; this pins the formatter's own slicing.)
        let n = QUERY_RESULT_LIMIT;
        let apps: Vec<Application> = (0..(n + 2)).map(|i| sample_app(&format!("id-{i}"), i as i64, i as i64)).collect();
        let out = format_query_result(&apps, true).expect("sample apps serialize");
        let lines: Vec<&str> = out.split('\n').collect();
        assert_eq!(lines.len(), n + 1, "N marker lines + the object line: {out}");
        for (i, line) in lines.iter().take(n).enumerate() {
            assert_eq!(*line, format!("@@jd-app id-{i} read observed:{i}"), "marker {i}: {line}");
        }
        let obj: serde_json::Value = serde_json::from_str(lines[n]).expect("object line parses");
        assert_eq!(obj["truncated"].as_bool(), Some(true), "{obj}");
        assert_eq!(obj["limit"].as_i64(), Some(n as i64), "{obj}");
        let ids: Vec<&str> =
            obj["apps"].as_array().expect("apps array").iter().map(|v| v["id"].as_str().expect("id")).collect();
        assert_eq!(ids, (0..n).map(|i| format!("id-{i}")).collect::<Vec<_>>(), "first N in slice order");
    }

    /// A functional in-memory `AppState` with the real `applications` schema
    /// (migrations 0001 + 0018, verbatim) seeded with four distinct rows —
    /// the DB-backed half of the `query_applications` coverage. (The shared
    /// `test_state()` pools are schema-less on purpose: the validation-only
    /// tests above error before any query runs.) It also creates the
    /// `conversations` table (0017, verbatim) with the `conv-test` row the
    /// application tools' auto-link FK validates against (sqlx 0.9 runs
    /// `PRAGMA foreign_keys` ON, matching production). The rows are distinct
    /// on every filtered property:
    ///
    /// | id      | company         | job_type   | score | invite | challenge | apply_date         | rev |
    /// |---------|-----------------|------------|-------|--------|-----------|--------------------|-----|
    /// | app-1   | Acme Corp       | full_time  | 80    | true   | false     | 2026-01-15 10:00:00 | 1   |
    /// | app-2   | Acme Widgets    | contract   | 50    | false  | false     | 2026-03-20 09:30:00 | 2   |
    /// | app-3   | Beta Labs       | full_time  | 90    | true   | true      | 2026-05-01 08:00:00 | 3   |
    /// | app-4   | Gamma Systems   | internship | 30    | false  | true      | 2026-07-04 12:00:00 | 4   |
    async fn seeded_applications_state() -> AppState {
        let db = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("failed to open in-memory sqlite pool");
        sqlx::query(
            "CREATE TABLE applications (
                id TEXT PRIMARY KEY,
                company TEXT NOT NULL,
                company_score INTEGER,
                llm_score INTEGER,
                apply_date DATETIME DEFAULT CURRENT_TIMESTAMP,
                source TEXT,
                resume_version TEXT,
                job_title TEXT,
                job_description TEXT,
                applicants INTEGER,
                cover_letter TEXT,
                response_delay INTEGER,
                initial_response TEXT,
                interview_invite BOOLEAN DEFAULT 0,
                code_challenge BOOLEAN DEFAULT 0,
                first_interview BOOLEAN DEFAULT 0,
                tech_interview BOOLEAN DEFAULT 0,
                declined_referred BOOLEAN DEFAULT 0,
                score INTEGER,
                reasons TEXT,
                job_type TEXT,
                extra_stats TEXT DEFAULT '{}',
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            )",
        )
        .execute(&db)
        .await
        .expect("failed to create the applications table");
        sqlx::query("ALTER TABLE applications ADD COLUMN revision INTEGER NOT NULL DEFAULT 0")
            .execute(&db)
            .await
            .expect("failed to add the revision column");

        // Migration 0017 (verbatim): the parent of the m2m's FK. sqlx 0.9
        // defaults `PRAGMA foreign_keys` to ON on every connection (matching
        // production), so the auto-link INSERT below validates `conv-test`
        // against this table — the seeded row is its parent.
        sqlx::query(
            "CREATE TABLE conversations (
                id TEXT NOT NULL PRIMARY KEY,
                title TEXT NOT NULL,
                model_id TEXT,
                created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
            )",
        )
        .execute(&db)
        .await
        .expect("failed to create the conversations table");
        sqlx::query("INSERT INTO conversations (id, title) VALUES (?, ?)")
            .bind("conv-test")
            .bind("Guard test conversation")
            .execute(&db)
            .await
            .expect("failed to seed the test conversation row");

        // Plan 0045 B: the auto-link target. Migration 0017 verbatim — its
        // `REFERENCES` are live: FK enforcement is ON (sqlx 0.9 default), and
        // both parent tables exist above.
        sqlx::query(
            "CREATE TABLE conversation_applications (
                conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
                application_id  TEXT NOT NULL REFERENCES applications(id) ON DELETE CASCADE,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                PRIMARY KEY (conversation_id, application_id)
            )",
        )
        .execute(&db)
        .await
        .expect("failed to create the conversation_applications table");

        // (id, company, job_type, score, interview_invite, code_challenge,
        //  apply_date, revision)
        type AppSeedRow<'a> = (&'a str, &'a str, &'a str, i64, bool, bool, &'a str, i64);
        let rows: [AppSeedRow; 4] = [
            ("app-1", "Acme Corp", "full_time", 80, true, false, "2026-01-15 10:00:00", 1),
            ("app-2", "Acme Widgets", "contract", 50, false, false, "2026-03-20 09:30:00", 2),
            ("app-3", "Beta Labs", "full_time", 90, true, true, "2026-05-01 08:00:00", 3),
            ("app-4", "Gamma Systems", "internship", 30, false, true, "2026-07-04 12:00:00", 4),
        ];
        for (id, company, job_type, score, interview_invite, code_challenge, apply_date, revision) in rows {
            sqlx::query(
                "INSERT INTO applications \
                 (id, company, job_type, score, interview_invite, code_challenge, apply_date, revision) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(id)
            .bind(company)
            .bind(job_type)
            .bind(score)
            .bind(interview_invite)
            .bind(code_challenge)
            .bind(apply_date)
            .bind(revision)
            .execute(&db)
            .await
            .expect("failed to seed an application row");
        }

        let db_ro = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("failed to open in-memory sqlite pool");
        AppState {
            db,
            db_ro,
            api_key: "test".to_string(),
            api_url: "http://localhost:1234".to_string(),
            provider_type: ProviderType::Mock,
            client: reqwest::Client::new(),
            system_prompt: String::new(),
            derive_prompt: String::new(),
            default_model: None,
            generations: std::sync::Arc::new(crate::generation::GenerationRegistry::new()),
        }
    }

    /// Wrap marker text in the one-message model input a guard scan sees: a
    /// User message whose only block is the tool_result carrying the
    /// `@@jd-app` marker line(s).
    fn input_with_marker(content: &str) -> Vec<Message> {
        vec![Message {
            role: crate::llm::MessageRole::User,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "tu_guard".to_string(),
                content: content.to_string(),
                is_error: false,
            }],
        }]
    }

    #[tokio::test]
    async fn update_guard_blocks_a_never_observed_application() {
        let state = seeded_applications_state().await;
        let mut tx = tool_tx(&state).await;
        // No marker on the input → observed 0 < live 1 → strict block.
        let err = execute_tool(
            &mut tx,
            &state.db_ro,
            "update_application",
            &serde_json::json!({ "id": "app-1", "fields": { "score": 99 } }),
            &[],
            "conv-test",
        )
        .await
        .unwrap_err();
        let msg = err.to_string();
        assert!(matches!(err, AppError::ValidationError(_)));
        assert!(msg.contains("you observed revision 0, live is 1"), "{msg}");
        // Drop the tx before the post-hoc fetch: a second acquire on the
        // single-connection pool while the tx holds its only connection
        // deadlocks (PoolTimedOut after the 30s acquire timeout).
        drop(tx);
        // The write never landed: score and revision unchanged.
        let app = fetch_application(&state.db, "app-1").await.unwrap();
        assert_eq!(app.score, Some(80));
        assert_eq!(app.revision, 1);
    }

    #[tokio::test]
    async fn update_guard_counts_the_create_marker_as_observation() {
        let state = seeded_applications_state().await;
        let mut tx = tool_tx(&state).await;
        // The model created the app this run — the create tool's own output
        // (a `write` marker at the new revision) is the observation.
        let created = execute_tool(
            &mut tx,
            &state.db_ro,
            "create_application",
            &serde_json::json!({ "fields": { "company": "Delta Inc" } }),
            &[],
            "conv-test",
        )
        .await
        .unwrap();
        let created_app: Application =
            serde_json::from_str(created.lines().last().unwrap()).expect("create result JSON");
        // Same run, same input: the update sees the write marker at revision 1.
        let input = input_with_marker(&created);
        let out = execute_tool(
            &mut tx,
            &state.db_ro,
            "update_application",
            &serde_json::json!({ "id": created_app.id, "fields": { "score": 42 } }),
            &input,
            "conv-test",
        )
        .await
        .unwrap();
        assert!(out.starts_with(&format!("@@jd-app {} write observed:2\n", created_app.id)), "{out}");
    }

    #[tokio::test]
    async fn update_guard_treats_a_notice_line_as_not_observation() {
        let state = seeded_applications_state().await;
        let mut tx = tool_tx(&state).await;
        // app-2 is seeded at revision 2. A prior notice line on the path
        // (`observed:1 notified:2`) means the model was ALERTED at revision 2
        // but never SAW it — the guard must still block (observed 1 < live 2):
        // being notified is not seeing the data.
        let input = input_with_marker("@@jd-app app-2 notice observed:1 notified:2");
        let err = execute_tool(
            &mut tx,
            &state.db_ro,
            "update_application",
            &serde_json::json!({ "id": "app-2", "fields": { "score": 10 } }),
            &input,
            "conv-test",
        )
        .await
        .unwrap_err();
        let msg = err.to_string();
        assert!(matches!(err, AppError::ValidationError(_)));
        assert!(msg.contains("you observed revision 1, live is 2"), "{msg}");
        // Drop the tx before the post-hoc fetch: a second acquire on the
        // single-connection pool while the tx holds its only connection
        // deadlocks (PoolTimedOut after the 30s acquire timeout).
        drop(tx);
        let app = fetch_application(&state.db, "app-2").await.unwrap();
        assert_eq!(app.score, Some(50));
        assert_eq!(app.revision, 2);
    }

    #[tokio::test]
    async fn update_guard_falls_through_for_an_unknown_id() {
        let state = seeded_applications_state().await;
        let mut tx = tool_tx(&state).await;
        // The guard's revision lookup returns None (no row) → the pre-check
        // (`assert_application_exists`) emits the 404 `NotFound`, not a guard
        // error.
        let err = execute_tool(
            &mut tx,
            &state.db_ro,
            "update_application",
            &serde_json::json!({ "id": "ghost", "fields": { "score": 1 } }),
            &[],
            "conv-test",
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::NotFound(_)));
        assert!(err.to_string().contains("application ghost not found"));
    }
}
