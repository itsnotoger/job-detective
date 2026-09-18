//! Validate endpoint (plan 0071, F2): `GET /conversations/{id}/validate` is a
//! DIAGNOSTIC surface — its job is to RETURN structural violations, never to
//! 500. When a path-tied violation (childless_u / truncated_run) co-occurs with
//! a malformed persisted bvcv, the handler calls `tree::find_current_leaf` to
//! decide `on_active_path`. That walk follows the persisted bvcv and ERRORS on
//! the malformed entry (a dangling viewed-child variant) — the same defect the
//! endpoint already reports as an `invariant` violation. The `?` on that error
//! propagated a 500 instead of returning the (already-collected) violations.
//!
//! Setup:
//!   1. Public API (like a frontend user) builds a conversation with a
//!      path-tied violation: root_user → root_assistant (v1) → run_u (childless
//!      U, its run was deleted). `run_u` is the `childless_u`.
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
//! The root user node is the FIRST node the walk hits, so the walk trips on
//! the dangling variant before it ever reaches the childless_u. Pre-fix this
//! 500s (the walk error propagates through the `?`). Post-fix it returns 200
//! with BOTH the childless_u (on_active_path=false — the walk couldn't complete)
//! and the invariant (the dangling bvcv, on_active_path=false).
//!
//! The childless_u node (`run_u`) and the dangling node (`root_user`) are
//! DIFFERENT nodes: `run_u` is childless (not keyed, so it cannot carry a
//! dangling bvcv), and `root_user` is the keyed root the walk hits first.

use reqwest::StatusCode;

use crate::testkit::{get_db_pool, validate, ChatOp, DeleteMode, Forest, ForestGrow, TreeSpec};

/// `GET /validate` must return the violations (200), not 500, when a path-tied
/// violation co-occurs with a malformed persisted bvcv (a dangling viewed-child
/// variant) that breaks the current-leaf walk.
#[tokio::test]
async fn test_validate_reports_malformed_bvcv() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate malformed bvcv")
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
                // Delete the run (A1) so U1 becomes a CHILDLESS U → the
                // path-tied `childless_u` violation.
                .delete("$run_a", DeleteMode::Single),
        )
        .await;

    let tree = forest.first_tree();
    let conv_id = forest.first_conv_id();
    let root_user_id = tree.ctx.require_id("$root_user");
    let run_u_id = tree.ctx.require_id("$run_u");

    // Fixture: poison the ROOT user node's persisted viewed-child variant with
    // a dangling value (5). Its only child ($root_assistant) is variant 1, so
    // variant 5 dangles. This is the malformed persisted bvcv the walk trips on.
    // One-off direct DB write — unreachable through the public write path (the
    // tree DSL structurally cannot emit it, and the pre-write validator would
    // reject it). The Forest Drop below deletes the whole conversation, so no
    // extra cleanup is needed (this write only mutates an existing row).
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

    // PRIMARY assertion (trips pre-fix): the diagnostic surface returns 200
    // (reporting the violations), NOT a 500 from the current-leaf walk.
    assert_eq!(
        status,
        StatusCode::OK,
        "GET /conversations/{{id}}/validate must return 200 (report the violations), got {status}: {value}"
    );

    let arr = value["violations"].as_array().expect("violations is an array");

    // The path-tied `childless_u` for run_u is present. on_active_path is false:
    // the walk couldn't complete (the dangling bvcv broke it), so the handler
    // cannot determine the current leaf — it does NOT default on_active_path
    // to true, and it does not 500.
    arr.iter()
        .find(|v| {
            v["type"] == "childless_u"
                && v["node_id"] == run_u_id
                && v["on_active_path"] == false
        })
        .expect(&format!(
            "no childless_u violation for run_u (on_active_path=false) in {value}"
        ));

    // The malformed persisted bvcv (the dangling variant on the root user node)
    // is independently reported as an `invariant` violation, keyed to that node.
    arr.iter()
        .find(|v| v["type"] == "invariant" && v["node_id"] == root_user_id)
        .expect(&format!(
            "no invariant violation for root_user (the dangling bvcv) in {value}"
        ));
}
