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

use crate::error::AppError;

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

/// Dispatch a tool call by name and return its string result. `puzzle` opens
/// the PoC lock: a correct `code` returns "lock open"; a wrong one returns a
/// clear `AppError` whose `Display` text names how many positions are wrong
/// and, per wrong position, the expected character (the hint the model reads
/// to correct itself). A missing / non-string `code` argument and an unknown
/// tool name are clear `AppError`s with raw detail — no fallback.
pub fn execute_tool(name: &str, input: &serde_json::Value) -> Result<String, AppError> {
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
        other => Err(AppError::InternalError(anyhow::anyhow!(
            "unknown tool requested by model: {other}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_has_exactly_one_tool() {
        let specs = all_specs();
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].name, "puzzle");
        // The schema is a JSON object with a required `code` string property.
        assert_eq!(specs[0].input_schema["type"], "object");
        assert!(specs[0].input_schema["properties"]["code"].is_object());
        assert_eq!(specs[0].input_schema["required"][0], "code");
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

    #[test]
    fn execute_tool_puzzle_correct_code_opens_the_lock() {
        let out = execute_tool("puzzle", &serde_json::json!({"code": "P0C9"})).unwrap();
        assert_eq!(out, "lock open");
    }

    #[test]
    fn execute_tool_puzzle_wrong_length_names_the_length() {
        // Too short.
        let err = execute_tool("puzzle", &serde_json::json!({"code": "P0C"})).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Internal error: puzzle: the code must be exactly 4 characters (got 3)"
        );
        // Too long.
        let err = execute_tool("puzzle", &serde_json::json!({"code": "P0C9X"})).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Internal error: puzzle: the code must be exactly 4 characters (got 5)"
        );
    }

    #[test]
    fn execute_tool_puzzle_wrong_positions_emit_the_hint_template() {
        // All four positions wrong (the plan's example).
        let err = execute_tool("puzzle", &serde_json::json!({"code": "XXXX"})).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Internal error: puzzle: 4 of 4 positions wrong: pos 0 expected 'P' (got 'X'), \
             pos 1 expected '0' (got 'X'), pos 2 expected 'C' (got 'X'), \
             pos 3 expected '9' (got 'X')"
        );
        // A partial correction: only position 2 wrong.
        let err = execute_tool("puzzle", &serde_json::json!({"code": "P0Z9"})).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Internal error: puzzle: 1 of 4 positions wrong: pos 2 expected 'C' (got 'Z')"
        );
    }

    #[test]
    fn execute_tool_puzzle_bad_input_shape_and_unknown_tool() {
        // Missing `code`.
        assert!(execute_tool("puzzle", &serde_json::json!({})).is_err());
        // `code` not a string → the error carries the raw input.
        let err = execute_tool("puzzle", &serde_json::json!({"code": 42})).unwrap_err();
        assert!(err
            .to_string()
            .contains("puzzle: input must be an object with a string `code` field"));
        // Unknown tool.
        assert!(execute_tool("nope", &serde_json::json!({})).is_err());
    }
}
