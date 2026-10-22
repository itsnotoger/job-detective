//! Validate endpoint (plan 0082, Stage 2): `GET /conversations/{id}/validate`
//! reports a `misplaced_notice` violation — a `role='synthetic'` staleness
//! notice whose PARENT is a `role='assistant'` node AND `run_id IS NULL` (the
//! pre-0081 legacy shape; the current API only ever parents a synthetic under
//! a `user` node).
//!
//! `misplaced_notice` is a WARNING (it renders fine, non-blocking), whereas the
//! other kinds (`invariant` / `notice_leaf`) are ERRORS. Every violation
//! carries a `level` (`"error"` / `"warning"`).
//!
//! Plan 0112 item 8 reshaped this surface:
//!   (a) COLLAPSE — the wire now emits ONE entry per distinct
//!       `(type, level, on_active_path)` identity, carrying a `count` of how
//!       many raw violations shared it. N legacy misplaced notices under the
//!       same assistant collapse into a SINGLE `misplaced_notice` entry with
//!       `count == N` (the `node_id` holds the first/representative node seen
//!       for that key). Pinned by the first test below.
//!   (b) RULE FIX — run-MEMBER synthetics are EXCLUDED (`run_id IS NULL`):
//!       plan 0099 D13 deliberately persists truncation notices as synthetic
//!       run members (non-NULL `run_id`) under the truncated `A` node, and
//!       those are a legal, expected shape — not a misplacement. Pinned by the
//!       second test below (a run-member synthetic under an assistant produces
//!       NO `misplaced_notice`).
//!
//! Setup:
//!   1. Public API (like a frontend user) builds a minimal conversation:
//!      root_user → root_assistant (v1).
//!   2. A direct DB write (one-off fixture) seeds synthetic(s) DIRECTLY UNDER
//!      the assistant node. This is the `misplaced_notice` shape (when
//!      run_id-NULL) / the truncation-notice shape (when a run member).
//!
//! The legacy synthetic-under-assistant shape is UNREACHABLE through the public
//! write path (the current API only parents a synthetic under a `user` node).
//! The direct DB write is a fixture in the test body, not a public testkit
//! method (mirrors validate_reports_malformed_bvcv.rs). `GET /validate` stays
//! fully public API.
//!
//! Each seeded synthetic is a child of the (non-U) assistant — at distinct
//! sibling variants (0, 1, 2) in the collapse test, variant 0 in the truncation
//! test — so it produces NO `invariant` (the assistant is NOT a branching point,
//! plan 0102 DD3, so its children never enter the persisted bvcv map) and NO
//! `notice_leaf` (that kind requires a `user` parent). Under D9 the resumable
//! leaves (childless `U` / interrupted run) are legal anyway — they are not
//! violations.
//!
//! The Forest Drop below deletes the whole conversation; the seeded rows are
//! removed via `ON DELETE CASCADE` on `conversation_id`, so no extra cleanup
//! is needed.

use reqwest::StatusCode;
use serde_json::json;

use crate::testkit::{get_db_pool, validate, Forest, ForestGrow, TreeSpec};

/// (a) COLLAPSE: N legacy (run_id-NULL) `misplaced_notice` synthetics under the
/// same assistant collapse into a SINGLE `misplaced_notice` entry with
/// `count == N` (level="warning", on_active_path=false). The entry's `node_id`
/// is the first/representative node seen for the key — any of the seeded ids,
/// since the query has no guaranteed order.
#[tokio::test]
async fn test_validate_misplaced_notice_collapses_duplicates() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate misplaced notice (collapsing)")
                // Root chat: R ($root_user, keyed U) → A0 ($root_assistant, v1).
                .root_user("What is the plan for this project?")
                .root_assy("Here is the plan: scope, data source, scraper."),
        )
        .await;

    let tree = forest.first_tree();
    let conv_id = forest.first_conv_id();
    let assistant_id = tree.ctx.require_id("$root_assistant");

    // Fixture: seed THREE legacy (run_id-NULL) synthetics DIRECTLY UNDER the
    // SAME assistant node (pre-0081 shape). role='synthetic', content_type='text',
    // run_id NULL (not a run member), bvcv 0. They are DISTINCT SIBLING VARIANT
    // children (variants 0, 1, 2) of that assistant — the UNIQUE
    // (parent_message_id, variant) constraint (migration 0011) forbids three
    // variant-0 children under one parent, and distinct variants are the
    // faithful legacy shape (multiple staleness notices under one assistant).
    // The assistant is NOT a branching point (plan 0102 DD3), so its children
    // never enter the persisted bvcv map — no `invariant` at any variant. One-off
    // direct DB writes — unreachable through the public write path. The Forest
    // Drop below deletes the whole conversation, so the rows are cascaded away;
    // no extra cleanup is needed.
    let pool = get_db_pool().await;
    let notice_ids = [
        "00000000-0000-4000-8000-000000000001",
        "00000000-0000-4000-8000-000000000002",
        "00000000-0000-4000-8000-000000000003",
    ];
    // enumerate() hands out the sibling variant (0, 1, 2) alongside each id.
    for (variant, notice_id) in notice_ids.iter().enumerate() {
        let variant = variant as i64;
        sqlx::query!(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason) VALUES (?, ?, ?, ?, ?, ?, ?, NULL, 0, NULL)",
            notice_id,
            conv_id,
            "synthetic",
            r#"[{"type":"text","text":"[System notice] Application data changed since you last saw it:"}]"#,
            "text",
            assistant_id,
            variant,
        )
        .execute(&pool)
        .await
        .expect("direct-DB fixture INSERT (legacy synthetic-under-assistant) must succeed");
    }

    let (status, value) = validate(&forest.client, &forest.base_url, &conv_id).await;

    // The diagnostic surface returns 200 (reporting the violations), not 500.
    assert_eq!(
        status,
        StatusCode::OK,
        "GET /conversations/{{id}}/validate must return 200 (report the violations), got {status}: {value}"
    );

    let arr = value["violations"].as_array().expect("violations is an array");

    // The three legacy synthetics collapse into EXACTLY ONE `misplaced_notice`
    // entry (one per distinct (type, level, on_active_path) identity), carrying
    // count == 3, level="warning", on_active_path=false.
    let misplaced: Vec<&serde_json::Value> = arr.iter().filter(|v| v["type"] == "misplaced_notice").collect();
    assert_eq!(misplaced.len(), 1, "the three identical misplaced notices collapse into ONE entry, got: {value}");
    let entry = misplaced[0];
    assert_eq!(entry["level"], json!("warning"), "misplaced_notice is a WARNING: {entry}");
    assert_eq!(entry["on_active_path"], json!(false), "misplaced_notice is never on the active path: {entry}");
    assert_eq!(entry["count"], json!(3), "the collapsed entry carries count == 3: {entry}");
    // node_id is the first/representative node seen for the key — the query has
    // no guaranteed order, so it must be one of the three seeded ids (the
    // frontend snippet is derived from this node's text).
    let node_id = entry["node_id"].as_str().expect("the collapsed entry carries a node_id");
    assert!(notice_ids.contains(&node_id), "the collapsed node_id {node_id} must be one of the seeded legacy notices");

    // Exactly one violation in total: the synthetic(s) are children of the
    // (non-U) assistant (no `notice_leaf`, which needs a user parent) and keep
    // the bvcv valid (a variant-0 child of a non-U parent is tolerated, so no
    // `invariant`).
    assert_eq!(arr.len(), 1, "expected exactly one (collapsed) violation, got: {value}");
}

/// (b) RULE FIX: a synthetic RUN-MEMBER (non-NULL `run_id`) parented under an
/// assistant node — the plan 0099 D13 truncation-notice shape — must NOT
/// produce a `misplaced_notice`. This is the regression the rule fix targets:
/// the old rule matched ANY synthetic under an assistant, so a conversation
/// with N truncations barked the same warning N times. The fix excludes
/// run-member synthetics via `AND run_id IS NULL`.
#[tokio::test]
async fn test_validate_truncation_notice_run_member_not_misplaced() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate truncation notice (run member, not misplaced)")
                // Root chat: R ($root_user, keyed U) → A0 ($root_assistant, v1).
                .root_user("What is the plan for this project?")
                .root_assy("Here is the plan: scope, data source, scraper."),
        )
        .await;

    let tree = forest.first_tree();
    let conv_id = forest.first_conv_id();
    let assistant_id = tree.ctx.require_id("$root_assistant");

    // Fixture: seed a truncation notice EXACTLY as plan 0099 D13 persists it —
    // a synthetic RUN MEMBER (the same `run_id` as the truncated A node, which
    // is `r_{assistant_id}`) hanging under the truncated A node at variant 0.
    // role='synthetic', content_type='text', variant 0, run_id NON-NULL (a run
    // member), bvcv 0, stop_reason NULL. One-off direct DB write — the
    // truncation path is driven by the token limit (not reproducible on demand
    // through the public write path), so the fixture seeds the persisted shape
    // directly. The Forest Drop below deletes the whole conversation, so the
    // row is cascaded away; no extra cleanup is needed.
    let pool = get_db_pool().await;
    let notice_id = "00000000-0000-4000-8000-000000000004";
    let run_id = format!("r_{assistant_id}");
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason) VALUES (?, ?, ?, ?, ?, ?, 0, ?, 0, NULL)",
        notice_id,
        conv_id,
        "synthetic",
        r#"[{"type":"text","text":"[System notice] Your previous response was truncated by the token limit. Do not apologize for it, and act as if the break never happened — continue exactly where you left off"}]"#,
        "text",
        assistant_id,
        run_id,
    )
    .execute(&pool)
    .await
    .expect("direct-DB fixture INSERT (truncation-notice run member) must succeed");

    let (status, value) = validate(&forest.client, &forest.base_url, &conv_id).await;

    // The diagnostic surface returns 200 (reporting the violations), not 500.
    assert_eq!(
        status,
        StatusCode::OK,
        "GET /conversations/{{id}}/validate must return 200 (report the violations), got {status}: {value}"
    );

    let arr = value["violations"].as_array().expect("violations is an array");

    // The truncation notice is a run member (non-NULL run_id), so the
    // misplaced_notice rule EXCLUDES it. It is also not a notice_leaf (its
    // parent is an assistant, not a user) and keeps the bvcv valid (a variant-0
    // child of a non-U parent is tolerated, so no invariant). ZERO violations.
    assert!(
        !arr.iter().any(|v| v["type"] == "misplaced_notice"),
        "a run-member (truncation) synthetic under an assistant must NOT produce a misplaced_notice, got: {value}"
    );
    assert_eq!(
        arr.len(),
        0,
        "the truncation-notice run member is a legal shape — zero violations expected, got: {value}"
    );
}
