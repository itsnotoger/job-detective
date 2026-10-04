//! Validate endpoint (plan 0051, inc 3a; rescope plan 0055; generalized by
//! plan 0099 D9): `GET /conversations/{id}/validate` must NOT flag a childless
//! `U` — a `role='user'` node with zero children (its run was deleted) is a
//! LEGAL resumable leaf under D9 (the D4 run-phase machine), not corruption.
//! Its next step is named by the machine (a childless `U` = run never
//! (re-)started → first LLM round) and advanced by the `continue` endpoint.
//! The old `childless_u` violation category is gone.
//!
//! Setup (public API, like a frontend user):
//!   1. `root_user` + `root_assy` → R (root U) → A0 (the root run head).
//!   2. `chat` under A0 → creates a run: U1 ($run_u) → A1 ($run_a).
//!   3. `delete` the run (A1, DeleteMode::Single) → A1 removed, leaving U1 a
//!      CHILDLESS U (0 children). The viewed path retracts to end at $run_u,
//!      so $run_u is the current leaf — a legal resumable state.
//!      Then `GET /conversations/{id}/validate` must return 200 with
//!      `violations == []` (the childless U is legal, not a violation).
//!
//! No testkit shortcut is added: the growth uses the existing `TreeSpec`/
//! `Forest` public surface, and the GET is asserted through the thin
//! `validate()` helper (raw body, no panic on non-2xx) — the same access
//! pattern `empty_conversation_get.rs` uses for its raw GET boundary.

use reqwest::StatusCode;

use crate::testkit::{validate, ChatOp, DeleteMode, Forest, ForestGrow, TreeSpec};

/// A childless `U` (its run was deleted) is a LEGAL resumable leaf under D9 —
/// the validate endpoint reports zero violations for it (the old `childless_u`
/// category is gone).
#[tokio::test]
async fn test_validate_childless_u_is_legal() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate childless U (D9: legal resumable leaf)")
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
                // children. Under D9 this is a legal resumable leaf (next step =
                // first LLM round), not a corruption.
                .delete("$run_a", DeleteMode::Single),
        )
        .await;

    let conv_id = forest.first_conv_id();
    let (status, value) = validate(&forest.client, &forest.base_url, &conv_id).await;

    assert_eq!(status, StatusCode::OK, "GET /conversations/{{id}}/validate must return 200, got {status}: {value}");

    // D9: the childless U is a legal resumable leaf, so the report is CLEAN —
    // zero violations. The old `childless_u` violation no longer exists, and no
    // other corruption is present (the bvcv stays valid, so no `invariant`).
    assert_eq!(
        value["violations"].as_array().map(|a| a.len()),
        Some(0),
        "a childless U is a legal resumable leaf under D9 (zero violations), got: {value}"
    );
}
