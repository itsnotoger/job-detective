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
/// Falls back to default_models.json if the provider is unreachable.
pub async fn get_models(
    State(state): State<std::sync::Arc<AppState>>,
) -> Json<ModelsResponse> {
    // Try querying the configured provider directly
    if let Ok(models) = query_provider_models(&state).await {
        return Json(ModelsResponse { models });
    }

    // Fallback: return models from provider_models.json
    Json(ModelsResponse {
        models: state.default_models
            .iter()
            .map(|id| ModelInfo {
                id: id.clone(),
                provider: "default".to_string(),
            })
            .collect(),
    })
}

async fn query_provider_models(state: &AppState) -> Result<Vec<ModelInfo>, QueryError> {
    let url = format!("{}/v1/models", state.api_url.trim_end_matches('/'));

    // Determine auth header based on whether this looks like a local provider
    let is_local = state.api_url != "https://api.anthropic.com";
    let resp = if is_local {
        state.client
            .get(&url)
            .header("Authorization", format!("Bearer {}", state.api_key))
            .send()
            .await?
    } else {
        state.client
            .get(&url)
            .header("x-api-key", &state.api_key)
            .header("anthropic-version", "2024-10-22")
            .send()
            .await?
    };

    if resp.status().is_success() {
        let body: serde_json::Value = resp.json().await?;
        if let Some(data) = body.get("data").and_then(|d| d.as_array()) {
            let provider = if is_local { "local" } else { "anthropic" };
            return Ok(data
                .iter()
                .filter_map(|m| m.get("id").and_then(|id| id.as_str()))
                .map(|id| ModelInfo {
                    id: id.to_string(),
                    provider: provider.to_string(),
                })
                .collect());
        }
    }
    Err(QueryError::UnexpectedFormat)
}
