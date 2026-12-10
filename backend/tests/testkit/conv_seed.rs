use super::conv_guard::ConvGuard;

pub async fn seed_conversation(pool: &sqlx::sqlite::SqlitePool, title: &str) -> (String, ConvGuard) {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(r#"INSERT INTO conversations (id, title, model_id) VALUES (?, ?, 'mock-chat-v1')"#, &id, title)
        .execute(pool)
        .await
        .expect("seed the conversation");
    let mut guard = ConvGuard::new();
    guard.track(&id);
    (id, guard)
}

/// A childless U is unreachable via public ops: every op commits an assistant
/// run, and a mid-run drop's committed leaf is C/R, not a bare U. Seed it directly.
pub async fn seed_childless_u(pool: &sqlx::sqlite::SqlitePool, conv_id: &str, content: &str) -> String {
    let u_id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason)
         VALUES (?, ?, 'user', NULL, 0, NULL, 1, NULL)",
        &u_id,
        &conv_id
    )
    .execute(pool)
    .await
    .expect("seed the childless U");
    seed_content_blocks(pool, &u_id, content).await;
    u_id
}

pub async fn seed_content_blocks(pool: &sqlx::sqlite::SqlitePool, message_id: &str, content: &str) {
    let blocks: Vec<serde_json::Value> = serde_json::from_str(content)
        .unwrap_or_else(|e| panic!("seed content is a JSON block array: {e}; content = {content}"));
    for (position, block) in blocks.iter().enumerate() {
        let content_type =
            block["type"].as_str().unwrap_or_else(|| panic!("seed content block[{position}] carries a type: {block}"));
        let (payload, meta, is_error) = match content_type {
            "text" => (block["text"].to_string(), "{}".to_string(), None),
            "reasoning" => (
                block["text"].to_string(),
                block
                    .get("signature")
                    .filter(|s| !s.is_null())
                    .map(|s| serde_json::json!({ "signature": s }).to_string())
                    .unwrap_or_else(|| "{}".to_string()),
                None,
            ),
            "tool_use" => (
                block["input"].to_string(),
                serde_json::json!({ "id": block["id"], "name": block["name"] }).to_string(),
                None,
            ),
            "tool_result" => (
                block["content"].to_string(),
                serde_json::json!({ "tool_use_id": block["tool_use_id"] }).to_string(),
                block.get("is_error").and_then(|v| v.as_bool()),
            ),
            other => panic!("seed content block[{position}] has unknown type {other:?}"),
        };
        sqlx::query!(
            "INSERT INTO content_blocks (id, message_id, position, content_type, payload, meta, is_error) VALUES (?, ?, ?, ?, ?, ?, ?)",
            uuid::Uuid::new_v4().to_string(),
            message_id,
            position as i32,
            content_type,
            &payload,
            &meta,
            is_error
        )
        .execute(pool)
        .await
        .expect("seed the content block row");
    }
}

pub const MOCK_CONTINUATION_CONTENT: &str = "[{\"type\":\"text\",\"text\":\"[MOCK_CONTINUATION]\"}]";

pub fn mock_stale_content(app_id: &str) -> String {
    format!(r#"[{{"type":"text","text":"{}"}}]"#, super::mock::stale(app_id, Some(2)))
}
