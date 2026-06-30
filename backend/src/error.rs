use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use thiserror::Error;

#[derive(Error, Debug)]
pub enum AppError {
    #[error("Database error: {0}")]
    DatabaseError(#[from] sqlx::Error),
    #[error("Network error: {0}")]
    NetworkError(#[from] reqwest::Error),
    #[error("Validation error: {0}")]
    ValidationError(String),
    #[error("Internal error: {0}")]
    InternalError(#[from] anyhow::Error),
    #[error("Feature not implemented: {0}")]
    NotImplemented(String),
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = match &self {
            AppError::ValidationError(_) => StatusCode::BAD_REQUEST,
            AppError::NetworkError(_) => StatusCode::BAD_GATEWAY,
            AppError::NotImplemented(_) => StatusCode::NOT_IMPLEMENTED,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };

        let error_str = match &self {
            AppError::ValidationError(ref msg) => msg.clone(),
            AppError::NetworkError(ref e) => e.to_string(),
            AppError::NotImplemented(ref msg) => msg.clone(),
            _ => "An internal server error occurred".to_string(),
        };

        let details = self.to_string();

        // Log full error details on the backend so they're visible in logs
        // regardless of whether the frontend displays them.
        match &self {
            AppError::ValidationError(_) => {
                tracing::warn!("Validation error: {}", details);
            }
            AppError::NetworkError(_) => {
                tracing::error!("Network error: {}", details);
            }
            AppError::DatabaseError(_) => {
                tracing::error!("Database error: {}", details);
            }
            AppError::InternalError(_) => {
                tracing::error!("Internal error: {}", details);
            }
            AppError::NotImplemented(_) => {
                tracing::info!("Feature not implemented: {}", details);
            }
        }

        let body = json!({
            "error": error_str,
            "details": details
        });

        (status, axum::Json(body)).into_response()
    }
}

pub type AppResult<T> = Result<T, AppError>;
