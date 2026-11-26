use sqlx::sqlite::{SqliteConnection, SqlitePool};

use crate::error::AppError;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text {
        text: String,
    },
    /// A model's reasoning trace; `signature` is provider-issued
    /// (Anthropic's `thinking` blocks).
    Reasoning {
        text: String,
        signature: Option<String>,
    },
    ToolUse {
        id: String,
        name: String,
        input: serde_json::Value,
    },
    ToolResult {
        tool_use_id: String,
        /// The tool result's content as a bare JSON value. Tool outputs are
        /// strings in practice, but the wire format (and Anthropic's spec)
        /// allows arbitrary JSON here, so the canonical model carries a Value.
        content: serde_json::Value,
        #[serde(default)]
        is_error: bool,
    },
}

// Retained only for the serde round-trip unit tests below: production reads and
// writes go through `regroup_blocks`/`insert_content_blocks` (per-block rows),
// not this JSON-array form.
#[cfg(test)]
pub fn decode_content(content: &str) -> Result<Vec<ContentBlock>, AppError> {
    let value: serde_json::Value = serde_json::from_str(content).map_err(|e| {
        AppError::InternalError(anyhow::anyhow!(
            "message content is not valid JSON (expected a content-block array): {e}; content = {content}"
        ))
    })?;
    let arr = value.as_array().ok_or_else(|| {
        AppError::InternalError(anyhow::anyhow!(
            "message content is not a JSON array of content blocks; content = {content}"
        ))
    })?;
    let mut blocks = Vec::with_capacity(arr.len());
    for (i, block) in arr.iter().enumerate() {
        let parsed = serde_json::from_value::<ContentBlock>(block.clone()).map_err(|e| {
            AppError::InternalError(anyhow::anyhow!(
                "message content block[{i}] is not a valid content block: {e}; block = {block}"
            ))
        })?;
        blocks.push(parsed);
    }
    Ok(blocks)
}

#[cfg(test)]
pub fn encode_content(blocks: &[ContentBlock]) -> Result<String, AppError> {
    serde_json::to_string(blocks)
        .map_err(|e| AppError::InternalError(anyhow::anyhow!("failed to serialize content blocks: {e}")))
}

pub fn system_notice(body: &str) -> String {
    format!("[System notice] {body}")
}

pub const TRUNCATION_NOTICE_BODY: &str =
    "Your previous response was truncated by the token limit. Do not apologize for it, and act as if the break never happened — continue exactly where you left off";

pub fn plain_text(blocks: &[ContentBlock]) -> String {
    blocks
        .iter()
        .filter_map(|b| match b {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .concat()
}

/// Render a tool_result's `content` value as a display `String`: a JSON string
/// value yields its bare string (the common case — tool outputs are strings);
/// any other JSON value yields its compact JSON form. Used by the mock provider
/// and continuation recording to echo / record tool-result text.
pub fn tool_result_content_string(content: &serde_json::Value) -> String {
    match content {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Fetch a message's `content_blocks` rows (`ORDER BY position`) and regroup
/// them into the canonical `Vec<ContentBlock>` — the exact inverse of the
/// per-block `payload`/`meta`/`is_error` split the migration wrote. Read-only,
/// so it runs on the pool (callers gather committed rows).
pub async fn regroup_blocks(pool: &SqlitePool, message_id: &str) -> Result<Vec<ContentBlock>, AppError> {
    let rows = sqlx::query!(
        "SELECT content_type, payload, meta, is_error FROM content_blocks WHERE message_id = ? ORDER BY position",
        message_id
    )
    .fetch_all(pool)
    .await
    .map_err(AppError::DatabaseError)?;
    let mut blocks = Vec::with_capacity(rows.len());
    for row in &rows {
        let payload: serde_json::Value = serde_json::from_str(&row.payload).map_err(|e| {
            AppError::InternalError(anyhow::anyhow!(
                "content_blocks for message {message_id}: payload is not valid JSON: {e}; payload = {}",
                row.payload
            ))
        })?;
        let meta: serde_json::Value = serde_json::from_str(&row.meta).map_err(|e| {
            AppError::InternalError(anyhow::anyhow!(
                "content_blocks for message {message_id}: meta is not valid JSON: {e}; meta = {}",
                row.meta
            ))
        })?;
        let block = match row.content_type.as_str() {
            "text" => {
                let text = payload.as_str().ok_or_else(|| {
                    AppError::InternalError(anyhow::anyhow!(
                        "content_blocks for message {message_id}: text block payload is not a JSON string: {}",
                        row.payload
                    ))
                })?;
                ContentBlock::Text { text: text.to_string() }
            }
            "reasoning" => {
                let text = payload.as_str().ok_or_else(|| {
                    AppError::InternalError(anyhow::anyhow!(
                        "content_blocks for message {message_id}: reasoning block payload is not a JSON string: {}",
                        row.payload
                    ))
                })?;
                let signature = meta.get("signature").and_then(|v| v.as_str()).map(|s| s.to_string());
                ContentBlock::Reasoning { text: text.to_string(), signature }
            }
            "tool_use" => {
                let id = meta.get("id").and_then(|v| v.as_str()).ok_or_else(|| {
                    AppError::InternalError(anyhow::anyhow!(
                        "content_blocks for message {message_id}: tool_use block meta has no `id`: {}",
                        row.meta
                    ))
                })?;
                let name = meta.get("name").and_then(|v| v.as_str()).ok_or_else(|| {
                    AppError::InternalError(anyhow::anyhow!(
                        "content_blocks for message {message_id}: tool_use block meta has no `name`: {}",
                        row.meta
                    ))
                })?;
                ContentBlock::ToolUse { id: id.to_string(), name: name.to_string(), input: payload }
            }
            "tool_result" => {
                let tool_use_id = meta.get("tool_use_id").and_then(|v| v.as_str()).ok_or_else(|| {
                    AppError::InternalError(anyhow::anyhow!(
                        "content_blocks for message {message_id}: tool_result block meta has no `tool_use_id`: {}",
                        row.meta
                    ))
                })?;
                // A NULL is_error (the 66 legacy tool_result blocks that carried
                // no is_error key) regroups as `false` — matching the
                // `#[serde(default)]` the ContentBlock model already applies.
                let is_error = row.is_error.unwrap_or(false);
                ContentBlock::ToolResult { tool_use_id: tool_use_id.to_string(), content: payload, is_error }
            }
            other => {
                return Err(AppError::InternalError(anyhow::anyhow!(
                    "content_blocks for message {message_id}: unexpected content_type `{other}`"
                )))
            }
        };
        blocks.push(block);
    }
    Ok(blocks)
}

/// Insert one `content_blocks` row per block of `blocks` (positioned by array
/// index, in order) for `message_id`, in the caller's transaction. A tool_result
/// block's `references_tool_use_block_id` is re-pointed at the surrogate id of
/// the matching tool_use block in `parent_id` (the C row the R hangs off);
/// `parent_id` is `None` for messages that carry no tool_result blocks.
pub async fn insert_content_blocks(
    tx: &mut SqliteConnection,
    message_id: &str,
    blocks: &[ContentBlock],
    parent_id: Option<&str>,
) -> Result<(), AppError> {
    for (position, block) in blocks.iter().enumerate() {
        let pos = position as i32;
        let (content_type, payload, meta, is_error) = match block {
            ContentBlock::Text { text } => (
                "text".to_string(),
                serde_json::to_string(text).map_err(|e| {
                    AppError::InternalError(anyhow::anyhow!(
                        "content_blocks for message {message_id}: failed to serialize text payload: {e}"
                    ))
                })?,
                "{}".to_string(),
                None,
            ),
            ContentBlock::Reasoning { text, signature } => (
                "reasoning".to_string(),
                serde_json::to_string(text).map_err(|e| {
                    AppError::InternalError(anyhow::anyhow!(
                        "content_blocks for message {message_id}: failed to serialize reasoning payload: {e}"
                    ))
                })?,
                match signature {
                    Some(s) => serde_json::json!({ "signature": s }).to_string(),
                    None => "{}".to_string(),
                },
                None,
            ),
            ContentBlock::ToolUse { id, name, input } => (
                "tool_use".to_string(),
                input.to_string(),
                serde_json::json!({ "id": id, "name": name }).to_string(),
                None,
            ),
            ContentBlock::ToolResult { tool_use_id, content, is_error } => (
                "tool_result".to_string(),
                content.to_string(),
                serde_json::json!({ "tool_use_id": tool_use_id }).to_string(),
                Some(*is_error),
            ),
        };
        let fk = if let ContentBlock::ToolResult { tool_use_id, .. } = block {
            resolve_tool_use_fk(&mut *tx, parent_id, tool_use_id, message_id).await?
        } else {
            None
        };
        sqlx::query!(
            "INSERT INTO content_blocks (id, message_id, position, content_type, payload, meta, is_error, references_tool_use_block_id) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            uuid::Uuid::new_v4().to_string(),
            message_id,
            pos,
            content_type,
            payload,
            meta,
            is_error,
            fk
        )
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;
    }
    Ok(())
}

/// Resolve the surrogate id of the tool_use block (in the parent C row) whose
/// wire id matches `tool_use_id` — the pairing the migration wrote. `None`
/// when `parent_id` is absent or no block matches (legal: an unmatched result
/// keeps a NULL reference); a loud error when more than one matches (a
/// duplicate would have failed the migration's no-LIMIT UPDATE).
async fn resolve_tool_use_fk(
    exec: &mut SqliteConnection,
    parent_id: Option<&str>,
    tool_use_id: &str,
    message_id: &str,
) -> Result<Option<String>, AppError> {
    let Some(parent_id) = parent_id else {
        return Ok(None);
    };
    let matches = sqlx::query_scalar!(
        "SELECT id FROM content_blocks WHERE content_type = 'tool_use' AND message_id = ? AND json_extract(meta, '$.id') = ?",
        parent_id,
        tool_use_id
    )
    .fetch_all(exec)
    .await
    .map_err(AppError::DatabaseError)?;
    match matches.len() {
        0 => Ok(None),
        1 => Ok(matches.into_iter().next().flatten()),
        n => Err(AppError::InternalError(anyhow::anyhow!(
            "content_blocks pairing for tool_result (message {message_id}, tool_use_id {tool_use_id}): {n} tool_use blocks in C row {parent_id} match — ambiguous (corruption)"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_block_serde_round_trip() {
        let text = ContentBlock::Text { text: "hello world\nline2".to_string() };
        assert_eq!(serde_json::to_string(&text).unwrap(), r#"{"type":"text","text":"hello world\nline2"}"#);
        assert_eq!(
            serde_json::from_str::<ContentBlock>(r#"{"type":"text","text":"hello world\nline2"}"#).unwrap(),
            text
        );

        let reasoning = ContentBlock::Reasoning { text: "step 1 -> step 2".to_string(), signature: None };
        assert_eq!(
            serde_json::to_string(&reasoning).unwrap(),
            r#"{"type":"reasoning","text":"step 1 -> step 2","signature":null}"#
        );
        assert_eq!(
            serde_json::from_str::<ContentBlock>(r#"{"type":"reasoning","text":"step 1 -> step 2","signature":null}"#)
                .unwrap(),
            reasoning
        );

        let tool_use = ContentBlock::ToolUse {
            id: "tu_1".to_string(),
            name: "query_sql".to_string(),
            input: serde_json::json!({"query": "SELECT 1"}),
        };
        assert_eq!(
            serde_json::to_string(&tool_use).unwrap(),
            r#"{"type":"tool_use","id":"tu_1","name":"query_sql","input":{"query":"SELECT 1"}}"#
        );
        assert_eq!(
            serde_json::from_str::<ContentBlock>(
                r#"{"type":"tool_use","id":"tu_1","name":"query_sql","input":{"query":"SELECT 1"}}"#
            )
            .unwrap(),
            tool_use
        );

        let tool_result = ContentBlock::ToolResult {
            tool_use_id: "tu_1".to_string(),
            content: serde_json::Value::String("row count: 1".to_string()),
            is_error: false,
        };
        assert_eq!(
            serde_json::to_string(&tool_result).unwrap(),
            r#"{"type":"tool_result","tool_use_id":"tu_1","content":"row count: 1","is_error":false}"#
        );
        assert_eq!(
            serde_json::from_str::<ContentBlock>(
                r#"{"type":"tool_result","tool_use_id":"tu_1","content":"row count: 1"}"#
            )
            .unwrap(),
            tool_result
        );
    }

    #[test]
    fn tool_result_array_content_round_trip() {
        // A tool_result whose content is a non-string JSON value (the wire
        // format allows arbitrary JSON). encode -> decode must round-trip the
        // exact Value, and the JSON form must keep the value inline (not quoted
        // as a string).
        let blocks = vec![
            ContentBlock::ToolUse {
                id: "tu_a".to_string(),
                name: "query_sql".to_string(),
                input: serde_json::json!({"query": "SELECT 1"}),
            },
            ContentBlock::ToolResult {
                tool_use_id: "tu_a".to_string(),
                content: serde_json::json!({"rows": [1, 2], "ok": true}),
                is_error: false,
            },
        ];
        let encoded = encode_content(&blocks).unwrap();
        let decoded = decode_content(&encoded).unwrap();
        assert_eq!(decoded, blocks);
        assert!(
            encoded.contains(r#""content":{"#),
            "array/object content must serialize inline (as a JSON object, not a quoted string), got: {encoded}"
        );

        // tool_result_content_string renders a non-string value as its compact JSON
        // form (compared as parsed JSON, so key order is not load-bearing).
        let v = serde_json::json!({"rows": [1, 2], "ok": true});
        let rendered = tool_result_content_string(&v);
        assert_eq!(serde_json::from_str::<serde_json::Value>(&rendered).unwrap(), v);
        // ...and a string value as its bare string.
        let s = serde_json::json!("plain text");
        assert_eq!(tool_result_content_string(&s), "plain text");
    }

    #[test]
    fn encode_decode_round_trip_and_plain_text() {
        let blocks = vec![
            ContentBlock::Reasoning { text: "think".to_string(), signature: None },
            ContentBlock::Text { text: "a".to_string() },
            ContentBlock::ToolUse { id: "x".to_string(), name: "n".to_string(), input: serde_json::json!({}) },
            ContentBlock::Text { text: "b".to_string() },
        ];
        let encoded = encode_content(&blocks).unwrap();
        let decoded = decode_content(&encoded).unwrap();
        assert_eq!(decoded, blocks);
        assert_eq!(plain_text(&blocks), "ab");
    }

    #[test]
    fn decode_content_rejects_non_array_and_bad_blocks() {
        assert!(decode_content("just a string").is_err());
        assert!(decode_content(r#"{"type":"text","text":"x"}"#).is_err());
        assert!(decode_content(r#"[{"type":"mystery","x":1}]"#).is_err());
        assert!(decode_content(r#"[{"type":"text"}]"#).is_err());
    }
}
