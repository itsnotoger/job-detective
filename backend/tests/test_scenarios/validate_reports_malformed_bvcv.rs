//! Validate endpoint (plan 0071, F2; generalized by plan 0099 D9): `GET
//! /conversations/{id}/validate` is a DIAGNOSTIC surface — its job is to
//! RETURN structural violations, never to 500. A malformed persisted bvcv (a
//! dangling viewed-child variant) is TRUE corruption: it is reported as an
//! `invariant` violation, and the endpoint returns 200 with the report rather
//! than 500-ing.
//!
//! Setup:
//!   1. Public API (like a frontend user) builds a conversation:
//!      root_user → root_assistant (v1) → run_u → run_a, with the run
//!      (run_a) deleted so run_u is a childless U — a LEGAL resumable leaf
//!      under D9 (no violation), co-occurring with the corruption below.
//!   2. A direct DB write (one-off fixture) poisons the ROOT user node's
//!      `branch_viewed_child_variant` with a dangling variant (5 — no child
//!      carries it). This is the malformed persisted bvcv.
//!
//! A persisted malformed bvcv is UNREACHABLE through the public write path —
//! every public edit op validates pre-write and the tree DSL structurally
//! cannot emit such a payload (see malformed_bvcv.rs). The direct DB write is
//! the only way to seed it; it is a fixture in the test body, not a public
//! testkit method. `GET /validate` stays fully public API.
//!
//! Under D9 the childless U (run_u) is a LEGAL resumable leaf — it produces NO
//! violation. So the complete violation set is EXACTLY the single `invariant`
//! (the dangling bvcv, keyed to the root user node, on_active_path=false).

use reqwest::StatusCode;

use crate::testkit::{get_db_pool, validate, ChatOp, DeleteMode, Forest, ForestGrow, TreeSpec};

/// `GET /validate` must return the `invariant` violation for a malformed
/// persisted bvcv (a dangling viewed-child variant) with a 200 (diagnostic),
/// not 500 — and must NOT flag the co-occurring childless U (a legal resumable
/// leaf under D9).
#[tokio::test]
async fn test_validate_reports_malformed_bvcv() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate malformed bvcv (D9: invariant + legal resumable leaf)")
                // Root chat: R ($root_user, keyed U) → A0 ($root_assistant, v1).
                .root_user("What is the plan for this project?")
                .root_assy("Here is the plan: scope the MVP, pick the data source, build the scraper.")
                // Second chat under A0: creates a run — U1 ($run_u) → A1 ($run_a).
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: "Can you elaborate on the first step?",
                    user: "$run_u",
                    assy: "$run_a",
                    tools: Vec::new(),
                })
                // Delete the run (A1) so U1 becomes a CHILDLESS U — a legal
                // resumable leaf under D9 (no violation), co-occurring with the
                // corruption seeded below.
                .delete("$run_a", DeleteMode::Single),
        )
        .await;

    let tree = forest.first_tree();
    let conv_id = forest.first_conv_id();
    let root_user_id = tree.ctx.require_id("$root_user");

    // Fixture: poison the ROOT user node's persisted viewed-child variant with
    // a dangling value (5). Its only child ($root_assistant) is variant 1, so
    // variant 5 dangles. This is the malformed persisted bvcv. One-off direct
    // DB write — unreachable through the public write path (the tree DSL
    // structurally cannot emit it, and the pre-write validator would reject
    // it). The Forest Drop below deletes the whole conversation, so no extra
    // cleanup is needed (this write only mutates an existing row).
    let pool = get_db_pool().await;
    let dangling_variant: i64 = 5;
    sqlx::query!(
        "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ?",
        dangling_variant,
        root_user_id
    )
    .execute(&pool)
    .await
    .expect("direct-DB fixture write (dangling bvcv) must succeed");

    let (status, value) = validate(&forest.client, &forest.base_url, &conv_id).await;

    // The diagnostic surface returns 200 (reporting the violations), NOT a 500.
    assert_eq!(
        status,
        StatusCode::OK,
        "GET /conversations/{{id}}/validate must return 200 (report the violations), got {status}: {value}"
    );

    let arr = value["violations"].as_array().expect("violations is an array");

    // The malformed persisted bvcv (the dangling variant on the root user node)
    // is reported as an `invariant` violation, keyed to that node.
    arr.iter()
        .find(|v| v["type"] == "invariant" && v["node_id"] == root_user_id)
        .unwrap_or_else(|| panic!("no invariant violation for root_user (the dangling bvcv) in {value}"));

    // D9: the co-occurring childless U is a LEGAL resumable leaf (no
    // violation). The complete violation set is EXACTLY the single `invariant`
    // — the childless U is not flagged, and nothing else is.
    assert_eq!(arr.len(), 1, "expected exactly one violation (the invariant), got: {value}");
}
