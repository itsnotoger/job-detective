<<<<<<< HEAD
use axum::response::{IntoResponse, Response};
use axum::http::StatusCode;
use serde_json::json;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("Database error: {0}")]
    DbError(#[from] sqlx::Error),
=======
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
>>>>>>> temp-cleanup-merge

    #[error("Validation error: {0}")]
    ValidationError(String),

<<<<<<< HEAD
    #[error("Internal server error")]
    Internal(String),
=======
    #[error("Internal error")]
    InternalError(#[from] anyhow::Error),
>>>>>>> temp-cleanup-merge
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
<<<<<<< HEAD
        let (status, message) = match self {
            AppError::DbError(e) => {
                tracing::error!("Database error: {:?}", e);
                (StatusCode::INTERNAL_SERVER_ERROR, "Internal database error".to_string())
            }
            AppError::ValidationError(e) => (StatusCode::BAD_REQUEST, e),
            AppError::Internal(e) => {
                tracing::error!("Internal error: {}", e);
                (StatusCode::INTERNAL_SERVER_ERROR, "Internal server error".to_string())
            }
=======
        let (status, message) = match {
            AppError::DatabaseError(_) => (StatusCode::INTERNAL_SERVER_ERROR, self.to_string()),
            AppError::NetworkError(_) => (StatusCode::BAD_GATEWAY, self.to_string()),
            AppError::ValidationError(msg) => (StatusCode::BAD_REQUEST, msg),
            AppError::InternalError(_) => (StatusCode::INTERNAL_SERVER_ERROR, self.to_string()),
>>>>>>> temp-cleanup-merge
        };

        let body = json!({
            "error": message,
<<<<<<< HEAD
            "details": self.to_string()
=======
>>>>>>> temp-cleanup-merge
        });

        (status, axum::Json(body)).into_response()
    }
}

pub type AppResult<T> = Result<T, AppError>;
