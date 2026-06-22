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

/// Query available models from the configured provider (Anthropic or local LMStudio).
/// Falls back to default_models.json if the provider is unreachable.
pub async fn get_models(
    State(state): State<std::sync::Arc<AppState>>,
) -> Json<ModelsResponse> {
    // If running against a local provider, query via OpenAI-compatible API
    if state.is_local {
        if let Ok(models) = query_local_models(&state).await {
            return Json(ModelsResponse { models });
        }
    }

    // For Anthropic API, query the models endpoint
    if !state.is_local {
        if let Ok(models) = query_anthropic_models(&state).await {
            return Json(ModelsResponse { models });
        }
    }

    // Ultimate fallback: return models from default_models.json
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

async fn query_local_models(state: &AppState) -> Result<Vec<ModelInfo>, QueryError> {
    let url = format!("{}/v1/models", state.default_base_url.trim_end_matches('/'));
    let resp = state.client
        .get(&url)
        .header("Authorization", format!("Bearer {}", state.api_key))
        .send()
        .await?;

    if resp.status().is_success() {
        let body: serde_json::Value = resp.json().await?;
        if let Some(data) = body.get("data").and_then(|d| d.as_array()) {
            return Ok(data
                .iter()
                .filter_map(|m| m.get("id").and_then(|id| id.as_str()))
                .map(|id| ModelInfo {
                    id: id.to_string(),
                    provider: "local".to_string(),
                })
                .collect());
        }
    }
    Err(QueryError::UnexpectedFormat)
}

async fn query_anthropic_models(state: &AppState) -> Result<Vec<ModelInfo>, QueryError> {
    let url = format!("{}/v1/models", state.default_base_url.trim_end_matches('/'));
    let resp = state.client
        .get(&url)
        .header("x-api-key", &state.api_key)
        .header("anthropic-version", "2024-10-22")
        .send()
        .await?;

    if resp.status().is_success() {
        let body: serde_json::Value = resp.json().await?;
        if let Some(data) = body.get("data").and_then(|d| d.as_array()) {
            return Ok(data
                .iter()
                .filter_map(|m| m.get("id").and_then(|id| id.as_str()))
                .map(|id| ModelInfo {
                    id: id.to_string(),
                    provider: "anthropic".to_string(),
                })
                .collect());
        }
    }
    Err(QueryError::UnexpectedFormat)
}
