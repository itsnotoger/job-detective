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
    .fetch_optional(pool)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;
    Ok(root_id)
}

/// Walk UP from `msg_id` to the root along `parent_message_id`.
///
/// Returns the path in ROOT→TARGET order (root first, `msg_id` last).
///
/// Cycle guard: visited set — a cycle in the parent chain is data corruption
/// and fails loudly. A missing chain row mid-walk is likewise corruption:
/// the `fetch_one` maps RowNotFound to `DatabaseError` instead of silently
/// stopping the walk.
pub async fn walk_up_to_root(pool: &SqlitePool, msg_id: &str) -> Result<Vec<String>, crate::error::AppError> {
    let mut path = vec![msg_id.to_string()];
    let mut current_id = msg_id.to_string();
    let mut visited = std::collections::HashSet::new();

    loop {
        if !visited.insert(current_id.clone()) {
            return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
                "cycle detected walking parent chain from {msg_id}"
            )));
        }
        let parent_id: Option<String> =
            sqlx::query_scalar!("SELECT parent_message_id FROM conversation_messages WHERE id = ?", current_id)
                .fetch_one(pool)
                .await
                .map_err(crate::error::AppError::DatabaseError)?;

        match parent_id {
            Some(pid) => {
                path.push(pid.clone());
                current_id = pid;
            }
            None => break, // Reached root
        }
    }

    path.reverse();
    Ok(path)
}

/// Walk from root to leaf, following the two-axis model (plan 0050, generalized
/// to branching-point nodes by plan 0102 DD3):
/// - At a **branching-point node** (a U node, or a user-run-member N — a
///   synthetic child of a U with `run_id = 'r_' || <U>.id`) the stored
///   `branch_viewed_child_variant` is the viewed child's variant (1..M) —
///   follow that child.
/// - At a **non-branching-point node** (a run member) the tree is linear:
///   exactly one child (the next run member, or the next turn's U node).
///   Follow it.
///
/// Returns `[(message_id, variant), ...]` for every node on the active path.
/// A branching-point node missing its viewed child, or a non-branching-point
/// node with !=1 child, is an invariant violation — fail loudly, never fall
/// back.
///
/// Cycle guard: visits set.
pub async fn walk_selected_path(
    pool: &SqlitePool,
    conversation_id: &str,
) -> Result<Vec<(String, i64)>, crate::error::AppError> {
    // Find root
    let root_id = find_root(pool, conversation_id)
        .await?
        .ok_or_else(|| crate::error::AppError::InternalError(anyhow::anyhow!("No root message found")))?;

    let mut current_id = root_id;
    let mut visited = std::collections::HashSet::new();
    let mut result = Vec::new();

    loop {
        if !visited.insert(current_id.clone()) {
            return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
                "Cycle detected while walking selected path"
            )));
        }

        // The current node's own variant, role, stored viewed-child variant,
        // parent id, and run_id (plan 0102 DD3: the branch-point discriminator
        // needs the parent id and run_id to test a synthetic run member).
        let row = sqlx::query!(
            "SELECT variant, role, branch_viewed_child_variant, parent_message_id, run_id FROM conversation_messages WHERE id = ?",
            current_id
        )
        .fetch_one(pool)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        result.push((current_id.clone(), row.variant));

        // Children of the current node.
        let child_count: i64 =
            sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE parent_message_id = ?", current_id)
                .fetch_one(pool)
                .await
                .map_err(crate::error::AppError::DatabaseError)?;
        if child_count == 0 {
            break; // Reached a leaf.
        }

        // Is the current node a branching point (plan 0102 DD3)? A U node
        // always is; a synthetic node is one iff it is a user-run-member N
        // (run_id = 'r_' || <parent>.id, parent a U node). Every other node
        // (a run member, a pass-through / truncation notice, a chat-flow
        // run-boundary notice) is linear.
        let is_branch_point = match row.role.as_str() {
            "user" => true,
            "synthetic" => match (&row.run_id, &row.parent_message_id) {
                (Some(rid), Some(pid)) => {
                    let parent_role: String =
                        sqlx::query_scalar!("SELECT role FROM conversation_messages WHERE id = ?", pid)
                            .fetch_one(pool)
                            .await
                            .map_err(crate::error::AppError::DatabaseError)?;
                    parent_role == "user" && rid == &format!("r_{}", pid)
                }
                _ => false,
            },
            _ => false,
        };

        let next_id = if is_branch_point {
            // Branching point (a U node OR a user-run-member N): follow the
            // child whose variant equals the stored viewed child's variant. A
            // missing child is an invariant violation — fail loudly instead of
            // silently jumping to the first child.
            sqlx::query_scalar!(
                "SELECT id FROM conversation_messages WHERE parent_message_id = ? AND variant = ?",
                current_id,
                row.branch_viewed_child_variant
            )
            .fetch_optional(pool)
            .await
            .map_err(crate::error::AppError::DatabaseError)?
            .ok_or_else(|| {
                crate::error::AppError::InternalError(anyhow::anyhow!(
                    "walk_selected_path: branching-point node {} has no child with variant {} in conversation {}",
                    current_id,
                    row.branch_viewed_child_variant,
                    conversation_id
                ))
            })?
        } else {
            // Non-branching-point node (a run member): the run is internally
            // linear, so it has exactly one child. >1 child is corruption —
            // fail loudly rather than silently picking one.
            if child_count > 1 {
                return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
                    "walk_selected_path: non-branching-point node {} has {} children (expected exactly one) in conversation {}",
                    current_id,
                    child_count,
                    conversation_id
                )));
            }
            sqlx::query_scalar!("SELECT id FROM conversation_messages WHERE parent_message_id = ? LIMIT 1", current_id)
                .fetch_one(pool)
                .await
                .map_err(crate::error::AppError::DatabaseError)?
        };
        current_id = next_id;
    }

    Ok(result)
}

/// Find the current leaf message by walking from root following `branch_viewed_child_variant`.
///
/// At each branching point, follow the variant the user last declared they're viewing.
/// Default is 1 (first child) when no variant is stored.
///
/// Delegates to [`walk_selected_path`] — the leaf is the path's last node.
/// The "No root message found" error is inherited from the walk. An empty
/// path would be an invariant violation (the walk always yields at least
/// the root, or errors): `InternalError`, never a default.
pub async fn find_current_leaf(pool: &SqlitePool, conversation_id: &str) -> Result<String, crate::error::AppError> {
    let path = walk_selected_path(pool, conversation_id).await?;
    match path.last() {
        Some((id, _)) => Ok(id.clone()),
        None => Err(crate::error::AppError::InternalError(anyhow::anyhow!(
            "find_current_leaf: empty selected path for conversation {conversation_id}"
        ))),
    }
}
