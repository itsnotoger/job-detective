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

#[derive(Debug, Serialize)]
pub struct ValidateResponse {
    pub violations: Vec<Violation>,
}

/// A single structural violation in the conversation tree — a read-only
/// diagnostic: the endpoint reports WHERE and WHAT, never HOW. The collapsed
/// entry's `node_id` holds the FIRST/representative node id so the frontend
/// snippet (first 40 chars of that node's text) resolves to a real message.
#[derive(Debug, Serialize)]
pub struct Violation {
    pub r#type: ViolationType,
    pub node_id: String,
    pub on_active_path: bool,
    pub level: Severity,
    pub count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ViolationType {
    Invariant,
    MisplacedNotice,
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

#[derive(Deserialize)]
pub struct ModelsQuery {
    pub debug: Option<bool>,
}

/// True when the BASE_URL host is a loopback address: IPv4 127.0.0.0/8,
/// IPv6 ::1, or the hostname `localhost` (case-insensitive). Malformed URLs
/// parse-fail to false rather than panicking; the label then falls back to the
/// generic "OpenAI-compatible", which is the safe side of the guess.
fn is_loopback_host(base_url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(base_url) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    // url::Url reports IPv6 hosts in bracketed form ("[::1]").
    let host = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    if let Ok(ipv4) = host.parse::<std::net::Ipv4Addr>() {
        return ipv4.is_loopback();
    }
    if let Ok(ipv6) = host.parse::<std::net::Ipv6Addr>() {
        return ipv6.is_loopback();
    }
    host.eq_ignore_ascii_case("localhost")
}

fn provider_label(provider: crate::db::ProviderType, base_url: &str) -> &'static str {
    match provider {
        crate::db::ProviderType::AnthropicCompatible => "Anthropic",
        // Local vs OpenAI-compatible is derived from the BASE_URL host, not
        // the provider type: an openai_compatible provider can be a cloud
        // endpoint (ChatGPT, Gemini) just as easily as a local server.
        crate::db::ProviderType::OpenAiCompatible => {
            if is_loopback_host(base_url) {
                "Local"
            } else {
                "OpenAI-compatible"
            }
        }
        crate::db::ProviderType::Mock => "Mock",
    }
}

pub async fn get_models(
    State(state): State<std::sync::Arc<AppState>>,
    Query(params): Query<ModelsQuery>,
) -> AppResult<Json<serde_json::Value>> {
    if state.provider_type == crate::db::ProviderType::Mock {
        let models = serde_json::json!({
            "models": [
                { "id": "mock-chat-v1", "name": "Mock Chat", "provider": "Mock" },
                { "id": "mock-insights-v1", "name": "Mock Insights", "provider": "Mock" }
            ]
        });
        return Ok(Json(models));
    }

    let base = state.api_url.parse::<url::Url>().map_err(QueryError::InvalidApiUrl)?;
    let url = base.join(state.models_path()).map_err(QueryError::InvalidApiUrl)?;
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
            return Err(QueryError::UnexpectedFormat(format!(
                "Provider '{:?}' returned non-JSON body at {} (first 512 chars: {})",
                state.provider_type,
                url_str,
                &body_text.chars().take(512).collect::<String>()
            ))
            .into());
        }
    };

    if params.debug == Some(true) {
        return Ok(Json(serde_json::json!({ "raw": raw })));
    }

    let models = match parse_models(&raw, provider_label(state.provider_type, &state.api_url), &url_str) {
        Ok(models) => models,
        Err(err) => {
            error!(
                provider = debug(&state.provider_type),
                url = %url_str,
                status = %status,
                body = %body_text,
                "Provider models response failed to parse: {err:?}"
            );
            return Err(err.into());
        }
    };

    Ok(Json(serde_json::json!({ "models": models })))
}

/// Parse an upstream `/v1/models` body into the frontend's model list.
/// First page only, deliberately: no `limit` override, no cursor following —
/// a reader might otherwise assume the missing pagination is an oversight.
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

    const OPENAI_BODY: &str = r#"{"object":"list","data":[{"id":"gpt-4o","object":"model","created":1715367049,"owned_by":"system"},{"id":"gpt-4o-mini","object":"model","created":1721172741,"owned_by":"system"}]}"#;

    const ANTHROPIC_BODY: &str = r#"{"data":[{"type":"model","id":"claude-3-5-sonnet-20241022","display_name":"Claude 3.5 Sonnet","created_at":"2024-10-22T00:00:00Z","max_input_tokens":200000,"max_tokens":8192}],"has_more":false,"first_id":"claude-3-5-sonnet-20241022","last_id":"claude-3-5-sonnet-20241022"}"#;

    #[test]
    fn parses_openai_shape() {
        let raw: serde_json::Value = serde_json::from_str(OPENAI_BODY).unwrap();
        let models = parse_models(&raw, "Local", "http://test/v1/models").unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "gpt-4o");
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
        assert_eq!(models[0].name, "Claude 3.5 Sonnet");
        assert_eq!(models[0].provider, "Anthropic");
    }

    #[test]
    fn loopback_host_predicate() {
        assert!(is_loopback_host("http://127.0.0.1:1234"));
        assert!(is_loopback_host("http://127.1.2.3:8000"));
        assert!(is_loopback_host("http://127.255.255.255"));
        assert!(is_loopback_host("http://[::1]:8080"));
        assert!(is_loopback_host("http://[::1]"));
        assert!(is_loopback_host("http://localhost:1234"));
        assert!(is_loopback_host("http://LOCALHOST:1234"));
        assert!(!is_loopback_host("https://api.openai.com"));
        assert!(!is_loopback_host("https://generativelanguage.googleapis.com"));
        assert!(!is_loopback_host("http://192.168.1.10:1234"));
        assert!(!is_loopback_host("http://[::2]:8080"));
        assert!(!is_loopback_host("not a url"));
        assert!(!is_loopback_host(""));
        assert!(!is_loopback_host("file:///tmp/socket"));
    }

    #[test]
    fn provider_label_openai_compatible_depends_on_base_url() {
        assert_eq!(provider_label(crate::db::ProviderType::OpenAiCompatible, "http://localhost:1234"), "Local");
        assert_eq!(provider_label(crate::db::ProviderType::OpenAiCompatible, "http://127.0.0.1:8000"), "Local");
        assert_eq!(
            provider_label(crate::db::ProviderType::OpenAiCompatible, "https://api.openai.com"),
            "OpenAI-compatible"
        );
        assert_eq!(
            provider_label(crate::db::ProviderType::AnthropicCompatible, "https://api.anthropic.com"),
            "Anthropic"
        );
        assert_eq!(provider_label(crate::db::ProviderType::Mock, "http://localhost:1234"), "Mock");
    }

    #[test]
    fn join_is_slash_form_invariant_for_host_root_base() {
        let base = url::Url::parse("https://generativelanguage.googleapis.com").unwrap();
        let expected = "https://generativelanguage.googleapis.com/v1beta/openai/models";
        assert_eq!(base.join("/v1beta/openai/models").unwrap().as_str(), expected);
        assert_eq!(base.join("v1beta/openai/models").unwrap().as_str(), expected);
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

    #[tokio::test]
    async fn models_provider_failure_is_a_raw_error_not_a_synthetic_list() {
        let in_memory = || sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:");
        let state = std::sync::Arc::new(AppState {
            db: in_memory().await.expect("open in-memory sqlite pool"),
            db_ro: in_memory().await.expect("open in-memory sqlite pool"),
            api_key: "test".to_string(),
            api_url: "http://127.0.0.1:1".to_string(),
            chat_path_override: None,
            models_path_override: None,
            provider_type: crate::db::ProviderType::OpenAiCompatible,
            max_completion_tokens: crate::llm::DEFAULT_MAX_COMPLETION_TOKENS,
            thinking_budget_tokens: crate::llm::anthropic::DEFAULT_THINKING_BUDGET_TOKENS,
            client: reqwest::Client::new(),
            system_prompt: String::new(),
            derive_prompt: String::new(),
            inclusion_prompt: String::new(),
            fetch_prompt: String::new(),
            round_limit_eval_prompt: String::new(),
            generations: std::sync::Arc::new(crate::generation::GenerationRegistry::new()),
            tools: Vec::new(),
        });

        let app = axum::Router::new().route("/models", axum::routing::get(get_models)).with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind an ephemeral port");
        let port = listener.local_addr().expect("read the ephemeral port").port();
        tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve the test router");
        });

        let resp = reqwest::get(format!("http://127.0.0.1:{port}/models")).await.expect("request /models");
        assert_eq!(resp.status(), reqwest::StatusCode::BAD_GATEWAY);
        let body: serde_json::Value = resp.json().await.expect("parse the error body");
        assert!(body.get("models").is_none(), "failure path must not fabricate a model list: {body}");
        assert!(
            body["details"].as_str().is_some_and(|d| d.contains("127.0.0.1:1")),
            "error must carry raw provider details: {body}"
        );
    }
}
