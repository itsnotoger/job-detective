//! POST / — the tree↔path sync point: dense bvcv in, dense bvcv out.

use crate::content::{system_notice, ContentBlock};
use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::generation::{streaming_response, GenRelay, GenerationGuard};
use crate::handlers::bvcv::{validate_dense_bvcv, PathCheck};
use crate::handlers::tool_loop::{fetch_relay_row, run_tool_loop, FirstNodePlacement, RunInput, RunOutcome};
use crate::llm::{build_messages, insert_kind_notice, kind_notice, CacheTtl};
use crate::models::{ApiConversationMessage, ChatRequest, ChatResponse, Conversation, GATED_CONVERSATION_KINDS};
use crate::tools::{all_specs, specs_for, ToolSpec};
use crate::tree;
use axum::{extract::State, Json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tracing::debug;

pub(crate) async fn fetch_history(
    state: &Arc<AppState>,
    path: &[String],
) -> Result<Vec<crate::llm::messages::ShapedMessage>, crate::error::AppError> {
    if path.is_empty() {
        return Ok(Vec::new());
    }

    let mut history = Vec::new();
    for msg_id in path {
        let row = sqlx::query!("SELECT role FROM conversation_messages WHERE id = ?", msg_id)
            .fetch_one(&state.db)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;
        let blocks = crate::content::regroup_blocks(&state.db, msg_id).await?;
        history.push(crate::llm::messages::ShapedMessage {
            // The node id becomes the wire message's `source_id` (the cache
            // marker plan's DB→wire correlation).
            id: Some(msg_id.clone()),
            role: row.role,
            blocks,
        });
    }

    Ok(history)
}

async fn is_leaf(state: &AppState, message_id: &str) -> Result<bool, crate::error::AppError> {
    let count: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE parent_message_id = ?", message_id)
            .fetch_one(&state.db)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;
    Ok(count == 0)
}

fn describe_generation_gate_leaf(
    registry: &[crate::tools::ToolBagSpec],
    role: &str,
    blocks: &[ContentBlock],
) -> String {
    match role {
        "user" => "a childless U (the run has not started — start it with `continue`, or delete the run and ask a new question)".to_string(),
        "tool_use" => {
            let specs = all_specs(registry);
            let cont_names: HashSet<&str> =
                specs.iter().filter(|s| s.await_user_input).map(|s| s.name.as_str()).collect();
            let uses: Vec<(String, String)> = blocks
                .iter()
                .filter_map(|b| match b {
                    ContentBlock::ToolUse { id, name, .. } => Some((id.clone(), name.clone())),
                    _ => None,
                })
                .collect();
            let cont_ids: Vec<&str> =
                uses.iter().filter(|(_, n)| cont_names.contains(n.as_str())).map(|(id, _)| id.as_str()).collect();
            let noncont_count = uses.len() - cont_ids.len();
            match (cont_ids.is_empty(), noncont_count) {
                (true, 0) => "a C node with no tool_use (corruption)".to_string(),
                (false, 0) => format!(
                    "a C node at a continuation pause (pending continuation tool_use id(s): {}) — answer it with `continue`",
                    cont_ids.join(", ")
                ),
                (true, _) => format!(
                    "a C node with pending non-continuation tool_use(s) — a run interrupted mid-round (pending tool_use id(s): {}) — execute them with `continue`",
                    uses.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>().join(", ")
                ),
                (false, _) => format!(
                    "a C node with a mixed turn (pending continuation tool_use id(s): {} and non-continuation tool_use id(s): {}) — answer the continuation(s) and execute the rest with `continue`",
                    cont_ids.join(", "),
                    uses.iter().filter(|(_, n)| !cont_names.contains(n.as_str())).map(|(id, _)| id.as_str()).collect::<Vec<_>>().join(", ")
                ),
            }
        }
        "tool_result" => "an R node (a run interrupted between rounds) — advance it to the next LLM round with `continue`".to_string(),
        "synthetic" => "a synthetic run-boundary notice whose run was deleted (the conversation cannot continue from here)".to_string(),
        other => format!("a node with unexpected role '{other}' (a leaf must be U, C, R, or A)"),
    }
}

pub async fn handle_chat(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<ChatRequest>,
) -> AppResult<axum::response::Response> {
    debug!(
        "POST / message_len={} conversation_id={:?} model={:?}",
        payload.message.len(),
        payload.conversation_id,
        payload.model_id
    );

    let conversation_kind = parse_conversation_kind(payload.kind.as_deref())?;

    let (conversation_id, model_id, is_new_conv) = if let Some(id) = payload.conversation_id {
        let row = sqlx::query!("SELECT id, title, model_id FROM conversations WHERE id = ?", id)
            .fetch_optional(&state.db)
            .await
            .map_err(crate::error::AppError::DatabaseError)?
            .ok_or_else(|| crate::error::AppError::ValidationError(format!("conversation not found: {id}")))?;

        let conv = Conversation { id: row.id, title: row.title, model_id: row.model_id };
        let model_id = crate::db::get_conversation_model_id(&state.db, &conv.id).await?;
        (conv.id, model_id, false)
    } else {
        let cid = uuid::Uuid::new_v4().to_string();
        let mid = payload.model_id.clone().ok_or_else(|| {
            crate::error::AppError::ValidationError("model_id is required when creating a new conversation".to_string())
        })?;
        (cid, mid, true)
    };

    let parent_id = if let Some(ref pid) = payload.parent_id {
        Some(pid.clone())
    } else {
        match tree::find_current_leaf(&state.db, &conversation_id).await {
            Ok(leaf) => Some(leaf),
            Err(e) => match tree::find_root(&state.db, &conversation_id).await? {
                None => None,
                Some(root) => {
                    return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
                        "find_current_leaf failed for conversation {conversation_id} (has root {root}): {e}"
                    )));
                }
            },
        }
    };

    if let Some(ref pid) = parent_id {
        if !is_leaf(&state, pid).await? {
            return Err(crate::error::AppError::ValidationError(format!("parent_id {} is not a leaf node", pid)));
        }
    }

    let path = if let Some(ref pid) = parent_id { tree::walk_up_to_root(&state.db, pid).await? } else { Vec::new() };
    let history = fetch_history(&state, &path).await?;

    if let Some(ref pid) = parent_id {
        let last = history.last().ok_or_else(|| {
            crate::error::AppError::InternalError(anyhow::anyhow!(
                "generation gate: history is empty for parent {pid} (path was empty or malformed)"
            ))
        })?;
        if last.role != "assistant" {
            let leaf_state = describe_generation_gate_leaf(&state.tools, &last.role, &last.blocks);
            return Err(crate::error::AppError::ValidationError(format!(
                "parent {pid} is not a valid generation point: chat requires a leaf assistant node as parent, but the leaf is {leaf_state}"
            )));
        }
    }

    validate_dense_bvcv(
        &state,
        &conversation_id,
        &payload.branch_viewed_child_variant,
        match &parent_id {
            Some(p) => PathCheck::TargetViewed(p),
            None => PathCheck::None,
        },
    )
    .await?;

    let notice_blocks: Option<Vec<ContentBlock>> = crate::staleness::compute_notice(&state, &history).await?;

    let kind_notice_blocks: Option<Vec<ContentBlock>> = if is_new_conv {
        kind_notice(&conversation_kind).map(|text| vec![ContentBlock::Text { text: system_notice(text) }])
    } else {
        None
    };

    let resolved_specs: Vec<ToolSpec> = match &payload.tools {
        Some(names) if !names.is_empty() => specs_for(&state.tools, names)?,
        _ => Vec::new(),
    };

    let mut shaped: Vec<crate::llm::messages::ShapedMessage> = if resolved_specs.is_empty() {
        history.iter().filter(|h| !matches!(h.role.as_str(), "tool_use" | "tool_result")).cloned().collect()
    } else {
        history.clone()
    };
    shaped.push(crate::llm::messages::ShapedMessage {
        id: None,
        role: "user".to_string(),
        blocks: vec![ContentBlock::Text { text: payload.message.clone() }],
    });
    if let (Some(nb), Some(_pid)) = (&notice_blocks, &parent_id) {
        shaped.push(crate::llm::messages::ShapedMessage {
            id: None,
            role: "synthetic".to_string(),
            blocks: nb.clone(),
        });
    }

    if is_new_conv {
        insert_kind_notice(&mut shaped, &conversation_kind)?;
    }
    let in_messages = build_messages(&state, &shaped, None).await?;

    // Mint the anchor U id BEFORE the registry insert: the registry keys the
    // generation by its anchor node (the send's anchor U), which rides the
    // /generations poll (anchor_node) for the frontend ellipsis gate.
    let user_msg_id = uuid::Uuid::new_v4().to_string();
    let (gen, rx) = state.generations.insert(&conversation_id, &user_msg_id).map_err(AppError::Conflict)?;
    let relay = GenRelay::new(gen, conversation_id.clone());
    let guard = GenerationGuard::new(state.generations.clone(), conversation_id.clone());

    let generate_reasoning = payload
        .generate_reasoning
        .ok_or_else(|| AppError::ValidationError("generate_reasoning is required".to_string()))?;
    let cache_ttl = CacheTtl::parse(payload.cache_ttl.as_deref())?;
    // Branch points come from the UNFILTERED history: the run-segment end
    // computation (first assistant/tool_use after a U) needs every node role,
    // including the tool nodes the no-tools shaping filters out below.
    let path_roles: Vec<(String, String)> =
        history.iter().filter_map(|h| h.id.as_ref().map(|id| (id.clone(), h.role.clone()))).collect();
    let branch_points = crate::llm::cache::compute_branch_points(&state.db, &path_roles).await?;

    let persisted_notice: Option<Vec<ContentBlock>> = notice_blocks.clone().or(kind_notice_blocks.clone());
    let notice_id: Option<String> = persisted_notice.as_ref().map(|_| uuid::Uuid::new_v4().to_string());
    let head_parent = notice_id.clone().unwrap_or_else(|| user_msg_id.clone());

    let mut branch_viewed_child_variant: HashMap<String, i64> = payload.branch_viewed_child_variant.clone();
    branch_viewed_child_variant.insert(user_msg_id.clone(), 1);
    if kind_notice_blocks.is_some() {
        branch_viewed_child_variant.insert(notice_id.clone().unwrap(), 1);
    }

    let u_content: Vec<ContentBlock> = vec![ContentBlock::Text { text: payload.message.clone() }];

    debug!("POST / streaming conversation_id={}", conversation_id);
    tokio::spawn(async move {
        let _guard = guard;

        let (u_node, notice_node) = match persist_chat_unit0(
            &state,
            &relay,
            &conversation_id,
            &model_id,
            is_new_conv,
            &conversation_kind,
            parent_id.as_deref(),
            &user_msg_id,
            &u_content,
            match (&notice_id, &persisted_notice) {
                (Some(nid), Some(nb)) => Some((nid.as_str(), nb.as_slice())),
                _ => None,
            },
            &branch_viewed_child_variant,
        )
        .await
        {
            Ok(nodes) => nodes,
            Err(e) => {
                relay.send_error(e.to_string());
                return;
            }
        };

        if relay.is_stopped() {
            relay.send_stopped();
            return;
        }

        match run_tool_loop(
            &state,
            &relay,
            RunInput {
                model_id: model_id.clone(),
                messages: in_messages,
                tools: resolved_specs,
                generate_reasoning,
                cache_ttl,
                branch_points,
            },
            &conversation_id,
            FirstNodePlacement::Chat { head_parent },
        )
        .await
        {
            Ok(RunOutcome::Completed(result)) => {
                let selected_path_variants = match tree::walk_selected_path(&state.db, &conversation_id).await {
                    Ok(sp) => sp,
                    Err(e) => {
                        relay.send_error(e.to_string());
                        return;
                    }
                };
                let mut new_messages: Vec<ApiConversationMessage> = Vec::with_capacity(2 + result.nodes.len());
                new_messages.push(u_node.clone());
                if let Some(nn) = &notice_node {
                    new_messages.push(nn.clone());
                }
                new_messages.extend(result.nodes);
                let response = ChatResponse {
                    reply: Some(result.final_text),
                    conversation_id,
                    model_id,
                    user_message_id: u_node.id.clone(),
                    assistant_message_id: result.final_node_id,
                    variant: 1,
                    selected_path_variants,
                    branch_viewed_child_variant,
                    new_messages,
                };
                match serde_json::to_value(&response) {
                    Ok(value) => relay.send_final(value),
                    Err(e) => relay.send_error(format!("failed to serialize the chat completion: {e}")),
                };
            }
            Ok(RunOutcome::Paused { run_id: _, branch_viewed_variant: _, nodes }) => {
                let selected_path_variants = match tree::walk_selected_path(&state.db, &conversation_id).await {
                    Ok(sp) => sp,
                    Err(e) => {
                        relay.send_error(e.to_string());
                        return;
                    }
                };
                let leaf = match nodes.last() {
                    Some(n) => n.clone(),
                    None => {
                        relay.send_error("chat paused with no nodes (invariant violation)".to_string());
                        return;
                    }
                };
                let mut new_messages: Vec<ApiConversationMessage> = Vec::with_capacity(1 + nodes.len());
                new_messages.push(u_node.clone());
                if let Some(nn) = &notice_node {
                    new_messages.push(nn.clone());
                }
                new_messages.extend(nodes);
                let response = ChatResponse {
                    reply: None,
                    conversation_id,
                    model_id,
                    user_message_id: u_node.id.clone(),
                    assistant_message_id: leaf.id,
                    variant: 1,
                    selected_path_variants,
                    branch_viewed_child_variant,
                    new_messages,
                };
                match serde_json::to_value(&response) {
                    Ok(value) => relay.send_final(value),
                    Err(e) => relay.send_error(format!("failed to serialize the chat pause: {e}")),
                };
            }
            Ok(RunOutcome::Stopped) => {
                relay.send_stopped();
            }
            Err(e) => {
                relay.send_error(e.to_string());
            }
        }
    });

    Ok(streaming_response(rx))
}

#[allow(clippy::too_many_arguments)]
async fn persist_chat_unit0(
    state: &Arc<AppState>,
    relay: &GenRelay,
    conversation_id: &str,
    model_id: &str,
    is_new_conv: bool,
    conversation_kind: &str,
    parent_id: Option<&str>,
    u_id: &str,
    u_content: &[ContentBlock],
    notice: Option<(&str, &[ContentBlock])>,
    post_op: &HashMap<String, i64>,
) -> AppResult<(ApiConversationMessage, Option<ApiConversationMessage>)> {
    let mut tx = state.db.begin().await?;

    if is_new_conv {
        // The conversation-creating INSERT sets `updated_at` explicitly: the
        // ADD COLUMN default is a constant placeholder, not `datetime('now')`,
        // so the row's sort timestamp must be written here. `revision` stays
        // at its DEFAULT 0 until the unit-0 commit bumps it.
        sqlx::query!(
            "INSERT INTO conversations (id, title, model_id, kind, updated_at) VALUES (?, ?, ?, ?, datetime('now'))",
            conversation_id,
            "New Chat",
            model_id,
            conversation_kind
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    // Gated-kind conversations are user-runs: stamp the U row with the run's
    // id ('r_' || U.id) so it heads the run, matching its N member. Only new
    // gated-kind conversations are stamped; legacy U rows stay NULL (no backfill).
    let u_run_id: Option<String> = if is_new_conv && GATED_CONVERSATION_KINDS.contains(&conversation_kind) {
        Some(format!("r_{u_id}"))
    } else {
        None
    };
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason) VALUES (?, ?, ?, ?, 0, ?, 1, NULL)",
        u_id,
        conversation_id,
        "user",
        parent_id,
        u_run_id,
    )
    .execute(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;
    crate::content::insert_content_blocks(&mut tx, u_id, u_content, None).await?;

    let notice_id: Option<String> = match notice {
        Some((nid, nb)) => {
            let notice_run_id: Option<String> = if is_new_conv && GATED_CONVERSATION_KINDS.contains(&conversation_kind)
            {
                Some(format!("r_{u_id}"))
            } else {
                None
            };
            // `stop_reason` explicit NULL (a non-assistant row).
            sqlx::query!(
                "INSERT INTO conversation_messages (id, conversation_id, role, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason) VALUES (?, ?, ?, ?, 1, ?, 0, NULL)",
                nid,
                conversation_id,
                "synthetic",
                u_id,
                notice_run_id,
            )
            .execute(&mut *tx)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;
            crate::content::insert_content_blocks(&mut tx, nid, nb, None).await?;
            Some(nid.to_string())
        }
        None => None,
    };

    for (id, variant) in post_op {
        sqlx::query!(
            "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ? AND conversation_id = ?",
            variant,
            id,
            conversation_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
    crate::db::bump_node_revision(&mut tx, u_id).await?;
    if let Some(nid) = &notice_id {
        crate::db::bump_node_revision(&mut tx, nid).await?;
    }
    tx.commit().await.map_err(crate::error::AppError::DatabaseError)?;

    let u_node = fetch_relay_row(state, u_id).await?;
    let notice_node = match notice_id {
        Some(nid) => Some(fetch_relay_row(state, &nid).await?),
        None => None,
    };
    relay.send_message(&u_node);
    if let Some(nn) = &notice_node {
        relay.send_message(nn);
    }
    Ok((u_node, notice_node))
}

fn parse_conversation_kind(kind: Option<&str>) -> Result<String, crate::error::AppError> {
    match kind {
        None => Ok("chat".to_string()),
        Some(k) if crate::models::CONVERSATION_KINDS.contains(&k) => Ok(k.to_string()),
        Some(other) => {
            let accepted =
                crate::models::CONVERSATION_KINDS.iter().map(|k| format!("'{k}'")).collect::<Vec<_>>().join(", ");
            Err(crate::error::AppError::ValidationError(format!("kind must be one of {accepted} (got '{other}')")))
        }
    }
}
