//! Validate endpoint (plan 0051, inc 3a): `GET /conversations/{id}/validate`
//! must report a `childless_u` structural violation — a `role='user'` node
//! with zero children (its run was deleted) — and propose a `delete_node` fix
//! targeting that node.
//!
//! Setup (public API, like a frontend user):
//!   1. `root_user` + `root_assy` → R (root U) → A0 (the root run head).
//!   2. `chat` under A0 → creates a run: U1 ($run_u) → A1 ($run_a).
//!   3. `delete` the run (A1, DeleteMode::Single) → A1 removed, leaving U1 a
//!      CHILDLESS U (0 children). The viewed path retracts to end at $run_u,
//!      so $run_u is the current leaf.
//! Then `GET /conversations/{id}/validate` must return 200 with a `childless_u`
//! violation for $run_u: `on_active_path == true` (it is the current leaf) and
//! a `delete_node` proposed fix targeting $run_u.
//!
//! No testkit shortcut is added: the growth uses the existing `TreeSpec`/
//! `Forest` public surface, and the GET is asserted through the thin
//! `validate()` helper (raw body, no panic on non-2xx) — the same access
//! pattern `empty_conversation_get.rs` uses for its raw GET boundary.
//!
//! TODAY THIS FAILS: the route does not exist — it 404s (the RED state).

use reqwest::StatusCode;

use crate::testkit::{validate, ChatOp, DeleteMode, Forest, ForestGrow, TreeSpec};

/// A `childless_u` violation (a U whose run was deleted) is reported by the
/// validate endpoint with a `delete_node` proposed fix targeting that U.
#[tokio::test]
async fn test_validate_reports_childless_u() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate childless U")
                // Root chat: one POST that creates R (the root U) and its head-A
                // child A0 (the root run). R now has a child, so it is NOT a leaf.
                .root_user("What is the plan for this project?")
                .root_assy("Here is the plan: scope the MVP, pick the data source, build the scraper.")
                // Legitimate second chat under the head A (a leaf assistant):
                // creates a run under A0 — U1 ($run_u) → A1 ($run_a).
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: "Can you elaborate on the first step?",
                    user: "$run_u",
                    assy: "$run_a",
                    tools: Vec::new(),
                })
                // Delete the run (A1) so U1 becomes a CHILDLESS U: the runs route
                // removes just the run (A1 + its subtree), leaving U1 with 0
                // children. The viewed path retracts to end at $run_u.
                .delete("$run_a", DeleteMode::Single),
        )
        .await;

    let conv_id = forest.first_conv_id();
    let (status, value) = validate(&forest.client, &forest.base_url, &conv_id).await;

    assert_eq!(
        status,
        StatusCode::OK,
        "GET /conversations/{{id}}/validate must return 200, got {status}: {value}"
    );

    let arr = value["violations"].as_array().expect("violations is an array");

    // There must be a `childless_u` entry for $run_u: on the active path (it is
    // the current leaf) with a `delete_node` fix targeting $run_u. Fail with the
    // raw body if no such entry exists.
    let run_u_id = forest.first_tree().ctx.require_id("$run_u");
    arr.iter()
        .find(|v| {
            v["type"] == "childless_u"
                && v["node_id"] == run_u_id
                && v["on_active_path"] == true
                && v["proposed_fix"]["op"] == "delete_node"
                && v["proposed_fix"]["target"] == run_u_id
        })
        .expect(&format!(
            "no childless_u violation for $run_u (on the active path, delete_node fix) in {value}"
        ));

    // Inc 3b control (no false positive): the new `invariant` safety net must
    // NOT fire on this valid tree. The complete violation set is EXACTLY the
    // single childless_u — no `invariant` entry. This guards the new check from
    // firing on a tree that has a childless U (its dropped key keeps a stale
    // bvcv column value) or a U whose only child is the viewed head.
    assert_eq!(
        arr.len(),
        1,
        "expected exactly one violation (the childless_u), got: {value}"
    );
    assert!(
        !arr.iter().any(|v| v["type"] == "invariant"),
        "the invariant safety net must not fire on a valid tree, got: {value}"
    );
}
