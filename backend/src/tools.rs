//! Native tool-calling registry + executor (plan 0041 / Phase 2).
//!
//! A canonical registry of the tools the model may call, plus a pure
//! dispatcher. The PoC ships exactly one tool (`poc_echo`); the registry is
//! the seam where the real tools (`execute_sql`, `update_application`, …) land
//! in later sub-plans. Unknown tool names are a clear `AppError` — never a
//! silent ignore/fallback.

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
pub fn all_specs() -> Vec<ToolSpec> {
    vec![ToolSpec {
        name: "poc_echo".to_string(),
        description: "Echoes back the provided text. A placeholder tool used to exercise the native tool-calling loop.".to_string(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "text": { "type": "string", "description": "Text to echo back verbatim." }
            },
            "required": ["text"]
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

/// Dispatch a tool call by name and return its string result. `poc_echo`
/// echoes its `text` argument back verbatim. A missing / non-string `text`
/// argument and an unknown tool name are clear `AppError`s with raw detail —
/// no fallback.
pub fn execute_tool(name: &str, input: &serde_json::Value) -> Result<String, AppError> {
    match name {
        "poc_echo" => {
            let text = input.get("text").and_then(|v| v.as_str()).ok_or_else(|| {
                AppError::InternalError(anyhow::anyhow!(
                    "poc_echo: input must be an object with a string `text` field; got input = {input}"
                ))
            })?;
            Ok(text.to_string())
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
        assert_eq!(specs[0].name, "poc_echo");
        // The schema is a JSON object with a required `text` string property.
        assert_eq!(specs[0].input_schema["type"], "object");
        assert!(specs[0].input_schema["properties"]["text"].is_object());
        assert_eq!(specs[0].input_schema["required"][0], "text");
    }

    #[test]
    fn specs_for_resolves_in_order_and_rejects_unknown() {
        let ok = specs_for(&["poc_echo".to_string()]).unwrap();
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].name, "poc_echo");

        // An unknown name is a clear error naming it — no silent drop.
        let err = specs_for(&["poc_echo".to_string(), "nope".to_string()]).unwrap_err();
        assert!(err.to_string().contains("nope"));
        // Even a lone unknown name fails (the whole call errors, not a filter).
        assert!(specs_for(&["nope".to_string()]).is_err());
    }

    #[test]
    fn execute_tool_echoes_text_and_errors_on_bad_input() {
        let out = execute_tool("poc_echo", &serde_json::json!({"text": "hi"})).unwrap();
        assert_eq!(out, "hi");

        // Missing `text`.
        assert!(execute_tool("poc_echo", &serde_json::json!({})).is_err());
        // `text` not a string.
        assert!(execute_tool("poc_echo", &serde_json::json!({"text": 42})).is_err());
        // Unknown tool.
        assert!(execute_tool("nope", &serde_json::json!({})).is_err());
    }
}
