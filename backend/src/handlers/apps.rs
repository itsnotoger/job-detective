use axum::{extract::State, Json, extract::Path};
use serde::Deserialize;
use std::sync::Arc;
use sqlx::Row;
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

    // 2. Find all descendants (messages whose parent chain leads to this message).
    // BFS: find direct children, then their children, etc.
    let mut descendant_ids = Vec::new();
    let mut current_level: Vec<String> = vec![msg_id.clone()];

    while !current_level.is_empty() {
        let mut next_level = Vec::new();
        let placeholders: String = current_level.iter()
            .enumerate()
            .map(|(i, _)| format!("?{}", i + 1))
            .collect::<Vec<_>>()
            .join(",");

        let mut builder = sqlx::QueryBuilder::new(
            "SELECT id FROM conversation_messages WHERE parent_message_id IN ("
        );
        builder.push(placeholders);
        builder.push(") AND id != ");
        builder.push(msg_id);
        for id in &current_level {
            builder.push_bind(id.clone());
        }

        let child_rows = builder
            .build()
            .fetch_all(&state.db)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;

        for row in child_rows {
            if let Ok(id) = row.try_get::<String, _>("id") {
                descendant_ids.push(id.clone());
                next_level.push(id);
            }
        }
        current_level = next_level;
    }

    // 3. Delete the message and all its descendants.
    let mut delete_ids = vec![msg_id.clone()];
    delete_ids.extend(descendant_ids);

    let mut builder = sqlx::QueryBuilder::new("DELETE FROM conversation_messages WHERE id IN (");
    for (i, id) in delete_ids.iter().enumerate() {
        if i > 0 {
            builder.push(", ");
        }
        builder.push_bind(id.clone());
    }
    builder.push(")");
    builder
        .build()
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    // 4. Rebuild selected_path for the conversation.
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
    // Find the message with the highest rowid (the "last" message).
    let last_msg = sqlx::query!(
        "SELECT id FROM conversation_messages WHERE conversation_id = ? ORDER BY rowid DESC LIMIT 1",
        conversation_id
    )
    .fetch_optional(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let Some(last) = last_msg.and_then(|m| m.id) else {
        // No messages left — clear the path.
        sqlx::query!(
            "UPDATE conversations SET selected_path = '[]' WHERE id = ?",
            conversation_id
        )
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        return Ok(());
    };

    // Walk up the parent chain from the last message.
    let mut path: Vec<String> = vec![last.clone()];
    let mut current_parent: Option<String> = Some(last.clone());
    let mut visited = std::collections::HashSet::new();
    visited.insert(last.clone());

    while let Some(current_id) = current_parent {
        let parent = sqlx::query!(
            "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
            current_id
        )
        .fetch_optional(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        let next = parent.and_then(|r| r.parent_message_id);
        if next.is_none() {
            break;
        }
        let p = next.unwrap();
        if visited.contains(&p) {
            break;
        }
        visited.insert(p.clone());
        path.push(p.clone());
        current_parent = Some(p);
    }

    path.reverse();

    let path_json: String = path
        .iter()
        .map(|id| format!("\"{}\"", id))
        .collect::<Vec<_>>()
        .join(",");
    let path_json = format!("[{}]", path_json);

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
