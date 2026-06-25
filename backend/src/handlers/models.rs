use axum::{Json, extract::State};
use serde::Serialize;
use crate::db::AppState;
use crate::error::AppResult;
use tracing::error;

#[derive(Serialize)]
pub struct ModelInfo {
    pub id: String,
    pub provider: String,
}

#[derive(Serialize)]
pub struct ModelsResponse {
    pub models: Vec<ModelInfo>,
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

/// Query available models from the configured provider.
/// Propagates errors to the frontend so the user sees the real problem.
pub async fn get_models(
    State(state): State<std::sync::Arc<AppState>>,
) -> AppResult<Json<ModelsResponse>> {
    let models = query_provider_models(&state).await?;
    Ok(Json(ModelsResponse { models }))
}

async fn query_provider_models(state: &AppState) -> Result<Vec<ModelInfo>, QueryError> {
    let base = state
        .api_url
        .parse::<url::Url>()
        .map_err(QueryError::InvalidApiUrl)?;
    let url = base
        .join(state.provider_type.models_path())
        .map_err(QueryError::InvalidApiUrl)?;
    let url_str = url.to_string();

    let mut request = state.client.get(url).json(&serde_json::json!({}));

    // Attach auth headers based on the configured provider type.
    for (name, value) in state.provider_type.auth_headers(&state.api_key) {
        request = request.header(&name, &value);
    }

    let resp = request.send().await?;
    let status = resp.status();
    let body_bytes = resp.bytes().await?;
    let body_text = String::from_utf8_lossy(&body_bytes);

    if status.is_success() {
        let body: serde_json::Value =
            serde_json::from_slice(&body_bytes).map_err(|e| {
                error!(
                    "Failed to parse models response JSON: {e}"
                );
                QueryError::UnexpectedFormat(format!(
                    "Provider '{:?}' returned non-JSON body at {} (first 512 chars: {})",
                    state.provider_type,
                    url_str,
                    &body_text.chars().take(512).collect::<String>()
                ))
            })?;

        // Anthropic returns {"data": [...]} with each item having an "id" field.
        // OpenAI-compatible returns {"data": [...]} with each item having an "id" field.
        if let Some(data) = body.get("data").and_then(|d| d.as_array()) {
            let provider = match state.provider_type {
                crate::db::ProviderType::AnthropicCompatible => "Anthropic",
                crate::db::ProviderType::OpenAiCompatible => "Local",
            };
            return Ok(data
                .iter()
                .filter_map(|m| m.get("id").and_then(|id| id.as_str()))
                .map(|id| ModelInfo {
                    id: id.to_string(),
                    provider: provider.to_string(),
                })
                .collect());
        }
        error!(
            provider = debug(&state.provider_type),
            url = %url_str,
            body = %body_text,
            "Provider returned unexpected model format: no 'data' array"
        );
        Err(QueryError::UnexpectedFormat(format!(
            "Provider '{:?}' returned unexpected model format at {}: status {}, body: {}",
            state.provider_type, url_str, status, &body_text.chars().take(512).collect::<String>()
        )))
    } else {
        error!(
            provider = debug(&state.provider_type),
            url = %url_str,
            status = %status,
            body = %body_text,
            "Provider models request failed with non-2xx status"
        );
        Err(QueryError::UnexpectedFormat(format!(
            "Provider '{:?}' returned HTTP {} at {}: body: {}",
            state.provider_type, status, url_str, &body_text.chars().take(512).collect::<String>()
        )))
    }
}
