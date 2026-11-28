use crate::db::AppState;
use crate::error::AppResult;
use crate::handlers::models::{Severity, ValidateResponse, Violation, ViolationType};
use crate::models::{ApiConversationMessage, Conversation, ConversationMessage, RenameRequest, ViewRequest};
use crate::tree;
use axum::{extract::State, Json};
use chrono::NaiveDateTime;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Arc;
use tracing::{info, warn};

#[derive(Serialize)]
pub struct ConversationWithMessages {
    pub id: String,
    pub title: String,
    pub model_id: Option<String>,
    pub selected_path_variants: Vec<(String, i64)>,
    pub messages: Vec<ApiConversationMessage>,
    /// Dense per the bvcv module contract (`backend/src/handlers/bvcv.rs`).
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
    pub last_seen_revision: i64,
    pub updated_at: NaiveDateTime,
    /// The client's sync watermark, read before the query per the generation registry protocol (`backend/src/handlers/generation.rs`).
    pub active_generation_seq: Option<u64>,
    pub just_seen: Vec<String>,
}

#[derive(Serialize)]
pub struct ConversationListItem {
    pub id: String,
    pub title: String,
    pub model_id: Option<String>,
    pub kind: String,
    pub unseen: bool,
    pub revision: i64,
    pub last_seen_revision: i64,
    pub updated_at: NaiveDateTime,
}

pub async fn list_conversations(State(state): State<Arc<AppState>>) -> AppResult<Json<Vec<ConversationListItem>>> {
    let rows = sqlx::query!(
        r#"SELECT id, title, model_id, kind, revision, last_seen_revision, updated_at,
                      EXISTS(SELECT 1 FROM conversation_messages m
                             WHERE m.conversation_id = conversations.id
                               AND m.revision > m.last_seen_revision) AS unseen
               FROM conversations ORDER BY updated_at DESC"#
    )
    .fetch_all(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let conversations: Vec<ConversationListItem> = rows
        .into_iter()
        .map(|r| ConversationListItem {
            id: r.id,
            title: r.title,
            model_id: r.model_id,
            kind: r.kind,
            unseen: r.unseen != 0,
            revision: r.revision,
            last_seen_revision: r.last_seen_revision,
            updated_at: r.updated_at,
        })
        .collect();

    info!("GET /conversations count={}", conversations.len());
    Ok(Json(conversations))
}

fn is_branching_point(
    role: &str,
    run_id: Option<&str>,
    parent_id: Option<&str>,
    role_by_id: &std::collections::HashMap<&str, &str>,
) -> bool {
    match role {
        "user" => true,
        "synthetic" => match (run_id, parent_id) {
            (Some(rid), Some(pid)) => {
                role_by_id.get(pid).is_some_and(|parent_role| *parent_role == "user") && rid == format!("r_{}", pid)
            }
            _ => false,
        },
        _ => false,
    }
}

pub async fn get_conversation(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(conversation_id): axum::extract::Path<String>,
) -> AppResult<Json<ConversationWithMessages>> {
    let active_generation_seq = state.generations.get(&conversation_id).map(|g| g.watermark());

    let selected_path_variants = if tree::find_root(&state.db, &conversation_id).await?.is_some() {
        tree::walk_selected_path(&state.db, &conversation_id).await?
    } else {
        Vec::new()
    };

    let mut tx = state.db.begin().await?;

    let row = sqlx::query!(
        "SELECT id, title, model_id, revision, updated_at FROM conversations WHERE id = ?",
        conversation_id
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        if matches!(e, sqlx::Error::RowNotFound) {
            crate::error::AppError::ValidationError(format!("Conversation not found: {}", conversation_id))
        } else {
            crate::error::AppError::DatabaseError(e)
        }
    })?;

    let conv = Conversation { id: row.id, title: row.title, model_id: row.model_id };
    let last_seen_revision = row.revision;
    let updated_at = row.updated_at;

    let rows = sqlx::query_as!(
        ConversationMessage,
        "SELECT id, conversation_id, role, created_at, parent_message_id, variant, branch_viewed_child_variant, run_id, stop_reason, provisional, revision, last_seen_revision FROM conversation_messages WHERE conversation_id = ? ORDER BY created_at ASC",
        conversation_id
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let pre_unseen_ids: std::collections::HashSet<&str> =
        rows.iter().filter(|r| r.revision > r.last_seen_revision).map(|r| r.id.as_str()).collect();
    let just_seen: Vec<String> = selected_path_variants
        .iter()
        .filter(|(id, _)| pre_unseen_ids.contains(id.as_str()))
        .map(|(id, _)| id.clone())
        .collect();

    sqlx::query!("UPDATE conversations SET last_seen_revision = revision WHERE id = ?", conversation_id)
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    for (id, _) in &selected_path_variants {
        sqlx::query!(
            "UPDATE conversation_messages SET last_seen_revision = revision WHERE id = ? AND conversation_id = ?",
            id,
            conversation_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    tx.commit().await.map_err(crate::error::AppError::DatabaseError)?;

    // Regroup each message's content blocks from `content_blocks` (the DB row no
    // longer carries a content column). Done on the pool after the tx commits.
    let mut messages: Vec<ApiConversationMessage> = Vec::with_capacity(rows.len());
    for row in rows {
        let blocks = crate::content::regroup_blocks(&state.db, &row.id).await?;
        messages.push(ApiConversationMessage::from_db_row(row, blocks));
    }

    let path_ids: std::collections::HashSet<&str> = selected_path_variants.iter().map(|(id, _)| id.as_str()).collect();
    for m in &mut messages {
        if path_ids.contains(m.id.as_str()) {
            m.unseen = false;
        }
    }

    info!("GET /conversations/:id id={} msg_count={} just_seen={}", conversation_id, messages.len(), just_seen.len());

    // Build the dense branch_viewed_child_variant map: every branching-point
    // node with ≥1 child appears as a key, keyed structurally (see the bvcv
    // module header); non-branching-point rows carry no key.
    let child_parents: std::collections::HashSet<&str> =
        messages.iter().filter_map(|m| m.parent_message_id.as_deref()).collect();
    let role_by_id: std::collections::HashMap<&str, &str> =
        messages.iter().map(|m| (m.id.as_str(), m.role.as_str())).collect();
    let branch_viewed_child_variant: HashMap<String, i64> = messages
        .iter()
        .filter(|m| {
            child_parents.contains(m.id.as_str())
                && is_branching_point(m.role.as_str(), m.run_id.as_deref(), m.parent_message_id.as_deref(), &role_by_id)
        })
        .map(|m| (m.id.clone(), m.branch_viewed_child_variant))
        .collect();

    Ok(Json(ConversationWithMessages {
        id: conv.id,
        title: conv.title,
        model_id: conv.model_id,
        selected_path_variants,
        messages,
        branch_viewed_child_variant,
        last_seen_revision,
        updated_at,
        active_generation_seq,
        just_seen,
    }))
}

/// GET /conversations/:id/validate: report the true-corruption violations in a
/// conversation. Read-only — each violation carries only semantic keys
/// (`type`, `node_id`, `on_active_path`, `level`); the frontend owns all human
/// copy; no fix is proposed or applied. Clean input returns 200 with an empty
/// body; an unknown conversation id is a 400, not a 404. `on_active_path` is
/// set only for the path-tied kind (the current leaf). Legal resumable leaf
/// states are NOT violations — the D9 leaf contract, incl. the
/// continuation/non-continuation/mixed-turn gate, is shared with the chat
/// handler (`backend/src/handlers/chat.rs`).
pub async fn validate_conversation(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(conversation_id): axum::extract::Path<String>,
) -> AppResult<Json<ValidateResponse>> {
    let row = sqlx::query!("SELECT id, title, model_id FROM conversations WHERE id = ?", conversation_id)
        .fetch_one(&state.db)
        .await
        .map_err(|e| {
            if matches!(e, sqlx::Error::RowNotFound) {
                crate::error::AppError::ValidationError(format!("Conversation not found: {}", conversation_id))
            } else {
                crate::error::AppError::DatabaseError(e)
            }
        })?;
    let conv = Conversation { id: row.id, title: row.title, model_id: row.model_id };

    // misplaced_notice: the `run_id IS NULL` discriminator excludes the legal
    // D13 run-member shape (truncation notices are synthetic run members with
    // non-NULL run_id).
    let misplaced_rows = sqlx::query!(
        r#"SELECT id FROM conversation_messages
           WHERE conversation_id = ? AND role = 'synthetic' AND run_id IS NULL
           AND EXISTS (
               SELECT 1 FROM conversation_messages p
               WHERE p.id = conversation_messages.parent_message_id
               AND p.role = 'assistant'
           )"#,
        conversation_id
    )
    .fetch_all(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // notice_leaf: a correctly-placed leaf synthetic whose run was deleted.
    // NOT flagged:
    //  - a mid-tree synthetic (U -> N -> head, a non-leaf);
    //  - a misplaced synthetic (parented under an assistant) — only misplaced_notice;
    //  - the user-run N (discriminator: the bvcv module header) — a legal continuable state;
    //  - a provisional branch-flow notice (self-referencing run_id: see provisional.rs) — in flight, never a dead end.
    // An ERROR.
    let notice_leaf_rows = sqlx::query!(
        r#"SELECT id FROM conversation_messages
           WHERE conversation_id = ? AND role = 'synthetic' AND provisional = 0
           AND EXISTS (
               SELECT 1 FROM conversation_messages p
               WHERE p.id = conversation_messages.parent_message_id
               AND p.role = 'user'
           )
           AND NOT EXISTS (
               SELECT 1 FROM conversation_messages c
               WHERE c.parent_message_id = conversation_messages.id
           )
           AND NOT EXISTS (
               SELECT 1 FROM conversation_messages p
               WHERE p.id = conversation_messages.parent_message_id
               AND p.role = 'user'
               AND conversation_messages.run_id = 'r_' || p.id
           )"#,
        conversation_id
    )
    .fetch_all(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let mut violations: Vec<Violation> = Vec::new();

    for r in &misplaced_rows {
        violations.push(Violation {
            r#type: ViolationType::MisplacedNotice,
            node_id: r.id.clone(),
            on_active_path: false,
            level: Severity::Warning,
            count: 1,
        });
    }

    for r in &notice_leaf_rows {
        violations.push(Violation {
            r#type: ViolationType::NoticeLeaf,
            node_id: r.id.clone(),
            on_active_path: false,
            level: Severity::Error,
            count: 1,
        });
    }

    // (2) invariant: validate the persisted dense bvcv map with the shared
    // dense validator (see the bvcv module header). The Err is the finding,
    // not an error to propagate.
    let bvcv_rows = sqlx::query!(
        "SELECT id, role, parent_message_id, run_id, branch_viewed_child_variant FROM conversation_messages WHERE conversation_id = ?",
        conversation_id
    )
    .fetch_all(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;
    let bvcv_child_parents: std::collections::HashSet<&str> =
        bvcv_rows.iter().filter_map(|r| r.parent_message_id.as_deref()).collect();
    let bvcv_role_by_id: std::collections::HashMap<&str, &str> =
        bvcv_rows.iter().map(|r| (r.id.as_str(), r.role.as_str())).collect();
    let persisted_bvcv: std::collections::HashMap<String, i64> = bvcv_rows
        .iter()
        .filter(|r| {
            bvcv_child_parents.contains(r.id.as_str())
                && is_branching_point(
                    r.role.as_str(),
                    r.run_id.as_deref(),
                    r.parent_message_id.as_deref(),
                    &bvcv_role_by_id,
                )
        })
        .map(|r| (r.id.clone(), r.branch_viewed_child_variant))
        .collect();
    if let Err(e) = crate::handlers::bvcv::validate_dense_bvcv(
        &state,
        &conv.id,
        &persisted_bvcv,
        crate::handlers::bvcv::PathCheck::None,
    )
    .await
    {
        violations.push(Violation {
            r#type: ViolationType::Invariant,
            node_id: crate::handlers::bvcv::invariant_node_id(&e, &conv.id),
            on_active_path: false,
            level: Severity::Error,
            count: 1,
        });
    }

    if violations.is_empty() {
        return Ok(Json(ValidateResponse { violations }));
    }

    let needs_leaf = violations.iter().any(|v| matches!(v.r#type, ViolationType::NoticeLeaf));
    if needs_leaf {
        match tree::find_current_leaf(&state.db, &conv.id).await {
            Ok(current_leaf) => {
                for v in &mut violations {
                    if matches!(v.r#type, ViolationType::NoticeLeaf) {
                        v.on_active_path = v.node_id == current_leaf;
                    }
                }
            }
            Err(e) => {
                warn!("GET /validate: could not determine current leaf for {conversation_id}: {e}");
            }
        }
    }

    // (5) Collapse duplicates: the user-visible identity of an issue is the
    // (type, level, on_active_path) triple — the wire carries no message text.
    let mut collapsed: Vec<Violation> = Vec::with_capacity(violations.len());
    let mut seen: std::collections::HashMap<(ViolationType, Severity, bool), usize> = std::collections::HashMap::new();
    for v in violations {
        let key = (v.r#type, v.level, v.on_active_path);
        match seen.get(&key) {
            Some(&idx) => collapsed[idx].count += 1,
            None => {
                seen.insert(key, collapsed.len());
                collapsed.push(Violation {
                    r#type: v.r#type,
                    node_id: v.node_id,
                    on_active_path: v.on_active_path,
                    level: v.level,
                    count: 1,
                });
            }
        }
    }
    violations = collapsed;

    info!(
        "GET /conversations/:id/validate id={} distinct_violations={} total_violations={}",
        conversation_id,
        violations.len(),
        violations.iter().map(|v| v.count).sum::<u32>()
    );

    Ok(Json(ValidateResponse { violations }))
}

/// PUT /conversations/:id/view
///
/// Persist the dense navigation state (bvcv) with no structural change:
/// validate the complete dense map (shared validator, SelectedPath mode) and
/// idempotently upsert the stored values. The bvcv change IS the seen event —
/// there is no separate mark endpoint. Frontend-originated surface: the
/// testkit must never call it to *set* navigation state (a test navigates
/// there — edit ops + `switch_sibling` — and never writes the state it wants);
/// persisting the tracked state, whose values the testkit only legally reached
/// via the nav writers, via the testkit's `flush_bvcv` surface IS the D13
/// seen/unseen surface (plan 0134 I10).
pub async fn put_conversation_view(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(conversation_id): axum::extract::Path<String>,
    Json(payload): Json<ViewRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let row = sqlx::query!("SELECT id FROM conversations WHERE id = ?", conversation_id)
        .fetch_optional(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    if row.is_none() {
        return Err(crate::error::AppError::ValidationError(format!("Conversation not found: {}", conversation_id)));
    }

    let validated = crate::handlers::bvcv::validate_dense_bvcv(
        &state,
        &conversation_id,
        &payload.branch_viewed_child_variant,
        crate::handlers::bvcv::PathCheck::SelectedPath,
    )
    .await?;
    let selected_path = validated.selected_path.unwrap_or_default();

    let mut tx = state.db.begin().await.map_err(crate::error::AppError::DatabaseError)?;
    for (id, variant) in &payload.branch_viewed_child_variant {
        sqlx::query!(
            "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ? AND conversation_id = ?",
            *variant,
            id,
            conversation_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }
    let mut just_seen: Vec<String> = Vec::new();
    for (id, _) in &selected_path {
        let result = sqlx::query!(
            "UPDATE conversation_messages SET last_seen_revision = revision WHERE id = ? AND conversation_id = ? AND revision > last_seen_revision",
            id,
            conversation_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        if result.rows_affected() > 0 {
            just_seen.push(id.clone());
        }
    }
    let conv_unseen_row = sqlx::query!(
        "SELECT EXISTS(SELECT 1 FROM conversation_messages WHERE conversation_id = ? AND revision > last_seen_revision) AS unseen",
        conversation_id
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;
    tx.commit().await.map_err(crate::error::AppError::DatabaseError)?;

    info!(
        "PUT /conversations/:id/view id={} entries={} just_seen={}",
        conversation_id,
        payload.branch_viewed_child_variant.len(),
        just_seen.len()
    );

    Ok(Json(serde_json::json!({
        "status": "ok",
        "branch_viewed_child_variant": payload.branch_viewed_child_variant,
        "just_seen": just_seen,
        "unseen": conv_unseen_row.unseen != 0,
    })))
}

/// PATCH /conversations/:id — rename the conversation (plan 0054, D3).
///
/// The rename is METADATA-ONLY: the update touches `title` alone. Neither
/// `revision` (the content-commit counter) nor `updated_at` (the sidebar sort
/// key) is bumped — a rename is not a content commit, and it must not jiggle
/// the conversation to the top of the `updated_at DESC` list. The stored
/// title is the trimmed input (validation is defined on the trimmed value).
/// An unknown conversation id is a 404.
pub async fn rename_conversation(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(conversation_id): axum::extract::Path<String>,
    Json(payload): Json<RenameRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let title = payload.title.trim();
    if title.is_empty() {
        return Err(crate::error::AppError::ValidationError(format!(
            "title must be non-empty after trimming (got {:?})",
            payload.title
        )));
    }
    if title.chars().count() > 200 {
        return Err(crate::error::AppError::ValidationError(format!(
            "title exceeds the 200-character limit (got {} characters)",
            title.chars().count()
        )));
    }

    let result = sqlx::query!("UPDATE conversations SET title = ? WHERE id = ?", title, conversation_id)
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    if result.rows_affected() == 0 {
        return Err(crate::error::AppError::NotFound(format!("Conversation not found: {}", conversation_id)));
    }

    info!("PATCH /conversations/:id id={} title_chars={}", conversation_id, title.chars().count());

    Ok(Json(serde_json::json!({
        "status": "ok",
        "id": conversation_id,
        "title": title,
    })))
}

/// DELETE /conversations/:id — delete the conversation (plan 0054, Inc 2).
///
/// Active-generation guard (D5): a conversation with an in-flight generation
/// is rejected with a 409 carrying the raw details — no auto-stop; the
/// conversation's Stop button is the explicit escape path. The check is the
/// same registry probe `assert_no_active_generation` uses
/// (`backend/src/handlers/apps/messages.rs`): the in-memory registry is
/// authoritative.
///
/// No bvcv payload: the conversation ceases to exist, so there is no
/// navigation state to return. No migration: the FK cascade (the write pool
/// runs with `PRAGMA foreign_keys` ON) removes `conversation_messages`
/// (including the per-node `branch_viewed_child_variant` column),
/// `content_blocks`, and the `conversation_applications` link rows; the
/// linked `applications` rows are untouched.
///
/// An unknown conversation id is a 404 (rows_affected() == 0).
pub async fn delete_conversation(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(conversation_id): axum::extract::Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    if state.generations.get(&conversation_id).is_some() {
        return Err(crate::error::AppError::Conflict(format!(
            "conversation {conversation_id}: a generation is already active"
        )));
    }

    let result = sqlx::query!("DELETE FROM conversations WHERE id = ?", conversation_id)
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    if result.rows_affected() == 0 {
        return Err(crate::error::AppError::NotFound(format!("Conversation not found: {}", conversation_id)));
    }

    info!("DELETE /conversations/:id id={}", conversation_id);

    Ok(Json(serde_json::json!({
        "status": "ok",
        "id": conversation_id,
    })))
}
