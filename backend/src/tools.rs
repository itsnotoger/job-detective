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

use crate::db::AppState;
use crate::error::AppError;
use crate::handlers::apps::{apply_application_update, create_application_row, fetch_application};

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
    }]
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
pub async fn execute_tool(
    state: &AppState,
    name: &str,
    input: &serde_json::Value,
) -> Result<String, AppError> {
    match name {
        "puzzle" => {
            let code = input.get("code").and_then(|v| v.as_str()).ok_or_else(|| {
                AppError::InternalError(anyhow::anyhow!(
                    "puzzle: input must be an object with a string `code` field; got input = {input}"
                ))
            })?;
            // The error template below is machine-readable AND human-readable —
            // it is the contract the mock parser (llm.rs) and a real model both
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
    fn registry_has_exactly_four_tools() {
        let specs = all_specs();
        assert_eq!(specs.len(), 4);
        // Order preserved: `puzzle` first (the mock provider's tool shape is
        // keyed off `tools[0]`), `get_application` second, then the write
        // tools `update_application` and `create_application` (plan 0043
        // Inc 5).
        assert_eq!(specs[0].name, "puzzle");
        assert_eq!(specs[1].name, "get_application");
        assert_eq!(specs[2].name, "update_application");
        assert_eq!(specs[3].name, "create_application");
        // The puzzle schema is a JSON object with a required `code` string
        // property.
        assert_eq!(specs[0].input_schema["type"], "object");
        assert!(specs[0].input_schema["properties"]["code"].is_object());
        assert_eq!(specs[0].input_schema["required"][0], "code");
        // The get_application schema requires a string `id` property.
        assert_eq!(specs[1].input_schema["type"], "object");
        assert!(specs[1].input_schema["properties"]["id"].is_object());
        assert_eq!(specs[1].input_schema["required"][0], "id");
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
        let out = execute_tool(&state, "puzzle", &serde_json::json!({"code": "P0C9"})).await.unwrap();
        assert_eq!(out, "lock open");
    }

    #[tokio::test]
    async fn execute_tool_puzzle_wrong_length_names_the_length() {
        let state = test_state().await;
        // Too short.
        let err = execute_tool(&state, "puzzle", &serde_json::json!({"code": "P0C"})).await.unwrap_err();
        assert_eq!(
            err.to_string(),
            "Internal error: puzzle: the code must be exactly 4 characters (got 3)"
        );
        // Too long.
        let err = execute_tool(&state, "puzzle", &serde_json::json!({"code": "P0C9X"})).await.unwrap_err();
        assert_eq!(
            err.to_string(),
            "Internal error: puzzle: the code must be exactly 4 characters (got 5)"
        );
    }

    #[tokio::test]
    async fn execute_tool_puzzle_wrong_positions_emit_the_hint_template() {
        let state = test_state().await;
        // All four positions wrong (the plan's example).
        let err = execute_tool(&state, "puzzle", &serde_json::json!({"code": "XXXX"})).await.unwrap_err();
        assert_eq!(
            err.to_string(),
            "Internal error: puzzle: 4 of 4 positions wrong: pos 0 expected 'P' (got 'X'), \
             pos 1 expected '0' (got 'X'), pos 2 expected 'C' (got 'X'), \
             pos 3 expected '9' (got 'X')"
        );
        // A partial correction: only position 2 wrong.
        let err = execute_tool(&state, "puzzle", &serde_json::json!({"code": "P0Z9"})).await.unwrap_err();
        assert_eq!(
            err.to_string(),
            "Internal error: puzzle: 1 of 4 positions wrong: pos 2 expected 'C' (got 'Z')"
        );
    }

    #[tokio::test]
    async fn execute_tool_puzzle_bad_input_shape_and_unknown_tool() {
        let state = test_state().await;
        // Missing `code`.
        assert!(execute_tool(&state, "puzzle", &serde_json::json!({})).await.is_err());
        // `code` not a string → the error carries the raw input.
        let err = execute_tool(&state, "puzzle", &serde_json::json!({"code": 42})).await.unwrap_err();
        assert!(err
            .to_string()
            .contains("puzzle: input must be an object with a string `code` field"));
        // Unknown tool.
        assert!(execute_tool(&state, "nope", &serde_json::json!({})).await.is_err());
    }

    #[tokio::test]
    async fn execute_tool_get_application_requires_a_string_id() {
        // The validation guard fires before any DB round-trip: a missing `id`
        // is a ValidationError naming the contract (and a non-string `id` is
        // one too — both error before the pool is ever touched).
        let state = test_state().await;
        let err = execute_tool(&state, "get_application", &serde_json::json!({})).await.unwrap_err();
        assert!(matches!(err, AppError::ValidationError(_)));
        assert!(err.to_string().contains("get_application requires a string `id`"));
        let err = execute_tool(&state, "get_application", &serde_json::json!({"id": 42})).await.unwrap_err();
        assert!(matches!(err, AppError::ValidationError(_)));
        assert!(err.to_string().contains("get_application requires a string `id`"));
    }

    #[tokio::test]
    async fn execute_tool_update_application_requires_a_string_id() {
        // The validation guard fires before any DB round-trip: a missing `id`
        // is a ValidationError naming the contract (and a non-string `id` is
        // one too — both error before the pool is ever touched).
        let state = test_state().await;
        let err = execute_tool(&state, "update_application", &serde_json::json!({"fields": {}})).await.unwrap_err();
        assert!(matches!(err, AppError::ValidationError(_)));
        assert!(err.to_string().contains("update_application requires a string `id`"));
        let err = execute_tool(&state, "update_application", &serde_json::json!({"id": 42, "fields": {}})).await.unwrap_err();
        assert!(matches!(err, AppError::ValidationError(_)));
        assert!(err.to_string().contains("update_application requires a string `id`"));
    }

    #[tokio::test]
    async fn execute_tool_create_application_requires_a_fields_object() {
        // The validation guard fires before any DB round-trip: a missing
        // `fields` (and a non-object one) is a ValidationError naming the
        // contract — both error before the pool is ever touched.
        let state = test_state().await;
        let err = execute_tool(&state, "create_application", &serde_json::json!({})).await.unwrap_err();
        assert!(matches!(err, AppError::ValidationError(_)));
        assert!(err.to_string().contains("create_application requires an object `fields`"));
        let err = execute_tool(&state, "create_application", &serde_json::json!({"fields": "acme"})).await.unwrap_err();
        assert!(matches!(err, AppError::ValidationError(_)));
        assert!(err.to_string().contains("create_application requires an object `fields`"));
    }
}
