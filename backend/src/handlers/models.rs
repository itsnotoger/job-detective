use axum::Json;
use serde::Serialize;
use crate::db::AppState;
use axum::extract::State;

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
    UnexpectedFormat,
}

impl From<reqwest::Error> for QueryError {
    fn from(err: reqwest::Error) -> Self {
        QueryError::Http(err)
    }
}

/// Query available models from the configured provider.
/// Returns an empty list if the provider is unreachable.
pub async fn get_models(
    State(state): State<std::sync::Arc<AppState>>,
) -> Json<ModelsResponse> {
    match query_provider_models(&state).await {
        Ok(models) => Json(ModelsResponse { models }),
        Err(e) => {
            tracing::warn!("Failed to query provider models: {:?}; returning empty list", e);
            Json(ModelsResponse { models: Vec::new() })
        }
    }
}

async fn query_provider_models(state: &AppState) -> Result<Vec<ModelInfo>, QueryError> {
    let url = format!(
        "{}/{}",
        state.api_url.trim_end_matches('/'),
        state.provider_type.models_path()
    );

    let mut request = state.client.get(&url).json(&serde_json::json!({}));

    // Attach auth headers based on the configured provider type.
    for (name, value) in state.provider_type.auth_headers(&state.api_key) {
        request = request.header(&name, &value);
    }

    let resp = request.send().await?;

    if resp.status().is_success() {
        let body: serde_json::Value = resp.json().await?;

        // Anthropic returns {"data": [...]} with each item having an "id" field.
        // OpenAI-compatible returns {"data": [...]} with each item having an "id" field.
        if let Some(data) = body.get("data").and_then(|d| d.as_array()) {
            let provider = match state.provider_type {
                crate::db::ProviderType::AnthropicCompatible => "anthropic",
                crate::db::ProviderType::OpenAiCompatible => "local",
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
        Err(QueryError::UnexpectedFormat)
    } else {
        Err(QueryError::UnexpectedFormat)
    }
}
