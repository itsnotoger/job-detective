//! Validate endpoint (plan 0051, inc 3a; rescope plan 0055; generalized by
//! plan 0099 D9) — a resumable leaf is legal, and deleting it through the
//! PUBLIC messages route keeps the conversation clean. Driven with raw PUBLIC
//! HTTP exactly as a frontend user would:
//!   1. validate → the childless-U state is CLEAN (`violations == []`) — a
//!      childless `U` is a legal resumable leaf under D9 (the old `childless_u`
//!      violation is gone). There is no corruption to remediate.
//!   2. delete that childless leaf U via the PUBLIC messages route
//!      (`DELETE /conversations/{id}/messages/{node_id}`), threading the dense
//!      UUID-keyed bvcv (translated from the tracked label-keyed map) —
//!      exactly what the frontend does. The target is the current leaf (the
//!      view retracted to it when its run was deleted), so it is visible — no
//!      navigation needed. Deleting the leaf U retracts the view to
//!      $root_assistant, which becomes the current leaf (a terminal `A` — legal).
//!   3. re-validate → the conversation is still clean (`violations == []`).
//!
//! Setup (public API, like a frontend user): the same childless-U state as
//! `validate_childless_u.rs`. After `grow()`: childless $run_u (a legal
//! resumable leaf), current leaf = $run_u, tracked (label-keyed) bvcv =
//! `{ "$root_user": 1 }`.
//!
//! No testkit shortcut is added: the growth uses the existing `TreeSpec`/
//! `Forest` public surface, and the delete uses the existing raw-HTTP helpers
//! (`validate`/`delete_json_status`) against PUBLIC endpoints a frontend user
//! can reach.

use reqwest::StatusCode;

use crate::testkit::{delete_json_status, validate, ChatOp, DeleteMode, Forest, ForestGrow, TreeSpec};

/// A resumable (childless-U) leaf is legal under D9 (no violation), and
/// deleting it through the public messages route keeps the conversation clean.
#[tokio::test]
async fn validate_delete_resumable_leaf_stays_clean() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate childless U (D9: legal; delete stays clean)")
                // Root chat: one POST that creates R (the root U) and its head-A
                // child A0 (the root run). R now has a child.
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
                // Delete the run (A1) so U1 becomes a CHILDLESS U — a legal
                // resumable leaf under D9. The viewed path retracts to end at
                // the childless $run_u (the resumable state), which is now the
                // current leaf — visible, no navigation needed.
                .delete("$run_a", DeleteMode::Single),
        )
        .await;

    let conv_id = forest.first_conv_id();

    // ── Step 1 — validate: the childless-U state is CLEAN under D9. ───────
    // A childless `U` is a legal resumable leaf (next step = first LLM round),
    // not corruption — the old `childless_u` violation is gone.
    let (status, value) = validate(&forest.client, &forest.base_url, &conv_id).await;
    assert_eq!(status, StatusCode::OK, "step 1: GET /validate must return 200, got {status}: {value}");
    assert_eq!(
        value["violations"].as_array().map(|a| a.len()),
        Some(0),
        "step 1: a childless U is a legal resumable leaf under D9 (zero violations), got: {value}"
    );

    // ── Step 2 — delete the resumable leaf (public messages route). ───────
    // The childless $run_u is the current leaf (the view retracted to it). Its
    // id comes from the tree's label registry (no violation to read it from
    // anymore — the resumable state is legal). The dense UUID-keyed bvcv is
    // built from the tracked label-keyed map (translate each label via the
    // tree's label registry) — exactly what the frontend threads to the
    // messages delete route.
    let node_id = forest.first_tree().ctx.require_id("$run_u");
    let label_to_id = forest.first_tree().ctx.label_to_id.clone();
    let mut dense_bvcv = serde_json::Map::new();
    for (label, variant) in &forest.branch_viewed_child_variant {
        let uuid = label_to_id.get(label).unwrap_or_else(|| {
            panic!(
                "tracked bvcv label '{}' has no registered UUID (known: {:?}) — testkit desync",
                label,
                label_to_id.keys().collect::<Vec<_>>()
            )
        });
        dense_bvcv.insert(uuid.clone(), serde_json::json!(*variant));
    }
    let del_body = serde_json::json!({
        "branch_viewed_child_variant": dense_bvcv,
        "delete_sibling_set": false,
    });
    let (del_status, del_text) = delete_json_status(
        &forest.client,
        &format!("{}/conversations/{}/messages/{}", forest.base_url, conv_id, node_id),
        &del_body,
    )
    .await;
    assert_eq!(
        del_status,
        StatusCode::OK,
        "step 2: deleting the resumable leaf must succeed, got {del_status}: {del_text}"
    );

    // ── Step 3 — re-validate: the conversation is still clean. ────────────
    let (status2, value2) = validate(&forest.client, &forest.base_url, &conv_id).await;
    assert_eq!(status2, StatusCode::OK, "step 3: re-GET /validate must return 200, got {status2}: {value2}");
    assert_eq!(
        value2["violations"].as_array().map(|a| a.len()),
        Some(0),
        "step 3: the conversation must be clean after the delete, got: {value2}"
    );
}
