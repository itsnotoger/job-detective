use super::FirstNodePlacement;
use crate::content::ContentBlock;
use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::generation::GenRelay;
use crate::handlers::chat::fetch_history;
use crate::llm::{build_messages, BranchPoint, Message};
use crate::models::{ApiConversationMessage, ChainNode, ConversationMessage};
use crate::tools::{execute_tool, ToolSpec};
use crate::tree;
use sqlx::sqlite::SqliteConnection;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub(crate) async fn fetch_relay_row(state: &Arc<AppState>, id: &str) -> AppResult<ApiConversationMessage> {
    let row = sqlx::query_as!(
        ConversationMessage,
        "SELECT id, conversation_id, role, created_at, parent_message_id, variant, branch_viewed_child_variant, run_id, stop_reason, provisional, revision, last_seen_revision FROM conversation_messages WHERE id = ?",
        id
    )
    .fetch_one(&state.db)
    .await
    .map_err(AppError::DatabaseError)?;
    let blocks = crate::content::regroup_blocks(&state.db, id).await?;
    Ok(ApiConversationMessage::from_db_row(row, blocks))
}

pub(super) async fn insert_node(
    tx: &mut SqliteConnection,
    conversation_id: &str,
    node: &ChainNode,
    parent: Option<&str>,
    variant: i64,
    run_id: &str,
) -> AppResult<()> {
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason)
         VALUES (?, ?, ?, ?, ?, ?, 0, ?)",
        node.id,
        conversation_id,
        node.role,
        parent,
        variant,
        run_id,
        node.stop_reason,
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;
    // Insert the node's content blocks in the same tx. For an R node `parent`
    // is the C row, whose blocks are already committed — so the tool_result
    // pairing FK resolves against it; for C/A/N there are no tool_result
    // blocks, so the FK lookup is a no-op.
    crate::content::insert_content_blocks(tx, &node.id, &node.blocks, parent).await?;
    Ok(())
}

pub(super) async fn persist_head(
    state: &Arc<AppState>,
    relay: &GenRelay,
    head: &ChainNode,
    run_id: &str,
    first: &FirstNodePlacement,
    conversation_id: &str,
) -> AppResult<(Option<ApiConversationMessage>, Option<i64>)> {
    let mut tx = state.db.begin().await?;

    let (notice_id, head_parent, head_variant, branch_viewed_variant, promote_head_in_place) = match first {
        FirstNodePlacement::Chat { head_parent } => (None, head_parent.clone(), 1, None, false),
        FirstNodePlacement::Branch { branch_point_id, notice, provisional_node_id, provisional_variant, head_id } => {
            let prov = sqlx::query!(
                "SELECT id, provisional FROM conversation_messages WHERE id = ? AND conversation_id = ?",
                provisional_node_id,
                conversation_id
            )
            .fetch_optional(&mut *tx)
            .await
            .map_err(AppError::DatabaseError)?
            .ok_or_else(|| {
                AppError::InternalError(anyhow::anyhow!(
                    "branch run's provisional node {provisional_node_id} (conversation {conversation_id}) is missing — it was persisted at run start but is gone (rolled back, or never committed)"
                ))
            })?;
            if !prov.provisional {
                return Err(AppError::InternalError(anyhow::anyhow!(
                    "branch run's provisional node {provisional_node_id} (conversation {conversation_id}) is not provisional — it was already promoted or rolled back before persist_head (corruption)"
                )));
            }
            let is_quiet = notice.is_none();
            if is_quiet && (*provisional_node_id != head.id || head.id != *head_id) {
                return Err(AppError::InternalError(anyhow::anyhow!(
                    "quiet branch run's provisional node id {provisional_node_id} / pre-generated head id {head_id} / head node id {} do not all agree (invariant violation)",
                    head.id
                )));
            }
            let mut notice_id: Option<String> = None;
            let (head_parent, head_variant, promote_head_in_place) = if is_quiet {
                (branch_point_id.clone(), *provisional_variant, true)
            } else {
                sqlx::query!(
                    "UPDATE conversation_messages
                     SET provisional = 0, source_variant = NULL, run_id = ?
                     WHERE id = ? AND conversation_id = ?",
                    run_id,
                    provisional_node_id,
                    conversation_id
                )
                .execute(&mut *tx)
                .await
                .map_err(AppError::DatabaseError)?;
                notice_id = Some(provisional_node_id.clone());
                (provisional_node_id.clone(), 1, false)
            };

            // The stored bvcv is authoritative and is NOT rewritten here. The
            // branch point was already re-pointed to the new variant at run start
            // (the provisional persist) — the "view follows the run" state — and a
            // mid-run client view flush (PUT /view) may have re-pointed it to a
            // different sibling since; a wholesale write would clobber that
            // navigation (the run-end snap). Same "left alone" principle as the
            // rollback path (provisional.rs).
            (notice_id, head_parent, head_variant, Some(*provisional_variant), promote_head_in_place)
        }
    };

    if promote_head_in_place {
        sqlx::query!(
            "UPDATE conversation_messages
             SET role = ?, stop_reason = ?, provisional = 0, source_variant = NULL
             WHERE id = ? AND conversation_id = ?",
            head.role,
            head.stop_reason,
            head.id,
            conversation_id
        )
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;
        // Replace the provisional node's (empty) blocks with the assistant
        // node's blocks. The promoted node is an assistant node, so there are
        // no tool_result blocks and the FK parent is None.
        sqlx::query!("DELETE FROM content_blocks WHERE message_id = ?", head.id)
            .execute(&mut *tx)
            .await
            .map_err(AppError::DatabaseError)?;
        crate::content::insert_content_blocks(&mut tx, &head.id, &head.blocks, None).await?;
    } else {
        insert_node(&mut tx, conversation_id, head, Some(&head_parent), head_variant, run_id).await?;
    }
    crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
    crate::db::bump_node_revision(&mut tx, &head.id).await?;
    if let Some(nid) = &notice_id {
        crate::db::bump_node_revision(&mut tx, nid).await?;
    }
    tx.commit().await.map_err(AppError::DatabaseError)?;

    let notice_node = match &notice_id {
        Some(nid) => Some(fetch_relay_row(state, nid).await?),
        None => None,
    };
    if let Some(nn) = &notice_node {
        relay.send_message(nn);
    }
    let head_node = fetch_relay_row(state, &head.id).await?;
    relay.send_message(&head_node);
    Ok((notice_node, branch_viewed_variant))
}

pub(super) async fn persist_internal(
    state: &Arc<AppState>,
    relay: &GenRelay,
    node: &ChainNode,
    run_id: &str,
    parent: Option<&str>,
    conversation_id: &str,
) -> AppResult<ApiConversationMessage> {
    let mut tx = state.db.begin().await?;
    insert_node(&mut tx, conversation_id, node, parent, 0, run_id).await?;
    crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
    crate::db::bump_node_revision(&mut tx, &node.id).await?;
    tx.commit().await.map_err(AppError::DatabaseError)?;
    let row = fetch_relay_row(state, &node.id).await?;
    relay.send_message(&row);
    Ok(row)
}

pub(super) async fn execute_tools_round(
    state: &Arc<AppState>,
    tx: &mut SqliteConnection,
    uses: &[(String, String, serde_json::Value)],
    in_messages: &[Message],
    conversation_id: &str,
    resolved_specs: &[ToolSpec],
) -> AppResult<Vec<ContentBlock>> {
    let mut result_blocks: Vec<ContentBlock> = Vec::new();
    for (id, name, input) in uses {
        let (content, is_error) = if !resolved_specs.iter().any(|s| s.name == *name) {
            (
                format!(
                    "tool '{name}' was requested but is not in the offered set (offered: {})",
                    resolved_specs.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")
                ),
                true,
            )
        } else {
            match execute_tool(&mut *tx, &state.db_ro, name, input, in_messages, conversation_id).await {
                Ok(out) => (out, false),
                Err(e) => (e.to_string(), true),
            }
        };
        result_blocks.push(ContentBlock::ToolResult {
            tool_use_id: id.clone(),
            content: serde_json::Value::String(content),
            is_error,
        });
    }
    Ok(result_blocks)
}

pub(super) async fn build_llm_input(
    state: &Arc<AppState>,
    leaf_id: &str,
    resolved_specs: &[ToolSpec],
) -> AppResult<(Vec<Message>, Vec<BranchPoint>)> {
    let path = tree::walk_up_to_root(&state.db, leaf_id).await?;
    let history = fetch_history(state, &path).await?;
    // Branch points come from the UNFILTERED history: the run-segment end
    // computation (first assistant/tool_use after a U) needs every node role,
    // including the tool nodes the no-tools shaping filters out below.
    let path_roles: Vec<(String, String)> =
        history.iter().filter_map(|h| h.id.as_ref().map(|id| (id.clone(), h.role.clone()))).collect();
    let branch_points = crate::llm::cache::compute_branch_points(&state.db, &path_roles).await?;
    let shaped: Vec<crate::llm::messages::ShapedMessage> = if resolved_specs.is_empty() {
        history.iter().filter(|h| !matches!(h.role.as_str(), "tool_use" | "tool_result")).cloned().collect()
    } else {
        history
    };
    let messages = build_messages(state, &shaped, None).await?;
    Ok((messages, branch_points))
}

pub(super) async fn inject_truncation_notice(
    state: &Arc<AppState>,
    relay: &GenRelay,
    conversation_id: &str,
    run_id: &str,
    truncated_a_id: &str,
    resolved_specs: &[ToolSpec],
) -> AppResult<(ApiConversationMessage, String, Vec<Message>, Vec<BranchPoint>)> {
    let n_id = uuid::Uuid::new_v4().to_string();
    let notice_blocks =
        vec![ContentBlock::Text { text: crate::content::system_notice(crate::content::TRUNCATION_NOTICE_BODY) }];
    let n_node = ChainNode { id: n_id.clone(), role: "synthetic".into(), blocks: notice_blocks, stop_reason: None };
    let n_row = persist_internal(state, relay, &n_node, run_id, Some(truncated_a_id), conversation_id).await?;
    // The truncation notice is a synthetic node INSIDE the current assistant
    // run: it adds no variant children to any user run, so the rebuilt branch
    // points equal the caller's (chat/branch runs keep their request-time
    // snapshot; continue has no snapshot and adopts these).
    let (new_in, branch_points) = build_llm_input(state, &n_id, resolved_specs).await?;
    Ok((n_row, n_id, new_in, branch_points))
}

/// The source rows were committed by earlier units, so they are gathered on the
/// pool BEFORE the unit-2 write transaction opens — keeping the write unit
/// minimal and the reads on committed pre-round state.
pub(super) async fn fetch_r_source(
    state: &Arc<AppState>,
    c_id: &str,
    existing_r_id: Option<&str>,
) -> AppResult<(Vec<(String, String, serde_json::Value)>, HashMap<String, ContentBlock>)> {
    let c_blocks = crate::content::regroup_blocks(&state.db, c_id).await?;
    let c_uses: Vec<(String, String, serde_json::Value)> = c_blocks
        .iter()
        .filter_map(|b| match b {
            ContentBlock::ToolUse { id, name, input } => Some((id.clone(), name.clone(), input.clone())),
            _ => None,
        })
        .collect();

    let mut existing: HashMap<String, ContentBlock> = HashMap::new();
    if let Some(r_id) = existing_r_id {
        let r_blocks = crate::content::regroup_blocks(&state.db, r_id).await?;
        for b in r_blocks {
            if let ContentBlock::ToolResult { tool_use_id, .. } = &b {
                existing.insert(tool_use_id.clone(), b.clone());
            }
        }
    }
    Ok((c_uses, existing))
}

pub(super) fn merge_r_blocks(
    c_uses: &[(String, String, serde_json::Value)],
    mut existing: HashMap<String, ContentBlock>,
    new_results: &[ContentBlock],
) -> Vec<ContentBlock> {
    for b in new_results {
        if let ContentBlock::ToolResult { tool_use_id, .. } = b {
            existing.insert(tool_use_id.clone(), b.clone());
        }
    }
    let mut r_blocks: Vec<ContentBlock> = Vec::new();
    for (id, _, _) in c_uses {
        if let Some(b) = existing.get(id) {
            r_blocks.push(b.clone());
        }
    }
    r_blocks
}

pub(super) fn pending_after_r(
    c_uses: &[(String, String, serde_json::Value)],
    r_blocks: &[ContentBlock],
) -> Vec<(String, String, serde_json::Value)> {
    let r_ids: HashSet<String> = r_blocks
        .iter()
        .filter_map(|b| match b {
            ContentBlock::ToolResult { tool_use_id, .. } => Some(tool_use_id.clone()),
            _ => None,
        })
        .collect();
    c_uses.iter().filter(|(id, _, _)| !r_ids.contains(id)).cloned().collect()
}

pub(super) async fn persist_r_in_tx(
    tx: &mut SqliteConnection,
    conversation_id: &str,
    c_id: &str,
    existing_r_id: Option<&str>,
    r_blocks: &[ContentBlock],
    run_id: &str,
) -> AppResult<String> {
    match existing_r_id {
        Some(r_id) => {
            // Replace the R node's blocks. The parent is the source C row
            // (committed), so tool_result pairing FKs resolve against it.
            sqlx::query!("DELETE FROM content_blocks WHERE message_id = ?", r_id)
                .execute(&mut *tx)
                .await
                .map_err(AppError::DatabaseError)?;
            crate::content::insert_content_blocks(tx, r_id, r_blocks, Some(c_id)).await?;
            Ok(r_id.to_string())
        }
        None => {
            let r_id = uuid::Uuid::new_v4().to_string();
            let r_node = ChainNode {
                id: r_id.clone(),
                role: "tool_result".into(),
                blocks: r_blocks.to_vec(),
                stop_reason: None,
            };
            insert_node(tx, conversation_id, &r_node, Some(c_id), 0, run_id).await?;
            Ok(r_id)
        }
    }
}
