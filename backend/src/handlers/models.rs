use axum::{Json, extract::{Query, State}};
use serde::{Deserialize, Serialize};
use crate::db::AppState;
use crate::error::AppResult;
use tracing::error;

#[derive(Serialize)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    pub provider: String,
}

// ── Validate endpoint (plan 0051, inc 3a): GET /conversations/:id/validate ──

/// The validate endpoint's response: the structural violations found in the
/// conversation, each with a proposed fix. An empty/clean conversation returns
/// `violations == []` (a 200, not an error).
#[derive(Debug, Serialize)]
pub struct ValidateResponse {
    pub violations: Vec<Violation>,
}

/// A single structural violation in the conversation tree.
#[derive(Debug, Serialize)]
pub struct Violation {
    /// The violation kind — serializes as `"type"` (raw identifier).
    pub r#type: ViolationType,
    /// The offending node's id.
    pub node_id: String,
    /// True iff `node_id` is the conversation's current leaf (on the active
    /// path the user is viewing).
    pub on_active_path: bool,
    /// A human-readable explanation of the violation.
    pub description: String,
    /// The fix the endpoint proposes to resolve the violation. `None` for an
    /// `invariant` violation — a malformed persisted bvcv flags a backend bug
    /// with no user-applicable fix (the public API cannot produce one).
    pub proposed_fix: Option<ProposedFix>,
}

/// The kind of structural violation. `snake_case` on the wire.
#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ViolationType {
    /// A `role='user'` node with zero children (its run was deleted).
    ChildlessU,
    /// A LEAF node whose `role` is `tool_use` or `tool_result` (a run cut off
    /// before its final assistant node).
    TruncatedRun,
    /// A malformed persisted bvcv (the dense `branch_viewed_child_variant` map
    /// fails the shared checks). A safety net flagging a backend bug — the
    /// public API cannot produce one (every edit op validates pre-write), so
    /// this is purely defensive.
    Invariant,
}

/// A proposed fix for a violation. `op` names the operation and `target` the
/// id it applies to (a node id for `delete_node`, a run id for `delete_run`).
#[derive(Debug, Serialize)]
pub struct ProposedFix {
    pub op: String,
    pub target: String,
}

#[derive(Debug)]
enum QueryError {
    Http(reqwest::Error),
    InvalidApiUrl(url::ParseError),
    UnexpectedFormat(String),
}

impl From<reqwest::Error> for QueryError {
    fn from(err: reqwest::Error) -> Self {
        QueryError::Http(err)
    }
}

impl From<QueryError> for crate::error::AppError {
    fn from(err: QueryError) -> Self {
        match err {
            QueryError::Http(e) => crate::error::AppError::NetworkError(e),
            QueryError::InvalidApiUrl(e) => {
                crate::error::AppError::InternalError(anyhow::anyhow!("Invalid API URL: {}", e))
            }
            QueryError::UnexpectedFormat(msg) => {
                crate::error::AppError::InternalError(anyhow::anyhow!("{}", msg))
            }
        }
    }
}

/// Debug query params for the /models endpoint.
#[derive(Deserialize)]
pub struct ModelsQuery {
    /// When true, returns the raw provider response as pretty-printed JSON.
    pub debug: Option<bool>,
}

/// Query available models from the configured provider.
/// Propagates errors to the frontend so the user sees the real problem.
/// Supports `?debug=1` to return the raw provider response.
pub async fn get_models(
    State(state): State<std::sync::Arc<AppState>>,
    Query(params): Query<ModelsQuery>,
) -> AppResult<Json<serde_json::Value>> {
    // Mock provider: return hardcoded models without an HTTP call.
    if state.provider_type == crate::db::ProviderType::Mock {
        let models = serde_json::json!({
            "models": [
                { "id": "mock-chat-v1", "name": "Mock Chat", "provider": "Mock" },
                { "id": "mock-insights-v1", "name": "Mock Insights", "provider": "Mock" }
            ]
        });
        return Ok(Json(models));
    }

    let base = state
        .api_url
        .parse::<url::Url>()
        .map_err(|e| QueryError::InvalidApiUrl(e))?;
    let url = base
        .join(state.provider_type.models_path())
        .map_err(QueryError::InvalidApiUrl)?;
    let url_str = url.to_string();

    let mut request = state.client.get(url);
    for (name, value) in state.provider_type.auth_headers(&state.api_key) {
        request = request.header(&name, &value);
    }

    let resp = request.send().await.map_err(QueryError::Http)?;
    let status = resp.status();
    let body_bytes = resp.bytes().await.map_err(QueryError::Http)?;
    let body_text = String::from_utf8_lossy(&body_bytes);

    if !status.is_success() {
        error!(
            provider = debug(&state.provider_type),
            url = %url_str,
            status = %status,
            body = %body_text,
            "Provider models request failed with non-2xx status"
        );
        return Err(QueryError::UnexpectedFormat(format!(
            "Provider '{:?}' returned HTTP {} at {}: body: {}",
            state.provider_type, status, url_str, &body_text.chars().take(512).collect::<String>()
        )).into());
    }

    let raw: serde_json::Value =
        serde_json::from_slice(&body_bytes).map_err(|e| {
            error!("Failed to parse models response JSON: {e}");
            QueryError::UnexpectedFormat(format!(
                "Provider '{:?}' returned non-JSON body at {} (first 512 chars: {})",
                state.provider_type, url_str, &body_text.chars().take(512).collect::<String>()
            ))
        })?;

    // If ?debug=1, return the raw response as pretty-printed JSON.
    if params.debug == Some(true) {
        return Ok(Json(serde_json::json!({ "raw": raw })));
    }

    // Parse into the structured format for the frontend.
    let models: Vec<ModelInfo> = match raw.get("data").and_then(|d| d.as_array()) {
        Some(data) => {
            let provider = match state.provider_type {
                crate::db::ProviderType::AnthropicCompatible => "Anthropic",
                crate::db::ProviderType::OpenAiCompatible => "Local",
                crate::db::ProviderType::Mock => "Mock", // unreachable — early return above
            };
            data.iter()
                .filter_map(|m| {
                    let id = m.get("id")?.as_str()?.to_string();
                    // Anthropic uses "display_name", OpenAI has no name field at all.
                    let name = m.get("display_name")
                        .or_else(|| m.get("name"))
                        .and_then(|n| n.as_str())
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| id.clone());
                    Some(ModelInfo {
                        id,
                        name,
                        provider: provider.to_string(),
                    })
                })
                .collect()
        }
        None => {
            error!(
                provider = debug(&state.provider_type),
                url = %url_str,
                body = %body_text,
                "Provider returned unexpected model format: no 'data' array"
            );
            return Err(QueryError::UnexpectedFormat(format!(
                "Provider '{:?}' returned unexpected model format at {}: status {}, body: {}",
                state.provider_type, url_str, status, &body_text.chars().take(512).collect::<String>()
            )).into());
        }
    };

    Ok(Json(serde_json::json!({ "models": models })))
}
