//! Branch-specific operation helpers.
//!
//! Provides utilities for modifying the test conversation state before
//! branching — primarily [`save_user_message_for_branch`], which replaces
//! the user message content so the mock LLM produces spec-driven responses.

use sqlx::SqlitePool;

/// Walk up the parent chain from `target_id` to find the user message,
/// save its original content, then replace it with `${content}`.
///
/// The mock LLM produces deterministic responses based on the user message
/// content. This function temporarily replaces the user message with a
/// label-prefixed version so the mock produces a response matching the
/// expected tree structure.
///
/// Returns `(user_msg_id, original_content)` for restoration after the
/// branch HTTP call completes.
///
/// **Test-only hack — do not use in production code.**
pub async fn save_user_message_for_branch(
    pool: &SqlitePool,
    target_id: &str,
    label: &str,
) -> (String, String) {
    let target_id = uuid::Uuid::parse_str(target_id).expect("target_id is a valid UUID").to_string();
    let new_content = format!("${label}");

    // Walk up the parent chain to find the user message at the branch point.
    let mut current_id = target_id;
    let mut visited = std::collections::HashSet::new();

    loop {
        if !visited.insert(current_id.clone()) {
            panic!("cycle detected while walking parent chain for branch");
        }

        let row = sqlx::query!(
            "SELECT id, role, parent_message_id FROM conversation_messages WHERE id = ?",
            current_id
        )
        .fetch_one(pool)
        .await
        .unwrap_or_else(|_| panic!("message {} not found", current_id));

        let msg_id = row.id.expect("message id is null");

        if row.role == "user" {
            let original = sqlx::query_scalar!(
                "SELECT content FROM conversation_messages WHERE id = ?",
                &msg_id
            )
            .fetch_one(pool)
            .await
            .expect("read original user message content");
            sqlx::query!(
                "UPDATE conversation_messages SET content = ? WHERE id = ?",
                new_content,
                &msg_id,
            )
            .execute(pool)
            .await
            .expect("temporarily replace user message content");
            return (msg_id, original);
        }

        match row.parent_message_id {
            Some(parent_id) => current_id = parent_id,
            None => {
                // Reached root without finding a user message; use root itself.
                let original = sqlx::query_scalar!(
                    "SELECT content FROM conversation_messages WHERE id = ?",
                    &msg_id
                )
                .fetch_one(pool)
                .await
                .expect("read original root message content");
                sqlx::query!(
                    "UPDATE conversation_messages SET content = ? WHERE id = ?",
                    new_content,
                    &msg_id,
                )
                .execute(pool)
                .await
                .expect("temporarily replace root message content");
                return (msg_id, original);
            }
        }
    }
}
