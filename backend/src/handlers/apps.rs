use axum::{extract::State, Json, extract::Path};
use serde::Deserialize;
use std::sync::Arc;
use crate::models::{ApplicationInput, QueryToolRequest, QueryToolResponse};
use crate::db::{AppState, validate_query};
use crate::error::AppResult;

#[derive(Deserialize)]
pub struct UpdateMessageParams {
    pub msg_id: String,
}

pub async fn create_application(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<ApplicationInput>,
) -> AppResult<Json<serde_json::Value>> {
    let app_id = uuid::Uuid::new_v4().to_string();

    sqlx::query!(
        r#"
        INSERT INTO applications (
            id, company, company_score, llm_score, source,
            resume_version, job_title, job_description, applicants,
            cover_letter, response_delay, initial_response, interview_invite,
            code_challenge, first_interview, tech_interview, declined_referred,
            score, reasons, job_type, extra_stats
        )
        VALUES (
            ?, -- id
            ?, -- company
            ?, -- company_score
            ?, -- llm_score
            ?, -- source
            ?, -- resume_version
            ?, -- job_title
            ?, -- job_description
            ?, -- applicants
            ?, -- cover_letter
            ?, -- response_delay
            ?, -- initial_response
            ?, -- interview_invite
            ?, -- code_challenge
            ?, -- first_interview
            ?, -- tech_interview
            ?, -- declined_referred
            ?, -- score
            ?, -- reasons
            ?, -- job_type
            ?  -- extra_stats
        )
        "#,
        app_id,
        payload.company,
        payload.company_score,
        payload.llm_score,
        payload.source,
        payload.resume_version,
        payload.job_title,
        payload.job_description,
        payload.applicants,
        payload.cover_letter,
        payload.response_delay,
        payload.initial_response,
        payload.interview_invite,
        payload.code_challenge,
        payload.first_interview,
        payload.tech_interview,
        payload.declined_referred,
        payload.score,
        payload.reasons,
        payload.job_type,
        payload.extra_stats.unwrap_or_default()
    )
    .execute(&state.db)
    .await?;

    Ok(Json(serde_json::json!({ "id": app_id })))
}

pub async fn execute_query(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<QueryToolRequest>,
) -> AppResult<Json<QueryToolResponse>> {
    validate_query(&payload.query)?;

    let mut builder = sqlx::QueryBuilder::new(payload.query);
    let rows = builder
        .build()
        .fetch_all(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    let results: Vec<serde_json::Value> = rows.into_iter().map(|row| {
        crate::db::row_to_json_value(&row).unwrap_or(serde_json::json!({ "data": {} }))
    }).collect();

    Ok(Json(crate::models::QueryToolResponse { results }))
}

pub async fn update_message(
    State(state): State<Arc<AppState>>,
    Path(params): Path<UpdateMessageParams>,
    Json(payload): Json<serde_json::Value>,
) -> AppResult<Json<serde_json::Value>> {
    let content = payload["content"].as_str().unwrap_or("").to_string();

    sqlx::query!(
        "UPDATE conversation_messages SET content = ? WHERE id = ?",
        content,
        params.msg_id
    )
    .execute(&state.db)
    .await?;

    Ok(Json(serde_json::json!({ "status": "success" })))
}

pub async fn delete_message(
    State(state): State<Arc<AppState>>,
    Path(params): Path<UpdateMessageParams>,
) -> AppResult<Json<serde_json::Value>> {
    let msg_id = &params.msg_id;

    // 1. Find the conversation this message belongs to.
    let msg_row = sqlx::query!(
        "SELECT conversation_id FROM conversation_messages WHERE id = ?",
        msg_id
    )
    .fetch_one(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let conv_id = msg_row.conversation_id.ok_or(
        crate::error::AppError::ValidationError("Message has no conversation_id".to_string()),
    )?;

    // 2. Delete just this single message (no descendant traversal).
    sqlx::query!(
        "DELETE FROM conversation_messages WHERE id = ?",
        msg_id
    )
    .execute(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // 3. Rebuild selected_path for the conversation.
    rebuild_selected_path(&state, &conv_id).await?;

    Ok(Json(serde_json::json!({ "status": "deleted" })))
}

/// Rebuild selected_path by walking the parent chain from the highest-rowid leaf to the root.
///
/// This is a tree→path conversion: it follows parent_message_id links (tree model)
/// to reconstruct a root-to-leaf path (linear model). The highest-rowid leaf is used
/// as the starting point, representing the "last" message in the conversation.
///
/// Defensive: visited set prevents infinite loops if parent pointers form a cycle.
async fn rebuild_selected_path(
    state: &AppState,
    conversation_id: &str,
) -> AppResult<()> {
    // Find the leaf with the highest rowid (the last message inserted).
    let leaf_row = sqlx::query!(
        "SELECT id FROM conversation_messages WHERE conversation_id = ? ORDER BY rowid DESC LIMIT 1",
        conversation_id
    )
    .fetch_one(&state.db)
    .await
    .ok(); // No messages left → empty path is fine.

    let path = match leaf_row {
        Some(leaf) => {
            // Walk the parent chain from the leaf back to the root.
            let mut chain: Vec<String> = Vec::new();
            let mut current_id = leaf.id.ok_or_else(|| {
                crate::error::AppError::InternalError(anyhow::anyhow!("Leaf message has no id"))
            })?;
            let mut visited = std::collections::HashSet::new();
            visited.insert(current_id.clone());

            while let Some(parent_id) = {
                let row = sqlx::query!(
                    "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
                    current_id
                )
                .fetch_one(&state.db)
                .await
                .ok()
                .and_then(|r| r.parent_message_id);
                row
            } {
                if !visited.insert(parent_id.clone()) {
                    // Cycle detected — stop here.
                    break;
                }
                chain.push(parent_id.clone());
                current_id = parent_id;
            }

            // Reverse to get root→leaf order.
            chain.reverse();

            // If the walk didn't reach the root (e.g. parent is null mid-chain),
            // the path is incomplete but still valid.
            chain
        }
        None => Vec::new(),
    };

    let path_json = serde_json::to_string(&path).unwrap_or_default();
    sqlx::query!(
        "UPDATE conversations SET selected_path = ? WHERE id = ?",
        path_json,
        conversation_id
    )
    .execute(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    Ok(())
}
