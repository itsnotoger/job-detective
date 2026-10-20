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
    #[error("Not found: {0}")]
    NotFound(String),
    #[error("Bad gateway: {0}")]
    BadGateway(String),
    #[error("Conflict: {0}")]
    Conflict(String),
    #[error("Internal error: {0}")]
    InternalError(#[from] anyhow::Error),
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = match &self {
            AppError::ValidationError(_) => StatusCode::BAD_REQUEST,
            AppError::NotFound(_) => StatusCode::NOT_FOUND,
            AppError::NetworkError(_) => StatusCode::BAD_GATEWAY,
            AppError::BadGateway(_) => StatusCode::BAD_GATEWAY,
            AppError::Conflict(_) => StatusCode::CONFLICT,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };

        let error_str = match &self {
            AppError::ValidationError(ref msg) => msg.clone(),
            AppError::NotFound(ref msg) => msg.clone(),
            AppError::NetworkError(ref e) => e.to_string(),
            AppError::BadGateway(ref msg) => msg.clone(),
            AppError::Conflict(ref msg) => msg.clone(),
            _ => "An internal server error occurred".to_string(),
        };

        let details = self.to_string();

        // Log full error details on the backend so they're visible in logs
        // regardless of whether the frontend displays them.
        match &self {
            AppError::ValidationError(_) => {
                tracing::debug!("Validation error: {}", details);
            }
            AppError::NotFound(_) => {
                tracing::debug!("Not found: {}", details);
            }
            AppError::NetworkError(_) => {
                tracing::error!("Network error: {}", details);
            }
            AppError::BadGateway(_) => {
                tracing::error!("Bad gateway: {}", details);
            }
            AppError::Conflict(_) => {
                tracing::debug!("Conflict: {}", details);
            }
            AppError::DatabaseError(_) => {
                tracing::error!("Database error: {}", details);
            }
            AppError::InternalError(_) => {
                tracing::error!("Internal error: {}", details);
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
