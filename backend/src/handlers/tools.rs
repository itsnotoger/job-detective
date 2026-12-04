use crate::db::AppState;
use crate::error::AppResult;
use crate::tools::ToolsResponse;
use axum::{extract::State, Json};
use std::sync::Arc;
use tracing::info;

pub async fn get_tools(State(state): State<Arc<AppState>>) -> AppResult<Json<ToolsResponse>> {
    let bags = crate::tools::all_bags(&state.tools);
    info!("GET /tools bags={}", bags.len());
    Ok(Json(ToolsResponse { bags }))
}
