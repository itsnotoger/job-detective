//! Branch-specific operation helpers.
//!
//! Provides utilities for modifying the test conversation state before
//! branching — primarily [`save_user_message_for_branch`], which replaces
//! the user message content so the mock LLM produces spec-driven responses.

use sqlx::SqlitePool;

/// Walk up the parent chain from `target_id` to find the user message,
/// save its original content, then replace it with the declared branch content.
///
/// The mock LLM produces deterministic responses based on the user message
/// content. This function temporarily replaces the user message with the
/// declared content, so the mock's echo carries it.
///
/// Returns `(user_msg_id, original_content)` for restoration after the
/// branch HTTP call completes.
///
/// **Test-only hack — do not use in production code.**
pub async fn save_user_message_for_branch(
    pool: &SqlitePool,
    target_id: &str,
    content: &str,
) -> (String, String) {
    let target_id = uuid::Uuid::parse_str(target_id).expect("target_id is a valid UUID").to_string();
    // The `content` column is now ALWAYS a canonical content-block array
    // (plan 0041 keystone). The testkit can't import the backend's
    // `encode_content` (the backend is a binary crate), so it emits the block
    // array directly. The mock decodes this to the same plain text it echoes.
    let new_content = serde_json::json!([{ "type": "text", "text": content }]).to_string();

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

        let msg_id = row.id;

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
