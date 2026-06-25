use axum::{Json, extract::State};
use serde::Serialize;
use crate::db::AppState;
use crate::error::AppResult;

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

impl From<QueryError> for crate::error::AppError {
    fn from(err: QueryError) -> Self {
        match err {
            QueryError::Http(e) => crate::error::AppError::NetworkError(e),
            QueryError::UnexpectedFormat => {
                crate::error::AppError::InternalError(anyhow::anyhow!("Provider returned unexpected model format"))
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
        Err(QueryError::UnexpectedFormat)
    } else {
        Err(QueryError::UnexpectedFormat)
    }
}
