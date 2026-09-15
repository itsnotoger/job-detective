//! Validate endpoint (plan 0051, inc 3a): a CLEAN conversation — every U has a
//! child and there is no truncated run — must return `violations == []` (NOT an
//! error). This is the positive control: the endpoint must exist (200) and
//! report zero violations for a healthy tree.
//!
//! Setup (public API, like a frontend user):
//!   1. `root_user` + `root_assy` → R (root U) → A0 (the root run head).
//!   2. `chat` under A0 → creates a run: U2 ($u2) → A2 ($a2).
//! Every U (R, $u2) has a child, and no run is truncated — a clean tree.
//!
//! No testkit shortcut is added: the growth uses the existing `TreeSpec`/
//! `Forest` public surface, and the GET is asserted through the thin
//! `validate()` helper (raw body, no panic on non-2xx).
//!
//! TODAY THIS FAILS: the route does not exist — it 404s (the RED state).

use reqwest::StatusCode;

use crate::testkit::{validate, ChatOp, Forest, ForestGrow, TreeSpec};

/// A clean conversation (no childless U, no truncated run) reports zero
/// violations.
#[tokio::test]
async fn test_validate_clean_has_no_violations() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate clean")
                // Root chat: one POST that creates R (the root U) and its head-A
                // child A0 (the root run). R now has a child.
                .root_user("What is the plan for this project?")
                .root_assy("Here is the plan: scope the MVP, pick the data source, build the scraper.")
                // Legitimate follow-up chat under the head A (a leaf assistant):
                // creates a run under A0 — U2 ($u2) → A2 ($a2). Every U now has
                // a child; no run is truncated.
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: "Can you elaborate on the first step?",
                    user: "$u2",
                    assy: "$a2",
                    tools: Vec::new(),
                }),
        )
        .await;

    let conv_id = forest.first_conv_id();
    let (status, value) = validate(&forest.client, &forest.base_url, &conv_id).await;

    assert_eq!(
        status,
        StatusCode::OK,
        "GET /conversations/{{id}}/validate must return 200, got {status}: {value}"
    );
    assert_eq!(
        value["violations"].as_array().map(|a| a.len()),
        Some(0),
        "a clean conversation must report zero violations, got: {value}"
    );
}
