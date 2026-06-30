use axum::{Json, extract::{Path, State}};
use serde::Deserialize;
use std::sync::Arc;
use crate::db::AppState;
use crate::models::ForkRequest;
use crate::error::AppResult;

/// Fork a new conversation by cloning a subtree from the parent.
///
/// Conversion boundary: this function walks the tree (parent_message_id chain)
/// to build a new path for the forked conversation. The new sibling is created
/// in the ORIGINAL conversation; the new conversation gets a COPY of the path
/// messages with their tree links preserved.
///
/// Path construction (line 90-107): walk up from new_sibling_id to root,
/// reverse the chain — this is a pure tree→path conversion.
pub async fn fork_conversation(
    State(_state): State<Arc<AppState>>,
    Path(_params): Path<ForkParams>,
    Json(_payload): Json<ForkRequest>,
) -> AppResult<Json<serde_json::Value>> {
    Err(crate::error::AppError::NotImplemented(
        "Forking is not implemented".to_string(),
    ))
}

#[derive(Deserialize)]
pub struct ForkParams {
    pub parent_id: String,
}
