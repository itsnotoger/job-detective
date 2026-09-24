//! Native tool-calling registry + executor (plan 0041 / Phase 2; the
//! `puzzle` tool replaces `poc_echo` in plan 0069).
//!
//! A canonical registry of the tools the model may call, plus a pure
//! dispatcher. The PoC ships exactly one tool (`puzzle`); the registry is
//! the seam where the real tools (`execute_sql`, `update_application`, …) land
//! in later sub-plans. The puzzle is deliberately failure-prone: a wrong input
//! yields a clear, machine-readable `AppError` whose `Display` text carries
//! positional hints, so a (real or mock) model can read the error and correct
//! itself — the fixture for the failure-transport matrix (plan 0069). Unknown
//! tool names are a clear `AppError` — never a silent ignore/fallback.

use serde::Serialize;

use crate::content::ContentBlock;
use crate::db::AppState;
use crate::error::AppError;
use crate::handlers::apps::{
    apply_application_update, create_application_row, fetch_application, fetch_application_revision,
    query_applications,
};
use crate::llm::Message;
use crate::models::{Application, ApplicationQuery};
use crate::staleness::scan_block_lists;

/// A tool the model may call. Mirrors the provider wire shape (name +
/// description + JSON-schema input), which is exactly what `call_llm` embeds in
/// the top-level `tools` array (per provider). `Serialize` is the GET /tools
/// wire shape — the frontend's top-bar toggle renders one checkbox per entry.
#[derive(Debug, Clone, Serialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
}

/// The `query_applications` model-bound result cap (plan 0078 Inc 2): at most
/// this many matching records are returned. The tool fetches `N+1` rows and
/// flags `truncated` when more matched, so the model pages in with narrower
/// filters instead of receiving the whole table. `22 fields/row × 10` keeps
/// the payload small for the local model (the in-repo `ROW_CAP = 1000` in
/// apps.rs governs raw SQL, not model-bound tool output).
pub const QUERY_RESULT_LIMIT: usize = 10;

/// The full canonical registry — every tool the app knows about. The client's
/// enabled subset is resolved against this via [`specs_for`].
/// The PoC lock's 4-character code (plan 0069). Thematic: PoC, leet nine.
/// A compile-time constant — a stateful "locked/unlocked" puzzle would couple
/// the tool to conversation state the run model doesn't have.
const PUZZLE_CODE: &str = "P0C9";

/// The `fields` sub-schema shared by the `update_application` and
/// `create_application` specs (plan 0043 Inc 5): one property per writable
/// `ApplicationInput`/`ApplicationUpdate` field, in field order, each a bare
/// `{"type": ...}`. The values are validated by the backend on deserialize —
/// the schema tells the model the shape. `serde_json::json!` preserves
/// property order, so the GET /tools wire shape is stable.
fn field_props() -> serde_json::Value {
    serde_json::json!({
        "company": { "type": "string" },
        "company_score": { "type": "integer" },
        "llm_score": { "type": "integer" },
        "source": { "type": "string" },
        "resume_version": { "type": "string" },
        "job_title": { "type": "string" },
        "job_description": { "type": "string" },
        "applicants": { "type": "integer" },
        "cover_letter": { "type": "string" },
        "response_delay": { "type": "integer" },
        "initial_response": { "type": "string" },
        "interview_invite": { "type": "boolean" },
        "code_challenge": { "type": "boolean" },
        "first_interview": { "type": "boolean" },
        "tech_interview": { "type": "boolean" },
        "declined_referred": { "type": "boolean" },
        "score": { "type": "integer" },
        "reasons": { "type": "string" },
        "job_type": { "type": "string" },
        "extra_stats": { "type": "string" }
    })
}

pub fn all_specs() -> Vec<ToolSpec> {
    vec![ToolSpec {
        name: "puzzle".to_string(),
        description: "Opens the PoC lock by submitting the 4-character code. A wrong code returns an error naming how many positions are wrong and, per wrong position, the expected character — read it to correct the code.".to_string(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "code": { "type": "string", "description": "The 4-character lock code to submit." }
            },
            "required": ["code"]
        }),
    }, ToolSpec {
        name: "get_application".to_string(),
        description: "Fetches the full record of a single application by id: company, role, every score, the pipeline stage, and extra stats. Call this to reason about the current state of one application.".to_string(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "id": { "type": "string", "description": "The application id (UUID) to fetch." }
            },
            "required": ["id"]
        }),
    }, ToolSpec {
        name: "update_application".to_string(),
        description: "Partially updates an existing application. Only the fields present in `fields` are changed (absent/null fields are untouched); any real change bumps the application's revision, a no-op does not. Returns the updated record.".to_string(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "id": { "type": "string", "description": "The application id (UUID) to update." },
                "fields": {
                    "type": "object",
                    "description": "The fields to set; only listed fields are changed.",
                    "properties": field_props()
                }
            },
            "required": ["id", "fields"]
        }),
    }, ToolSpec {
        name: "create_application".to_string(),
        description: "Creates a new application record from the given fields (starting at revision 1) and returns the created record.".to_string(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "fields": {
                    "type": "object",
                    "description": "The application fields to create.",
                    "properties": field_props(),
                    "required": ["company"]
                }
            },
            "required": ["fields"]
        }),
    }, ToolSpec {
        name: "query_applications".to_string(),
        description: "Searches applications by structured property filters (NOT raw SQL): case-insensitive substring matches on company / job_title / job_type / source, a score range, an apply_date range, and exact matches on the pipeline-stage booleans. Returns up to 10 matching records in id order (the result is flagged truncated if more match) and stamps each returned one as read at its current revision — narrow your filters to page in. At least one filter is required — there is no unfiltered list.".to_string(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "filters": {
                    "type": "object",
                    "description": "The property filters; every field is optional, at least one is required.",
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
            },
            "required": ["filters"]
        }),
    }]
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
    let detail = format!(
        "{{\"truncated\":{truncated},\"limit\":{},\"apps\":{apps_json}}}",
        QUERY_RESULT_LIMIT
    );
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
        let spec = all
            .iter()
            .find(|s| &s.name == name)
            .cloned()
            .ok_or_else(|| {
                AppError::ValidationError(format!(
                    "unknown tool in enabled set: {name} (registry knows: {})",
                    all.iter()
                        .map(|s| s.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            })?;
        out.push(spec);
    }
    Ok(out)
}

/// Dispatch a tool call by name and return its string result. Stateful: the
/// caller's `AppState` is threaded through for tools that touch the DB
/// (plan 0043 Inc 3: `get_application`). `puzzle` opens the PoC lock: a
/// correct `code` returns "lock open"; a wrong one returns a clear `AppError`
/// whose `Display` text names how many positions are wrong and, per wrong
/// position, the expected character (the hint the model reads to correct
/// itself). `get_application` fetches the full row for `id` (404-shaped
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
pub async fn execute_tool(
    state: &AppState,
    name: &str,
    input: &serde_json::Value,
    messages: &[Message],
) -> Result<String, AppError> {
    match name {
        "puzzle" => {
            let code = input.get("code").and_then(|v| v.as_str()).ok_or_else(|| {
                AppError::InternalError(anyhow::anyhow!(
                    "puzzle: input must be an object with a string `code` field; got input = {input}"
                ))
            })?;
            // The error template below is machine-readable AND human-readable —
            // it is the contract the mock parser (llm/mock.rs) and a real model both
            // rely on: one `pos {i} expected '{c}' (got '{g}')` clause per wrong
            // position, in position order.
            if code.len() != 4 {
                return Err(AppError::InternalError(anyhow::anyhow!(
                    "puzzle: the code must be exactly 4 characters (got {})",
                    code.len()
                )));
            }
            let mut wrong: Vec<(usize, char, char)> = Vec::new();
            for (i, (got, expected)) in code.chars().zip(PUZZLE_CODE.chars()).enumerate() {
                if got != expected {
                    wrong.push((i, expected, got));
                }
            }
            if wrong.is_empty() {
                return Ok("lock open".to_string());
            }
            let clauses = wrong
                .iter()
                .map(|(i, expected, got)| format!("pos {i} expected '{expected}' (got '{got}')"))
                .collect::<Vec<_>>()
                .join(", ");
            Err(AppError::InternalError(anyhow::anyhow!(
                "puzzle: {} of 4 positions wrong: {}",
                wrong.len(),
                clauses
            )))
        }
        "get_application" => {
            let id = input
                .get("id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| AppError::ValidationError("get_application requires a string `id`".to_string()))?;
            let app = fetch_application(state, id).await?;
            let marker = format!("@@jd-app {} read observed:{}", app.id, app.revision);
            let detail = serde_json::to_string(&app)
                .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize application: {e}")))?;
            Ok(format!("{marker}\n{detail}"))
        }
        "create_application" => {
            // `fields` must be a JSON object; a missing or non-object value is
            // a clear ValidationError before any DB call (no fallback).
            let fields_value = input
                .get("fields")
                .filter(|v| v.is_object())
                .ok_or_else(|| {
                    AppError::ValidationError(
                        "create_application requires an object `fields`".to_string(),
                    )
                })?;
            let fields: crate::models::ApplicationInput =
                serde_json::from_value(fields_value.clone()).map_err(|e| {
                    AppError::ValidationError(format!("create_application: invalid `fields`: {e}"))
                })?;
            // Shared write path (plan 0043 Inc 5): the same INSERT the
            // `POST /applications` handler runs, revision seeded to 1.
            let app_id = create_application_row(state, &fields).await?;
            let app = fetch_application(state, &app_id).await?;
            let marker = format!("@@jd-app {} write observed:{}", app.id, app.revision);
            let detail = serde_json::to_string(&app)
                .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize application: {e}")))?;
            Ok(format!("{marker}\n{detail}"))
        }
        "update_application" => {
            let id = input
                .get("id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    AppError::ValidationError("update_application requires a string `id`".to_string())
                })?;
            // Absent `fields` is an empty object (a no-op update); a present
            // but non-object `fields` fails deserialization below with the
            // raw serde detail — no silent default.
            let fields_value = input
                .get("fields")
                .cloned()
                .unwrap_or(serde_json::Value::Object(serde_json::Map::new()));
            let fields: crate::models::ApplicationUpdate =
                serde_json::from_value(fields_value).map_err(|e| {
                    AppError::ValidationError(format!("update_application: invalid `fields`: {e}"))
                })?;
            // Staleness write guard (plan 0078 Inc 4): block the write when the
            // model's observed revision for this id is below the live one.
            // STRICT semantics: never-observed → observed 0 → blocked (the
            // model must call get_application first). `observed` is the max
            // read/write marker over the full model input — notice lines
            // contribute `notified` only, so being alerted to a change is NOT
            // seeing the data (only a fresh read/write marker unblocks).
            // `None` (unknown id) falls through: `apply_application_update`'s
            // pre-check emits the 404 `NotFound` with the raw id.
            if let Some(live) = fetch_application_revision(state, id).await? {
                let block_lists: Vec<&[ContentBlock]> =
                    messages.iter().map(|m| m.content.as_slice()).collect();
                let observed = scan_block_lists(&block_lists)
                    .get(id)
                    .map(|rec| rec.observed)
                    .unwrap_or(0);
                if observed < live {
                    return Err(AppError::ValidationError(format!(
                        "Application {id} changed since you last saw it (you observed revision {observed}, live is {live}) — call get_application first."
                    )));
                }
            }
            // Shared write path (plan 0043 Inc 5): the same whitelisted UPDATE
            // the `PUT /applications/:id` handler runs — bump-on-write, no-op
            // detection, and a 404 `NotFound` for a missing id all propagate
            // via `?` (the returned count is not part of the tool result).
            apply_application_update(state, id, &fields).await?;
            let app = fetch_application(state, id).await?;
            let marker = format!("@@jd-app {} write observed:{}", app.id, app.revision);
            let detail = serde_json::to_string(&app)
                .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize application: {e}")))?;
            Ok(format!("{marker}\n{detail}"))
        }
        "query_applications" => {
            // `filters` must be a JSON object; a missing or non-object value
            // is a clear ValidationError before any DB call (no fallback).
            let filters_value = input
                .get("filters")
                .filter(|v| v.is_object())
                .ok_or_else(|| {
                    AppError::ValidationError(
                        "query_applications requires an object `filters`".to_string(),
                    )
                })?;
            let query: ApplicationQuery =
                serde_json::from_value(filters_value.clone()).map_err(|e| {
                    AppError::ValidationError(format!(
                        "query_applications: invalid `filters`: {e}"
                    ))
                })?;
            // The "no list endpoint" rule (plan 0043): at least one filter
            // field must be present-and-non-null, checked before any DB call.
            if !query.has_any_filter() {
                return Err(AppError::ValidationError(
                    "query_applications requires at least one filter".to_string(),
                ));
            }
            // Cap (plan 0078 Inc 2): fetch `N+1` at the SQL level so we can
            // detect truncation without loading the whole matched set, then
            // return the first `N` and flag `truncated` when a `(N+1)`th row
            // exists. `format_query_result` slices to the returned `N` itself.
            let fetched = query_applications(state, &query, Some((QUERY_RESULT_LIMIT + 1) as i64))
                .await?;
            let truncated = fetched.len() > QUERY_RESULT_LIMIT;
            format_query_result(&fetched, truncated)
        }
        other => Err(AppError::InternalError(anyhow::anyhow!(
            "unknown tool requested by model: {other}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::ProviderType;

    /// Throwaway `AppState` for the `execute_tool` unit tests. The `puzzle`
    /// path never touches the DB, so in-memory pools keep these unit tests
    /// independent of the live `./data` database (the validation-only
    /// `get_application` cases error before any query runs).
    async fn test_state() -> AppState {
        let in_memory = || {
            sqlx::sqlite::SqlitePoolOptions::new()
                .max_connections(1)
                .connect("sqlite::memory:")
        };
        let db = in_memory()
            .await
            .expect("failed to open in-memory sqlite pool");
        let db_ro = in_memory()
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
            default_model: None,
        }
    }

    #[test]
    fn registry_has_exactly_five_tools() {
        let specs = all_specs();
        assert_eq!(specs.len(), 5);
        // Order preserved: `puzzle` first (the mock provider's tool shape is
        // keyed off `tools[0]`), `get_application` second, then the write
        // tools `update_application` and `create_application` (plan 0043
        // Inc 5), then `query_applications` (Inc 6).
        assert_eq!(specs[0].name, "puzzle");
        assert_eq!(specs[1].name, "get_application");
        assert_eq!(specs[2].name, "update_application");
        assert_eq!(specs[3].name, "create_application");
        assert_eq!(specs[4].name, "query_applications");
        // The puzzle schema is a JSON object with a required `code` string
        // property.
        assert_eq!(specs[0].input_schema["type"], "object");
        assert!(specs[0].input_schema["properties"]["code"].is_object());
        assert_eq!(specs[0].input_schema["required"][0], "code");
        // The get_application schema requires a string `id` property.
        assert_eq!(specs[1].input_schema["type"], "object");
        assert!(specs[1].input_schema["properties"]["id"].is_object());
        assert_eq!(specs[1].input_schema["required"][0], "id");
        // The query_applications schema requires the `filters` object.
        assert_eq!(specs[4].input_schema["type"], "object");
        assert!(specs[4].input_schema["properties"]["filters"].is_object());
        assert_eq!(specs[4].input_schema["required"][0], "filters");
    }

    #[test]
    fn specs_for_resolves_in_order_and_rejects_unknown() {
        let ok = specs_for(&["puzzle".to_string()]).unwrap();
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].name, "puzzle");

        // An unknown name is a clear error naming it — no silent drop.
        let err = specs_for(&["puzzle".to_string(), "nope".to_string()]).unwrap_err();
        assert!(err.to_string().contains("nope"));
        // Even a lone unknown name fails (the whole call errors, not a filter).
        assert!(specs_for(&["nope".to_string()]).is_err());
    }

    #[tokio::test]
    async fn execute_tool_puzzle_correct_code_opens_the_lock() {
        let state = test_state().await;
        let out = execute_tool(&state, "puzzle", &serde_json::json!({"code": "P0C9"}), &[]).await.unwrap();
        assert_eq!(out, "lock open");
    }

    #[tokio::test]
    async fn execute_tool_puzzle_wrong_length_names_the_length() {
        let state = test_state().await;
        // Too short.
        let err = execute_tool(&state, "puzzle", &serde_json::json!({"code": "P0C"}), &[]).await.unwrap_err();
        assert_eq!(
            err.to_string(),
            "Internal error: puzzle: the code must be exactly 4 characters (got 3)"
        );
        // Too long.
        let err = execute_tool(&state, "puzzle", &serde_json::json!({"code": "P0C9X"}), &[]).await.unwrap_err();
        assert_eq!(
            err.to_string(),
            "Internal error: puzzle: the code must be exactly 4 characters (got 5)"
        );
    }

    #[tokio::test]
    async fn execute_tool_puzzle_wrong_positions_emit_the_hint_template() {
        let state = test_state().await;
        // All four positions wrong (the plan's example).
        let err = execute_tool(&state, "puzzle", &serde_json::json!({"code": "XXXX"}), &[]).await.unwrap_err();
        assert_eq!(
            err.to_string(),
            "Internal error: puzzle: 4 of 4 positions wrong: pos 0 expected 'P' (got 'X'), \
             pos 1 expected '0' (got 'X'), pos 2 expected 'C' (got 'X'), \
             pos 3 expected '9' (got 'X')"
        );
        // A partial correction: only position 2 wrong.
        let err = execute_tool(&state, "puzzle", &serde_json::json!({"code": "P0Z9"}), &[]).await.unwrap_err();
        assert_eq!(
            err.to_string(),
            "Internal error: puzzle: 1 of 4 positions wrong: pos 2 expected 'C' (got 'Z')"
        );
    }

    #[tokio::test]
    async fn execute_tool_puzzle_bad_input_shape_and_unknown_tool() {
        let state = test_state().await;
        // Missing `code`.
        assert!(execute_tool(&state, "puzzle", &serde_json::json!({}), &[]).await.is_err());
        // `code` not a string → the error carries the raw input.
        let err = execute_tool(&state, "puzzle", &serde_json::json!({"code": 42}), &[]).await.unwrap_err();
        assert!(err
            .to_string()
            .contains("puzzle: input must be an object with a string `code` field"));
        // Unknown tool.
        assert!(execute_tool(&state, "nope", &serde_json::json!({}), &[]).await.is_err());
    }

    #[tokio::test]
    async fn execute_tool_get_application_requires_a_string_id() {
        // The validation guard fires before any DB round-trip: a missing `id`
        // is a ValidationError naming the contract (and a non-string `id` is
        // one too — both error before the pool is ever touched).
        let state = test_state().await;
        let err = execute_tool(&state, "get_application", &serde_json::json!({}), &[]).await.unwrap_err();
        assert!(matches!(err, AppError::ValidationError(_)));
        assert!(err.to_string().contains("get_application requires a string `id`"));
        let err = execute_tool(&state, "get_application", &serde_json::json!({"id": 42}), &[]).await.unwrap_err();
        assert!(matches!(err, AppError::ValidationError(_)));
        assert!(err.to_string().contains("get_application requires a string `id`"));
    }

    #[tokio::test]
    async fn execute_tool_update_application_requires_a_string_id() {
        // The validation guard fires before any DB round-trip: a missing `id`
        // is a ValidationError naming the contract (and a non-string `id` is
        // one too — both error before the pool is ever touched).
        let state = test_state().await;
        let err = execute_tool(&state, "update_application", &serde_json::json!({"fields": {}}), &[]).await.unwrap_err();
        assert!(matches!(err, AppError::ValidationError(_)));
        assert!(err.to_string().contains("update_application requires a string `id`"));
        let err = execute_tool(&state, "update_application", &serde_json::json!({"id": 42, "fields": {}}), &[]).await.unwrap_err();
        assert!(matches!(err, AppError::ValidationError(_)));
        assert!(err.to_string().contains("update_application requires a string `id`"));
    }

    #[tokio::test]
    async fn execute_tool_create_application_requires_a_fields_object() {
        // The validation guard fires before any DB round-trip: a missing
        // `fields` (and a non-object one) is a ValidationError naming the
        // contract — both error before the pool is ever touched.
        let state = test_state().await;
        let err = execute_tool(&state, "create_application", &serde_json::json!({}), &[]).await.unwrap_err();
        assert!(matches!(err, AppError::ValidationError(_)));
        assert!(err.to_string().contains("create_application requires an object `fields`"));
        let err = execute_tool(&state, "create_application", &serde_json::json!({"fields": "acme"}), &[]).await.unwrap_err();
        assert!(matches!(err, AppError::ValidationError(_)));
        assert!(err.to_string().contains("create_application requires an object `fields`"));
    }

    #[tokio::test]
    async fn execute_tool_query_applications_requires_a_filters_object() {
        // The validation guard fires before any DB round-trip: a missing
        // `filters` (and a non-object one) is a ValidationError naming the
        // contract — both error before the pool is ever touched.
        let state = test_state().await;
        let err = execute_tool(&state, "query_applications", &serde_json::json!({}), &[]).await.unwrap_err();
        assert!(matches!(err, AppError::ValidationError(_)));
        assert!(err.to_string().contains("query_applications requires an object `filters`"));
        let err = execute_tool(&state, "query_applications", &serde_json::json!({"filters": "acme"}), &[]).await.unwrap_err();
        assert!(matches!(err, AppError::ValidationError(_)));
        assert!(err.to_string().contains("query_applications requires an object `filters`"));
    }

    #[tokio::test]
    async fn execute_tool_query_applications_requires_at_least_one_filter() {
        // Empty `filters` and all-null `filters` are the same: no field is
        // Some — the "no list endpoint" rule errors before any DB call.
        let state = test_state().await;
        let err = execute_tool(&state, "query_applications", &serde_json::json!({"filters": {}}), &[]).await.unwrap_err();
        assert!(matches!(err, AppError::ValidationError(_)));
        assert!(err.to_string().contains("query_applications requires at least one filter"));
        let err = execute_tool(
            &state,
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
        let ids: Vec<&str> = obj["apps"].as_array().expect("apps array").iter().map(|v| v["id"].as_str().expect("id")).collect();
        assert_eq!(ids, (0..n).map(|i| format!("id-{i}")).collect::<Vec<_>>(), "first N in slice order");
    }

    /// A functional in-memory `AppState` with the real `applications` schema
    /// (migrations 0001 + 0018, verbatim) seeded with four distinct rows —
    /// the DB-backed half of the `query_applications` coverage. (The shared
    /// `test_state()` pools are schema-less on purpose: the validation-only
    /// tests above error before any query runs.) The rows are distinct on
    /// every filtered property:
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

        // (id, company, job_type, score, interview_invite, code_challenge,
        //  apply_date, revision)
        let rows: [(&str, &str, &str, i64, bool, bool, &str, i64); 4] = [
            ("app-1", "Acme Corp", "full_time", 80, true, false, "2026-01-15 10:00:00", 1),
            ("app-2", "Acme Widgets", "contract", 50, false, false, "2026-03-20 09:30:00", 2),
            ("app-3", "Beta Labs", "full_time", 90, true, true, "2026-05-01 08:00:00", 3),
            ("app-4", "Gamma Systems", "internship", 30, false, true, "2026-07-04 12:00:00", 4),
        ];
        for (id, company, job_type, score, interview_invite, code_challenge, apply_date, revision) in rows
        {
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
            default_model: None,
        }
    }

    /// Asserts a `query_applications` tool result: exactly one `read` marker
    /// line per expected `(id, revision)` in order, then a JSON object that is
    /// non-truncated (the filter tests match ≤ `N` apps), carries the cap as
    /// `limit`, and whose `apps` array holds exactly those ids.
    fn assert_query_result(result: &str, expected: &[(&str, i64)]) {
        let lines: Vec<&str> = result.split('\n').collect();
        assert_eq!(
            lines.len(),
            expected.len() + 1,
            "one marker line per returned app + the JSON object line: {result}"
        );
        for (i, line) in lines.iter().take(expected.len()).enumerate() {
            let (id, revision) = expected[i];
            assert_eq!(*line, format!("@@jd-app {id} read observed:{revision}"));
        }
        let obj: serde_json::Value =
            serde_json::from_str(lines[expected.len()]).expect("last line is the JSON object");
        assert_eq!(obj["truncated"].as_bool(), Some(false), "non-truncated: {obj}");
        assert_eq!(obj["limit"].as_i64(), Some(QUERY_RESULT_LIMIT as i64), "{obj}");
        let ids: Vec<&str> = obj
            ["apps"]
            .as_array()
            .expect("the object carries an `apps` array")
            .iter()
            .map(|v| v["id"].as_str().expect("each record carries its id"))
            .collect();
        let expected_ids: Vec<&str> = expected.iter().map(|(id, _)| *id).collect();
        assert_eq!(
            ids, expected_ids,
            "the apps array carries exactly the matched ids, id-ordered: {obj}"
        );
    }

    #[tokio::test]
    async fn execute_tool_query_applications_filters_and_stamps_read_markers() {
        let state = seeded_applications_state().await;

        // Company substring — the lowercase input matches the mixed-case
        // stored values (SQLite LIKE is case-insensitive for ASCII).
        let out = execute_tool(
            &state,
            "query_applications",
            &serde_json::json!({ "filters": { "company": "acme" } }),
            &[],
        )
        .await
        .unwrap();
        assert_query_result(&out, &[("app-1", 1), ("app-2", 2)]);

        // Score range (inclusive bounds; NULL-score rows would be excluded).
        let out = execute_tool(
            &state,
            "query_applications",
            &serde_json::json!({ "filters": { "score_min": 60, "score_max": 90 } }),
            &[],
        )
        .await
        .unwrap();
        assert_query_result(&out, &[("app-1", 1), ("app-3", 3)]);

        // Boolean exact match.
        let out = execute_tool(
            &state,
            "query_applications",
            &serde_json::json!({ "filters": { "code_challenge": true } }),
            &[],
        )
        .await
        .unwrap();
        assert_query_result(&out, &[("app-3", 3), ("app-4", 4)]);

        // apply_date range — date-only bounds; lexicographic comparison of
        // the canonical `YYYY-MM-DD HH:MM:SS` UTC text is chronological.
        let out = execute_tool(
            &state,
            "query_applications",
            &serde_json::json!({
                "filters": { "apply_date_from": "2026-03-01", "apply_date_to": "2026-06-30" }
            }),
            &[],
        )
        .await
        .unwrap();
        assert_query_result(&out, &[("app-2", 2), ("app-3", 3)]);

        // Combined filters (AND): company substring + score floor — app-2
        // matches the company but not the floor.
        let out = execute_tool(
            &state,
            "query_applications",
            &serde_json::json!({ "filters": { "company": "acme", "score_min": 60 } }),
            &[],
        )
        .await
        .unwrap();
        assert_query_result(&out, &[("app-1", 1)]);
    }

    /// A functional in-memory `AppState` with the real `applications` schema
    /// (same DDL as `seeded_applications_state`) seeded with `count` rows that
    /// all match the company filter `capco` — the DB-backed half of the cap
    /// coverage. Zero-padded ids (`cap-000`, `cap-001`, …) keep the query's
    /// `ORDER BY id` lexicographic order equal to the numeric/insertion order,
    /// so "first N" is unambiguous.
    async fn seeded_many_applications_state(count: usize) -> AppState {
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
        for i in 0..count {
            sqlx::query(
                "INSERT INTO applications \
                 (id, company, job_type, score, apply_date, revision) \
                 VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(format!("cap-{i:03}"))
            .bind(format!("Capco {i:03}"))
            .bind("full_time")
            .bind(i as i64)
            .bind("2026-01-01 00:00:00")
            .bind(i as i64)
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
            default_model: None,
        }
    }

    /// The DB-backed cap: seed `N+2` matching apps → the tool returns exactly
    /// `N` (the first in id order), flags `truncated == true`, and stamps
    /// `read` markers ONLY for the returned apps (truncated-away rows stay
    /// untracked).
    #[tokio::test]
    async fn query_applications_caps_at_the_limit_and_flags_truncated() {
        let n = QUERY_RESULT_LIMIT;
        let state = seeded_many_applications_state(n + 2).await;
        let out = execute_tool(
            &state,
            "query_applications",
            &serde_json::json!({ "filters": { "company": "capco" } }),
            &[],
        )
        .await
        .unwrap();
        let lines: Vec<&str> = out.split('\n').collect();
        assert_eq!(
            lines.len(),
            n + 1,
            "N marker lines + the object line (truncated-away rows unmarked): {out}"
        );
        // Markers cover exactly the first N in id order, at each app's
        // revision (== its index for this fixture).
        for (i, line) in lines.iter().take(n).enumerate() {
            assert_eq!(*line, format!("@@jd-app cap-{i:03} read observed:{i}"), "marker {i}: {line}");
        }
        let obj: serde_json::Value = serde_json::from_str(lines[n]).expect("object line parses");
        assert_eq!(obj["truncated"].as_bool(), Some(true), "{obj}");
        assert_eq!(obj["limit"].as_i64(), Some(n as i64), "{obj}");
        let ids: Vec<&str> = obj["apps"]
            .as_array()
            .expect("apps array present")
            .iter()
            .map(|v| v["id"].as_str().expect("id present"))
            .collect();
        assert_eq!(ids.len(), n, "exactly N apps returned");
        assert_eq!(
            ids,
            (0..n).map(|i| format!("cap-{i:03}")).collect::<Vec<_>>(),
            "the first N in id order"
        );
    }

    /// Below the cap: seed `N-1` matching apps → all present, `truncated
    /// == false`.
    #[tokio::test]
    async fn query_applications_below_the_limit_is_not_truncated() {
        let n = QUERY_RESULT_LIMIT;
        let state = seeded_many_applications_state(n - 1).await;
        let out = execute_tool(
            &state,
            "query_applications",
            &serde_json::json!({ "filters": { "company": "capco" } }),
            &[],
        )
        .await
        .unwrap();
        let lines: Vec<&str> = out.split('\n').collect();
        assert_eq!(lines.len(), (n - 1) + 1, "N-1 marker lines + the object line: {out}");
        for (i, line) in lines.iter().take(n - 1).enumerate() {
            assert_eq!(*line, format!("@@jd-app cap-{i:03} read observed:{i}"), "marker {i}: {line}");
        }
        let obj: serde_json::Value = serde_json::from_str(lines[n - 1]).expect("object line parses");
        assert_eq!(obj["truncated"].as_bool(), Some(false), "{obj}");
        assert_eq!(obj["limit"].as_i64(), Some(n as i64), "{obj}");
        let ids: Vec<&str> = obj["apps"]
            .as_array()
            .expect("apps array present")
            .iter()
            .map(|v| v["id"].as_str().expect("id present"))
            .collect();
        assert_eq!(
            ids,
            (0..(n - 1)).map(|i| format!("cap-{i:03}")).collect::<Vec<_>>(),
            "all N-1 present"
        );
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
        // No marker on the input → observed 0 < live 1 → strict block.
        let err = execute_tool(
            &state,
            "update_application",
            &serde_json::json!({ "id": "app-1", "fields": { "score": 99 } }),
            &[],
        )
        .await
        .unwrap_err();
        let msg = err.to_string();
        assert!(matches!(err, AppError::ValidationError(_)));
        assert!(msg.contains("you observed revision 0, live is 1"), "{msg}");
        // The write never landed: score and revision unchanged.
        let app = fetch_application(&state, "app-1").await.unwrap();
        assert_eq!(app.score, Some(80));
        assert_eq!(app.revision, 1);
    }

    #[tokio::test]
    async fn update_guard_blocks_when_the_observed_revision_lags_the_live_one() {
        let state = seeded_applications_state().await;
        // The model last read app-1 at revision 1 ...
        let input = input_with_marker("@@jd-app app-1 read observed:1\n{\"id\":\"app-1\"}");
        // ... and the row moved on to revision 2 (an external write).
        sqlx::query("UPDATE applications SET revision = revision + 1 WHERE id = 'app-1'")
            .execute(&state.db)
            .await
            .expect("test bump of app-1");
        let err = execute_tool(
            &state,
            "update_application",
            &serde_json::json!({ "id": "app-1", "fields": { "score": 99 } }),
            &input,
        )
        .await
        .unwrap_err();
        let msg = err.to_string();
        assert!(matches!(err, AppError::ValidationError(_)));
        assert!(msg.contains("you observed revision 1, live is 2"), "{msg}");
        // The blocked write left the row exactly where the external write put it.
        let app = fetch_application(&state, "app-1").await.unwrap();
        assert_eq!(app.score, Some(80));
        assert_eq!(app.revision, 2);
    }

    #[tokio::test]
    async fn update_guard_passes_when_the_observed_revision_is_current() {
        let state = seeded_applications_state().await;
        // The model read app-1 at revision 1 — the live revision.
        let input = input_with_marker("@@jd-app app-1 read observed:1\n{\"id\":\"app-1\"}");
        let out = execute_tool(
            &state,
            "update_application",
            &serde_json::json!({ "id": "app-1", "fields": { "score": 99 } }),
            &input,
        )
        .await
        .unwrap();
        // The write landed and stamped itself: revision 1 → 2.
        assert!(out.starts_with("@@jd-app app-1 write observed:2\n"), "{out}");
        let app = fetch_application(&state, "app-1").await.unwrap();
        assert_eq!(app.score, Some(99));
        assert_eq!(app.revision, 2);
    }

    #[tokio::test]
    async fn update_guard_counts_the_create_marker_as_observation() {
        let state = seeded_applications_state().await;
        // The model created the app this run — the create tool's own output
        // (a `write` marker at the new revision) is the observation.
        let created = execute_tool(
            &state,
            "create_application",
            &serde_json::json!({ "fields": { "company": "Delta Inc" } }),
            &[],
        )
        .await
        .unwrap();
        let created_app: Application =
            serde_json::from_str(created.lines().last().unwrap()).expect("create result JSON");
        // Same run, same input: the update sees the write marker at revision 1.
        let input = input_with_marker(&created);
        let out = execute_tool(
            &state,
            "update_application",
            &serde_json::json!({ "id": created_app.id, "fields": { "score": 42 } }),
            &input,
        )
        .await
        .unwrap();
        assert!(
            out.starts_with(&format!("@@jd-app {} write observed:2\n", created_app.id)),
            "{out}"
        );
    }

    #[tokio::test]
    async fn update_guard_treats_a_notice_line_as_not_observation() {
        let state = seeded_applications_state().await;
        // app-2 is seeded at revision 2. A prior notice line on the path
        // (`observed:1 notified:2`) means the model was ALERTED at revision 2
        // but never SAW it — the guard must still block (observed 1 < live 2):
        // being notified is not seeing the data.
        let input = input_with_marker("@@jd-app app-2 notice observed:1 notified:2");
        let err = execute_tool(
            &state,
            "update_application",
            &serde_json::json!({ "id": "app-2", "fields": { "score": 10 } }),
            &input,
        )
        .await
        .unwrap_err();
        let msg = err.to_string();
        assert!(matches!(err, AppError::ValidationError(_)));
        assert!(msg.contains("you observed revision 1, live is 2"), "{msg}");
        let app = fetch_application(&state, "app-2").await.unwrap();
        assert_eq!(app.score, Some(50));
        assert_eq!(app.revision, 2);
    }

    #[tokio::test]
    async fn update_guard_falls_through_for_an_unknown_id() {
        let state = seeded_applications_state().await;
        // The guard's revision lookup returns None (no row) → the shared
        // write path's pre-check emits the 404 `NotFound`, not a guard error.
        let err = execute_tool(
            &state,
            "update_application",
            &serde_json::json!({ "id": "ghost", "fields": { "score": 1 } }),
            &[],
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::NotFound(_)));
        assert!(err.to_string().contains("application ghost not found"));
    }
}
