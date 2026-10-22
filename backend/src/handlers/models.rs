use crate::db::AppState;
use crate::error::AppResult;
use axum::{
    extract::{Query, State},
    Json,
};
use serde::{Deserialize, Serialize};
use tracing::error;

#[derive(Debug, Serialize)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    pub provider: String,
}

// ── Validate endpoint (plan 0051, inc 3a): GET /conversations/:id/validate ──

/// The validate endpoint's response: the structural violations found in the
/// conversation. An empty/clean conversation returns `violations == []` (a 200,
/// not an error).
#[derive(Debug, Serialize)]
pub struct ValidateResponse {
    pub violations: Vec<Violation>,
}

/// A single structural violation in the conversation tree. Read-only
/// diagnostic (plan 0055): the endpoint reports WHERE and WHAT, never HOW.
///
/// The wire emits ONE entry per distinct `(type, level, on_active_path)`
/// identity: N raw violations sharing that identity are collapsed into a single
/// entry carrying `count == N`. The collapsed entry's `node_id` holds the
/// FIRST/representative node id seen for that key, so the frontend snippet
/// (the first 40 chars of that node's text) stays meaningful. (plan 0112 item 8a)
#[derive(Debug, Serialize)]
pub struct Violation {
    /// The violation kind — serializes as `"type"` (raw identifier).
    pub r#type: ViolationType,
    /// The offending node's id — the first/representative node id seen for this
    /// `(type, level, on_active_path)` key when multiple raw violations collapse
    /// into this entry.
    pub node_id: String,
    /// True iff `node_id` is the conversation's current leaf (on the active
    /// path the user is viewing).
    pub on_active_path: bool,
    /// Severity of the violation (`error` / `warning`).
    pub level: Severity,
    /// How many raw violations were collapsed into this entry (>= 1). A lone
    /// violation yields `count == 1` (`invariant` always does — it pushes
    /// exactly one). (plan 0112 item 8a)
    pub count: u32,
}

/// The severity of a structural violation. `snake_case` on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// A blocking structural defect (the two kinds: `invariant`,
    /// `notice_leaf`).
    Error,
    /// A non-blocking finding that renders fine — `misplaced_notice` (a
    /// synthetic notice under an assistant node, the pre-0081 legacy shape).
    Warning,
}

/// The kind of structural violation. `snake_case` on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ViolationType {
    /// A malformed persisted bvcv (the dense `branch_viewed_child_variant` map
    /// fails the shared checks). A safety net flagging a backend bug — the
    /// public API cannot produce one (every edit op validates pre-write), so
    /// this is purely defensive.
    Invariant,
    /// A `role='synthetic'` staleness notice whose parent is a
    /// `role='assistant'` node AND `run_id IS NULL` — the pre-0081 legacy shape
    /// (the current API only ever parents a synthetic under a `user` node).
    /// Run-MEMBER synthetics are EXCLUDED: plan 0099 D13 deliberately persists
    /// truncation notices as synthetic run members (non-NULL `run_id`) under the
    /// truncated `A` node, and those are a legal, expected shape — not a
    /// misplacement. Non-blocking; a WARNING. `on_active_path` is always
    /// `false`. (plan 0112 item 8b)
    MisplacedNotice,
    /// A `role='synthetic'` run-boundary notice that is a LEAF (its run was
    /// deleted), leaving the path ending in a notice — the conversation cannot
    /// continue from here (`chat` rejects a turn from it, plan 0096). An ERROR.
    /// The only PATH-TIED kind: `on_active_path` is true when the notice is the
    /// current leaf (the leaf walk marks it).
    NoticeLeaf,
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
            QueryError::UnexpectedFormat(msg) => crate::error::AppError::InternalError(anyhow::anyhow!("{}", msg)),
        }
    }
}

/// Debug query params for the /models endpoint.
#[derive(Deserialize)]
pub struct ModelsQuery {
    /// When true, returns the raw provider response as pretty-printed JSON.
    pub debug: Option<bool>,
}

/// The provider label used in `/models` responses — shared by the upstream
/// `data` parse and the DEFAULT_MODEL fallback so the two never drift.
fn provider_label(provider: crate::db::ProviderType) -> &'static str {
    match provider {
        crate::db::ProviderType::AnthropicCompatible => "Anthropic",
        crate::db::ProviderType::OpenAiCompatible => "Local",
        crate::db::ProviderType::Mock => "Mock",
    }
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

    // DEFAULT_MODEL fallback (plan 0052, inc 3, option (b)): when set, a
    // FAILED UPSTREAM FETCH (send/bytes error, non-2xx status, non-JSON body)
    // or a body WITHOUT a `data` array returns a single-model list for this id
    // instead of erroring — explicit user config for dialects whose `/models`
    // endpoint doesn't work. When `None` (unset), every failure below errors
    // EXACTLY as before (no silent fallback). A local base-URL parse failure
    // is deliberately NOT covered: a misconfigured URL is a user error that
    // must surface, not a dialect quirk to mask.
    let default_fallback = state.default_model.as_deref().map(|d| {
        serde_json::json!({
            "models": [
                { "id": d, "name": d, "provider": provider_label(state.provider_type) }
            ]
        })
    });

    let base = state.api_url.parse::<url::Url>().map_err(QueryError::InvalidApiUrl)?;
    let url = base.join(state.provider_type.models_path()).map_err(QueryError::InvalidApiUrl)?;
    let url_str = url.to_string();

    let mut request = state.client.get(url);
    for (name, value) in state.provider_type.auth_headers(&state.api_key) {
        request = request.header(&name, &value);
    }

    let resp = match request.send().await {
        Ok(resp) => resp,
        Err(e) => {
            if let Some(value) = default_fallback.clone() {
                return Ok(Json(value));
            }
            return Err(QueryError::Http(e).into());
        }
    };
    let status = resp.status();
    let body_bytes = match resp.bytes().await {
        Ok(bytes) => bytes,
        Err(e) => {
            if let Some(value) = default_fallback.clone() {
                return Ok(Json(value));
            }
            return Err(QueryError::Http(e).into());
        }
    };
    let body_text = String::from_utf8_lossy(&body_bytes);

    if !status.is_success() {
        error!(
            provider = debug(&state.provider_type),
            url = %url_str,
            status = %status,
            body = %body_text,
            "Provider models request failed with non-2xx status"
        );
        if let Some(value) = default_fallback.clone() {
            return Ok(Json(value));
        }
        return Err(QueryError::UnexpectedFormat(format!(
            "Provider '{:?}' returned HTTP {} at {}: body: {}",
            state.provider_type,
            status,
            url_str,
            &body_text.chars().take(512).collect::<String>()
        ))
        .into());
    }

    let raw: serde_json::Value = match serde_json::from_slice(&body_bytes) {
        Ok(raw) => raw,
        Err(e) => {
            error!("Failed to parse models response JSON: {e}");
            if let Some(value) = default_fallback.clone() {
                return Ok(Json(value));
            }
            return Err(QueryError::UnexpectedFormat(format!(
                "Provider '{:?}' returned non-JSON body at {} (first 512 chars: {})",
                state.provider_type,
                url_str,
                &body_text.chars().take(512).collect::<String>()
            ))
            .into());
        }
    };

    // If ?debug=1, return the raw response as pretty-printed JSON.
    if params.debug == Some(true) {
        return Ok(Json(serde_json::json!({ "raw": raw })));
    }

    // Parse into the structured format for the frontend. A failed parse is
    // the fifth uniform failure site — log, DEFAULT_MODEL fallback if opted
    // in, else a loud error with raw details (see the four sites above).
    let models = match parse_models(&raw, provider_label(state.provider_type), &url_str) {
        Ok(models) => models,
        Err(err) => {
            error!(
                provider = debug(&state.provider_type),
                url = %url_str,
                status = %status,
                body = %body_text,
                "Provider models response failed to parse: {err:?}"
            );
            if let Some(value) = default_fallback.clone() {
                return Ok(Json(value));
            }
            return Err(err.into());
        }
    };

    Ok(Json(serde_json::json!({ "models": models })))
}

/// Parse an upstream `/v1/models` body into the frontend's model list.
///
/// Deliberate superset of both real dialect shapes — no provider branch:
/// - Envelope: both OpenAI and Anthropic wrap the list in a `data` array;
///   the differing top-level fields (OpenAI `object:"list"`, Anthropic
///   `has_more`/`first_id`/`last_id`) are pagination metadata and ignored.
/// - Entry `id`: required in both dialects; a missing/non-string/empty `id`
///   is an error carrying the raw offending entry — never silently dropped.
/// - Entry name: Anthropic entries carry `display_name`; OpenAI entries have
///   no name field at all. `"AnthropicCompatible"` upstreams include BOTH the
///   real API (display_name) and local servers such as LM Studio that keep
///   the OpenAI shape under the same dialect — hence the `display_name` →
///   `name` → id fallback chain.
///
/// Pagination: first page only (plan 0065) — no `limit` override, no cursor
/// following.
fn parse_models(raw: &serde_json::Value, provider: &str, url: &str) -> Result<Vec<ModelInfo>, QueryError> {
    let data = raw.get("data").and_then(|d| d.as_array()).ok_or_else(|| {
        QueryError::UnexpectedFormat(format!(
            "Provider '{provider}' returned unexpected model format at {url}: no 'data' array"
        ))
    })?;

    let mut models = Vec::with_capacity(data.len());
    for (i, entry) in data.iter().enumerate() {
        let id = entry
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                QueryError::UnexpectedFormat(format!(
                    "Provider '{provider}' returned a model entry without a usable string 'id' at {url} (data[{i}]: {entry})"
                ))
            })?;
        let name = entry
            .get("display_name")
            .or_else(|| entry.get("name"))
            .and_then(|n| n.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| id.to_string());
        models.push(ModelInfo { id: id.to_string(), name, provider: provider.to_string() });
    }
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real OpenAI-shaped /v1/models body (user-supplied sample).
    const OPENAI_BODY: &str = r#"{"object":"list","data":[{"id":"gpt-4o","object":"model","created":1715367049,"owned_by":"system"},{"id":"gpt-4o-mini","object":"model","created":1721172741,"owned_by":"system"}]}"#;

    /// The real Anthropic-shaped /v1/models body (user-supplied sample).
    const ANTHROPIC_BODY: &str = r#"{"data":[{"type":"model","id":"claude-3-5-sonnet-20241022","display_name":"Claude 3.5 Sonnet","created_at":"2024-10-22T00:00:00Z","max_input_tokens":200000,"max_tokens":8192}],"has_more":false,"first_id":"claude-3-5-sonnet-20241022","last_id":"claude-3-5-sonnet-20241022"}"#;

    #[test]
    fn parses_openai_shape() {
        let raw: serde_json::Value = serde_json::from_str(OPENAI_BODY).unwrap();
        let models = parse_models(&raw, "Local", "http://test/v1/models").unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "gpt-4o");
        // No name field upstream → the id is the honest name.
        assert_eq!(models[0].name, "gpt-4o");
        assert_eq!(models[0].provider, "Local");
        assert_eq!(models[1].id, "gpt-4o-mini");
        assert_eq!(models[1].name, "gpt-4o-mini");
    }

    #[test]
    fn parses_anthropic_shape() {
        let raw: serde_json::Value = serde_json::from_str(ANTHROPIC_BODY).unwrap();
        let models = parse_models(&raw, "Anthropic", "http://test/v1/models").unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "claude-3-5-sonnet-20241022");
        // Anthropic entries carry display_name.
        assert_eq!(models[0].name, "Claude 3.5 Sonnet");
        assert_eq!(models[0].provider, "Anthropic");
    }

    #[test]
    fn missing_id_is_loud() {
        let raw: serde_json::Value = serde_json::from_str(r#"{"data":[{"object":"model"}]}"#).unwrap();
        let err = match parse_models(&raw, "Local", "http://test/v1/models") {
            Err(QueryError::UnexpectedFormat(msg)) => msg,
            other => panic!("expected UnexpectedFormat, got {other:?}"),
        };
        assert!(err.contains("data[0]"), "error must name the offending entry: {err}");
        assert!(err.contains("http://test/v1/models"), "error must carry the url: {err}");
    }

    #[test]
    fn no_data_array_is_loud() {
        let raw: serde_json::Value = serde_json::from_str(r#"{"object":"list"}"#).unwrap();
        assert!(matches!(parse_models(&raw, "Local", "http://test/v1/models"), Err(QueryError::UnexpectedFormat(_))));
    }
}
