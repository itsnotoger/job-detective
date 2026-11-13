//! Canonical content-block model: a conversation message's `content` column is
//! ALWAYS a JSON array of these blocks.

use crate::error::AppError;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text {
        text: String,
    },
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
        /// Whether this tool result is a failure (the raw error text lives in
        /// `content`). `#[serde(default)]` is a documented PERSISTENCE default,
        /// not a fallback: a row written before this field existed is by
        /// definition a success — execution failures aborted the run with zero
        /// rows — so `false` is the historically exact value for old rows, not
        /// a guess.
        #[serde(default)]
        is_error: bool,
    },
}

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

pub fn encode_content(blocks: &[ContentBlock]) -> Result<String, AppError> {
    serde_json::to_string(blocks)
        .map_err(|e| AppError::InternalError(anyhow::anyhow!("failed to serialize content blocks: {e}")))
}

/// The single owner of the `[System notice]` preamble — every
/// notice-creation site calls this. `body` must NOT already carry the
/// preamble.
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
            content: "row count: 1".to_string(),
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
