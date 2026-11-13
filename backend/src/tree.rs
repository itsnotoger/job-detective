use sqlx::SqlitePool;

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
            None => break,
        }
    }

    path.reverse();
    Ok(path)
}

pub async fn walk_selected_path(
    pool: &SqlitePool,
    conversation_id: &str,
) -> Result<Vec<(String, i64)>, crate::error::AppError> {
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

        let row = sqlx::query!(
            "SELECT variant, role, branch_viewed_child_variant, parent_message_id, run_id FROM conversation_messages WHERE id = ?",
            current_id
        )
        .fetch_one(pool)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

        result.push((current_id.clone(), row.variant));

        let child_count: i64 =
            sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE parent_message_id = ?", current_id)
                .fetch_one(pool)
                .await
                .map_err(crate::error::AppError::DatabaseError)?;
        if child_count == 0 {
            break;
        }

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

pub async fn find_current_leaf(pool: &SqlitePool, conversation_id: &str) -> Result<String, crate::error::AppError> {
    let path = walk_selected_path(pool, conversation_id).await?;
    match path.last() {
        Some((id, _)) => Ok(id.clone()),
        None => Err(crate::error::AppError::InternalError(anyhow::anyhow!(
            "find_current_leaf: empty selected path for conversation {conversation_id}"
        ))),
    }
}
