use axum::{extract::State, Json};
use std::sync::Arc;
use tracing::info;
use crate::db::AppState;
use crate::error::AppResult;
use crate::tools::ToolSpec;

/// GET /tools: the full canonical tool registry (plan 0041 Phase 3 PoC).
///
/// Every tool the backend knows about — a bare array of `ToolSpec`s. The
/// frontend's top-bar toggle renders one checkbox per entry, and the checked
/// names go back dense-in as `tools` on every POST /, where `chat.rs` resolves
/// them against this same registry via `specs_for` (unknown name → 400).
///
/// Provider-independent: the registry is the same for every provider (the
/// per-provider encoding happens in `llm.rs`), so there is no mock branch here.
pub async fn get_tools(
    State(_state): State<Arc<AppState>>,
) -> AppResult<Json<Vec<ToolSpec>>> {
    let specs = crate::tools::all_specs();
    info!("GET /tools count={}", specs.len());
    Ok(Json(specs))
}
