//! Plan 0089 D1: the ephemeral insight kind notice.
//!
//! An insight conversation (`conversations.kind == 'insight'`) gets a
//! synthetic notice message spliced into the outgoing model request right
//! after the FIRST user message — computed at request assembly (shaped
//! level), never persisted to the DB tree. The standard system prompt is
//! unchanged for every kind.
//!
//! The `[MOCK_SHAPE]` marker (see backend/src/llm/mock.rs) makes the input's
//! per-message role:kind sequence observable, so the exact transcript the LLM
//! receives is pinned to the byte:
//!   - an insight conversation echoes `shape: S:t U:t N:t` — the System
//!     prompt, the root user message, and the kind notice (N = Synthetic)
//!     spliced after the first user message
//!   - a regular chat conversation echoes `shape: S:t U:t` — no N entry
//!
//! The kind is set on the conversation the spec creates (the testkit's
//! `root_kind` seam sets it on the pre-created conversation row — the row
//! the frontend's conversation-creating request would create server-side);
//! the root message is still created through the public chat POST.

use crate::testkit::{Forest, ForestAssert, ForestGrow, TreeSpec};

/// Insight conversation: the mock-captured request carries the kind notice as
/// a DISTINCT message (N = Synthetic) right after the first user message —
/// `shape: S:t U:t N:t`. A missing notice (no N entry) or a misplaced one
/// (N before U, or after a later turn) would change the byte sequence.
#[tokio::test]
async fn test_insight_kind_notice_after_first_user_message() {
    let forest = Forest::fresh().await;

    let forest = forest
        .grow(
            TreeSpec::new("Insight Kind Notice")
                .root_user("hi [MOCK_SHAPE]")
                .root_assy("mock llm response for user message: hi")
                .root_kind("insight"),
        )
        .await;

    forest.assert_reply_eq("$root_assistant", "shape: S:t U:t N:t");
}

/// Regular chat conversation: no kind notice anywhere — the model input is
/// exactly `shape: S:t U:t`. Any N entry would be a defect (the notice is
/// insight-only, and the system prompt itself is unchanged for every kind).
#[tokio::test]
async fn test_chat_conversation_has_no_kind_notice() {
    let forest = Forest::fresh().await;

    let forest = forest
        .grow(
            TreeSpec::new("Chat Kind Notice Absent")
                .root_user("hi [MOCK_SHAPE]")
                .root_assy("mock llm response for user message: hi"),
        )
        .await;

    forest.assert_reply_eq("$root_assistant", "shape: S:t U:t");
}
