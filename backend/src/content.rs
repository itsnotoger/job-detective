//! Canonical content-block model (plan 0041 keystone).
//!
//! A conversation message's `content` column is ALWAYS a JSON array of
//! content blocks. The `content_type` column is a denormalized discriminator
//! naming the node's kind; it is validated in code, never by a CHECK
//! constraint.
//!
//! Block kinds mirror the provider wire formats:
//! - `text`        → a text run
//! - `reasoning`   → a model's reasoning trace (plan 0052; `signature` is
//!   `None` on the OpenAI path — no provider signature)
//! - `tool_use`    → an assistant's tool call (Phase 2)
//! - `tool_result` → a user's tool result (Phase 2)
//!
//! `ContentBlock` serializes with an internal `type` tag in snake_case, so the
//! variants round-trip to exactly `{"type":"text",...}`,
//! `{"type":"reasoning",...}`, `{"type":"tool_use",...}`, and
//! `{"type":"tool_result",...}`.

use crate::error::AppError;
use serde::{Deserialize, Serialize};

/// A single content block within a message's canonical content array.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text {
        text: String,
    },
    /// A model's reasoning trace (plan 0052). `signature` carries a
    /// provider-issued signature when the provider has one (Anthropic's
    /// `thinking` blocks); `None` on the OpenAI/LM Studio path, which emits a
    /// plain `reasoning_content` string.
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
        content: String,
        /// Whether this tool result is a failure (plan 0069). A failed
        /// execution's raw error `Display` text lives in `content`; the flag
        /// tells the wire transforms (and the frontend) to treat the block as
        /// an error. `#[serde(default)]` is a documented PERSISTENCE default,
        /// not a fallback (dev policy): any `tool_result` row written before
        /// this feature is by definition a success — execution failures
        /// aborted the run with zero rows (divergence E). So `false` is the
        /// historically exact value for old rows, not a guess. Every NEW
        /// encoding always emits the field (serde serializes all fields). No
        /// DB migration: content is a JSON payload, backward-compatible at
        /// decode; the provisioner-migration policy applies to schema, not
        /// payload semantics.
        #[serde(default)]
        is_error: bool,
    },
}

/// Decode a canonical content-block array (the `content` column) into blocks.
///
/// Strict: a value that is not valid JSON, not a JSON array, or that contains
/// an unparseable / unknown block is a clear `AppError` naming the offending
/// content — never a silent default.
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

/// Encode a slice of content blocks into the canonical `content` column string.
///
/// Serialization of `ContentBlock` is total in practice (all fields are
/// serializable), but the error is surfaced rather than assumed away.
pub fn encode_content(blocks: &[ContentBlock]) -> Result<String, AppError> {
    serde_json::to_string(blocks)
        .map_err(|e| AppError::InternalError(anyhow::anyhow!("failed to serialize content blocks: {e}")))
}

/// (plan 0089 D7) The single owner of the `[System notice]` preamble for every
/// synthetic-role notice — the 0043 staleness notice (staleness.rs) and the
/// 0089 D1 insight kind notice (llm/messages.rs, chat.rs). CLAUDE.md: synthetic
/// messages "should be extremely concise and start with `[System notice]`".
/// Every notice-creation site calls this so the preamble (and any future
/// suffix convention) lives in exactly one place instead of being hand-typed
/// at each site — manual prefixing is exactly what produced the divergent
/// notice behaviors that D7 fixes. `body` must NOT already carry the preamble.
pub fn system_notice(body: &str) -> String {
    format!("[System notice] {body}")
}

/// (plan 0099 D13) The truncation-continuation notice body: the concise
/// instruction injected (via [`system_notice`]) as a synthetic-role run-member
/// when an assistant turn is truncated by the token limit (`stop_reason =
/// max_tokens`), telling the model to continue exactly where it left off.
/// Defined here — the owner of the `[System notice]` convention — so the auto-
/// continue logic (handlers/tool_loop.rs) and the deterministic mock
/// (llm/mock.rs `[MOCK_TRUNC]` seam) agree on the EXACT body the mock counts
/// to decide whether to truncate again or complete.
pub const TRUNCATION_NOTICE_BODY: &str =
    "Your previous response was truncated by the token limit. Do not apologize for it, and act as if the break never happened — continue exactly where you left off";

/// The plain-text view of a block array: the concatenation of every `Text`
/// block's text (tool blocks carry no display text). Used at the API boundary
/// (where the frontend still consumes plain text) and as the convenience text
/// of an LLM turn.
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The block tags must round-trip to exactly `text` / `tool_use` /
    /// `tool_result` (the provider wire names) and decode back to the same
    /// value. This is the load-bearing contract of the canonical model.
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
            content: "row count: 1".to_string(),
            is_error: false,
        };
        assert_eq!(
            serde_json::to_string(&tool_result).unwrap(),
            r#"{"type":"tool_result","tool_use_id":"tu_1","content":"row count: 1","is_error":false}"#
        );
        // `is_error` decodes to `false` when absent (the documented persistence
        // default — pre-feature rows are by definition successes).
        assert_eq!(
            serde_json::from_str::<ContentBlock>(
                r#"{"type":"tool_result","tool_use_id":"tu_1","content":"row count: 1"}"#
            )
            .unwrap(),
            tool_result
        );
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
        // plain_text concatenates only the Text blocks.
        assert_eq!(plain_text(&blocks), "ab");
    }

    #[test]
    fn decode_content_rejects_non_array_and_bad_blocks() {
        // Not valid JSON.
        assert!(decode_content("just a string").is_err());
        // Valid JSON but not an array.
        assert!(decode_content(r#"{"type":"text","text":"x"}"#).is_err());
        // Array with an unknown block type.
        assert!(decode_content(r#"[{"type":"mystery","x":1}]"#).is_err());
        // Array with a text block missing its `text` field.
        assert!(decode_content(r#"[{"type":"text"}]"#).is_err());
    }
}
