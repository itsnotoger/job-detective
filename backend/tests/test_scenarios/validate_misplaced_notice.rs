//! Validate endpoint (plan 0082, Stage 2): `GET /conversations/{id}/validate`
//! reports a NEW `misplaced_notice` violation — a `role='synthetic'` staleness
//! notice whose PARENT is a `role='assistant'` node (the pre-0081 legacy shape;
//! the current API only ever parents a synthetic under a `user` node).
//!
//! `misplaced_notice` is a WARNING (it renders fine, non-blocking), whereas the
//! three existing kinds (`childless_u` / `truncated_run` / `invariant`) are
//! ERRORS. Every violation now carries a `level` (`"error"` / `"warning"`).
//!
//! Setup:
//!   1. Public API (like a frontend user) builds a minimal conversation:
//!      root_user → root_assistant (v1).
//!   2. A direct DB write (one-off fixture) seeds a legacy synthetic DIRECTLY
//!      UNDER the assistant node. This is the `misplaced_notice`.
//!
//! The legacy synthetic-under-assistant shape is UNREACHABLE through the public
//! write path (the current API only parents a synthetic under a `user` node).
//! The direct DB write is a fixture in the test body, not a public testkit
//! method (mirrors validate_reports_malformed_bvcv.rs). `GET /validate` stays
//! fully public API.
//!
//! The seeded synthetic is a mid-conversation node (a non-leaf child of the
//! assistant), so:
//!   - it is NOT a leaf → no `childless_u` (its parent is the assistant, which
//!     still has this child; the assistant is not a `user` node anyway),
//!   - it is NOT a tool node → no `truncated_run`,
//!   - its variant-0 child under a non-U parent keeps the bvcv map valid → no
//!     `invariant`.
//!     So the seeded row produces EXACTLY ONE violation: `misplaced_notice` with
//!     `level="warning"` and `on_active_path=false`.
//!
//! The Forest Drop below deletes the whole conversation; the seeded row is
//! removed via `ON DELETE CASCADE` on `conversation_id`, so no extra cleanup
//! is needed.

use reqwest::StatusCode;

use crate::testkit::{get_db_pool, validate, Forest, ForestGrow, TreeSpec};

/// `GET /validate` must report a `misplaced_notice` (level="warning",
/// on_active_path=false) for a synthetic node parented under an assistant
/// (the pre-0081 legacy shape).
#[tokio::test]
async fn test_validate_reports_misplaced_notice() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate misplaced notice")
                // Root chat: R ($root_user, keyed U) → A0 ($root_assistant, v1).
                .root_user("What is the plan for this project?")
                .root_assy("Here is the plan: scope, data source, scraper."),
        )
        .await;

    let tree = forest.first_tree();
    let conv_id = forest.first_conv_id();
    let assistant_id = tree.ctx.require_id("$root_assistant");

    // Fixture: seed a legacy synthetic DIRECTLY UNDER the assistant node
    // (pre-0081 shape). role='synthetic', content_type='text', variant 0
    // (non-U child), run_id NULL (not a run member), bvcv 0. One-off direct DB
    // write — unreachable through the public write path. The Forest Drop below
    // deletes the whole conversation, so the row is cascaded away; no extra
    // cleanup is needed.
    let pool = get_db_pool().await;
    let notice_id = "00000000-0000-4000-8000-000000000001";
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, branch_viewed_child_variant) VALUES (?, ?, ?, ?, ?, ?, 0, NULL, 0)",
        notice_id,
        conv_id,
        "synthetic",
        r#"[{"type":"text","text":"[System notice] Application data changed since you last saw it:"}]"#,
        "text",
        assistant_id,
    )
    .execute(&pool)
    .await
    .expect("direct-DB fixture INSERT (legacy synthetic-under-assistant) must succeed");

    let (status, value) = validate(&forest.client, &forest.base_url, &conv_id).await;

    // The diagnostic surface returns 200 (reporting the violations), not 500.
    assert_eq!(
        status,
        StatusCode::OK,
        "GET /conversations/{{id}}/validate must return 200 (report the violations), got {status}: {value}"
    );

    let arr = value["violations"].as_array().expect("violations is an array");

    // The `misplaced_notice` for the seeded synthetic is present, carrying
    // level="warning" and on_active_path=false.
    arr.iter()
        .find(|v| {
            v["type"] == "misplaced_notice"
                && v["node_id"] == notice_id
                && v["level"] == "warning"
                && v["on_active_path"] == false
        })
        .unwrap_or_else(|| {
            panic!("no misplaced_notice (level=warning, on_active_path=false) for {notice_id} in {value}")
        });

    // Exactly one violation: the synthetic is not a leaf (child of the
    // assistant -> no childless_u), not a tool node (no truncated_run), and the
    // bvcv stays valid (a variant-0 child of a non-U parent is tolerated).
    assert_eq!(arr.len(), 1, "expected exactly one violation, got: {value}");
}
