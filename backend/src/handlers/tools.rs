use axum::{extract::State, Json};
use std::sync::Arc;
use tracing::info;
use crate::db::AppState;
use crate::error::AppResult;
use crate::tools::ToolsResponse;

/// GET /tools: the full canonical tool registry as a BAG TREE (plan 0047
/// D2) — `{"bags": [ToolBagSpec, ...]}`, named bags in registry order, the
/// default bag last; tools within a bag in registry order (so the flattened
/// order is deterministic — the frontend rebuilds `enabledTools` from it,
/// keeping the wire's `tools` array, and hence the prompt-cache key,
/// stable).
///
/// The checked bags expand to their member tool names, which go back dense-in
/// as `tools` on every POST /, where `chat.rs` resolves them against the same
/// registry via `specs_for` (unknown name → 400). The wire contract
/// (`tools: string[]` of tool names) is unchanged (D3).
///
/// Provider-independent: the registry is the same for every provider (the
/// per-provider encoding happens in `llm/`), so there is no mock branch here.
pub async fn get_tools(
    State(_state): State<Arc<AppState>>,
) -> AppResult<Json<ToolsResponse>> {
    let bags = crate::tools::all_bags();
    info!("GET /tools bags={}", bags.len());
    Ok(Json(ToolsResponse { bags }))
}
