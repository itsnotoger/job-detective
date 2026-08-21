//! Shared tree utilities for conversation message trees.
//!
//! The database stores conversations as a **tree** (parent_message_id creates
//! the hierarchy; variant tracks sibling branches). Navigation state is stored
//! in `branch_viewed_child_variant` on each message — at each branching point,
//! which child variant the user is viewing (default = 1).
//!
//! Core function: [`walk_selected_path`] — walks from root following
//! `branch_viewed_child_variant` at each branching point, returning the
//! active path as [(message_id, variant), ...].

use sqlx::SqlitePool;

/// Find the root message for a conversation.
///
/// Returns the `id` of the message with `parent_message_id IS NULL`,
/// ordered by creation time. Returns `None` if the conversation has no messages.
pub async fn find_root(pool: &SqlitePool, conversation_id: &str) -> Result<Option<String>, crate::error::AppError> {
    let root_id = sqlx::query_scalar!(
        r#"SELECT id FROM conversation_messages
           WHERE conversation_id = ? AND parent_message_id IS NULL
           ORDER BY created_at ASC LIMIT 1"#,
        conversation_id
    )
    .fetch_one(pool)
    .await
    .ok()
    .flatten();
    Ok(root_id)
}

/// Walk from root to leaf following `branch_viewed_child_variant` at each branching point.
///
/// Returns `[(message_id, variant), ...]` for every node on the active path.
/// Default is 1 (first child) when no variant is stored.
///
/// If `override_bvcv` is provided, it is used instead of reading bvcv from the DB.
/// This allows callers to pass a navigation state that differs from what's stored.
///
/// Cycle guard: visits set.
pub async fn walk_selected_path(
    pool: &SqlitePool,
    conversation_id: &str,
    override_bvcv: Option<&std::collections::HashMap<String, i64>>,
) -> Result<Vec<(String, i64)>, crate::error::AppError> {
    // Find root
    let root_id = find_root(pool, conversation_id).await?.ok_or_else(|| {
        crate::error::AppError::InternalError(anyhow::anyhow!("No root message found"))
    })?;

    let mut current_id = root_id;
    let mut visited = std::collections::HashSet::new();
    let mut result = Vec::new();

    loop {
        if !visited.insert(current_id.clone()) {
            return Err(crate::error::AppError::InternalError(
                anyhow::anyhow!("Cycle detected while walking selected path"),
            ));
        }

        // Get variant of current message.
        let variant = sqlx::query_scalar!(
            "SELECT variant FROM conversation_messages WHERE id = ?",
            current_id.clone()
        )
        .fetch_one(pool)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        result.push((current_id.clone(), variant));

        // Get the viewed child variant of the CURRENT node (which child of
        // this node the user is viewing). Use override if provided, else DB.
        // Default = 1 (first child).
        let current_viewed: i64 = if let Some(override_map) = override_bvcv {
            override_map.get(&current_id).copied().unwrap_or(1)
        } else {
            sqlx::query_scalar!(
                "SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?",
                current_id.clone()
            )
            .fetch_one(pool)
            .await
            .map_err(crate::error::AppError::DatabaseError)?
        };

        // Get children of current node to determine if there are any.
        let child = sqlx::query!(
            r#"SELECT id
               FROM conversation_messages
               WHERE parent_message_id = ?
               ORDER BY variant ASC
               LIMIT 1"#,
            current_id
        )
        .fetch_optional(pool)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        match child {
            Some(c) => {
                let child_id = c.id.ok_or_else(|| {
                    crate::error::AppError::InternalError(anyhow::anyhow!("Child message has no id"))
                })?;

                // Follow the viewed child variant of the current node.
                // The user declared which child of this node they are viewing
                // (default 1 = first child); fetch that specific child.
                if current_viewed > 1 {
                    let target = sqlx::query_scalar!(
                        "SELECT id FROM conversation_messages WHERE parent_message_id = ? AND variant = ?",
                        current_id.clone(),
                        current_viewed
                    )
                    .fetch_optional(pool)
                    .await
                    .map_err(crate::error::AppError::DatabaseError)?;

                    if let Some(id) = target {
                        current_id = id.ok_or_else(|| {
                            crate::error::AppError::InternalError(anyhow::anyhow!(
                                "child message row (parent = {}, variant = {}) has NULL id",
                                current_id, current_viewed
                            ))
                        })?;
                    } else {
                        // variant not found — fall back to first child.
                        current_id = child_id;
                    }
                } else {
                    current_id = child_id;
                }
            }
            None => break, // Reached a leaf
        }
    }

    Ok(result)
}

/// Find the current leaf message by walking from root following `branch_viewed_child_variant`.
///
/// At each branching point, follow the variant the user last declared they're viewing.
/// Default is 1 (first child) when no variant is stored.
pub async fn find_current_leaf(
    pool: &SqlitePool,
    conversation_id: &str,
) -> Result<String, crate::error::AppError> {
    // Find root
    let root_id = find_root(pool, conversation_id).await?.ok_or_else(|| {
        crate::error::AppError::InternalError(anyhow::anyhow!("No root message found"))
    })?;

    let mut current_id = root_id;
    let mut visited = std::collections::HashSet::new();

    loop {
        if !visited.insert(current_id.clone()) {
            return Err(crate::error::AppError::InternalError(
                anyhow::anyhow!("Cycle detected while finding current leaf"),
            ));
        }

        // Get the viewed child variant of the CURRENT node.
        let current_viewed: i64 = sqlx::query_scalar!(
            "SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?",
            current_id.clone()
        )
        .fetch_one(pool)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        // Get children of current node to determine if there are any.
        let child = sqlx::query!(
            r#"SELECT id
               FROM conversation_messages
               WHERE parent_message_id = ?
               ORDER BY variant ASC
               LIMIT 1"#,
            current_id
        )
        .fetch_optional(pool)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        match child {
            Some(c) => {
                let child_id = c.id.ok_or_else(|| {
                    crate::error::AppError::InternalError(anyhow::anyhow!("Child message has no id"))
                })?;

                if current_viewed > 1 {
                    let target = sqlx::query_scalar!(
                        "SELECT id FROM conversation_messages WHERE parent_message_id = ? AND variant = ?",
                        current_id.clone(),
                        current_viewed
                    )
                    .fetch_optional(pool)
                    .await
                    .map_err(crate::error::AppError::DatabaseError)?;

                    if let Some(id) = target {
                        current_id = id.ok_or_else(|| {
                            crate::error::AppError::InternalError(anyhow::anyhow!(
                                "child message row (parent = {}, variant = {}) has NULL id",
                                current_id, current_viewed
                            ))
                        })?;
                    } else {
                        current_id = child_id;
                    }
                } else {
                    current_id = child_id;
                }
            }
            None => return Ok(current_id), // Reached a leaf
        }
    }
}
