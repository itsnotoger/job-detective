//! Validate endpoint (plan 0051, inc 3a; rescope plan 0055) — detect → delete
//! → re-validate, driven with raw PUBLIC HTTP exactly as a frontend user would:
//!   1. validate → the childless_u violation is present (`type ==
//!      "childless_u"`, `on_active_path == true`); capture the offending
//!      node's id from the response's `node_id` field (a read-only diagnostic
//!      — the response carries no fix).
//!   2. delete the captured node via the PUBLIC messages route
//!      (`DELETE /conversations/{id}/messages/{node_id}`), threading the dense
//!      UUID-keyed bvcv (translated from the tracked label-keyed map) —
//!      exactly what the frontend does. The target is the current leaf (the
//!      view retracted to it when its run was deleted), so it is visible — no
//!      navigation needed. Deleting the childless leaf U retracts the view to
//!      $root_assistant, which becomes the current leaf.
//!   3. re-validate → the conversation is clean (`violations == []`).
//!
//! Setup (public API, like a frontend user): the same childless-U state as
//! `validate_childless_u.rs`. After `grow()`: childless $run_u, current leaf =
//! $run_u, tracked (label-keyed) bvcv = `{ "$root_user": 1 }`.
//!
//! No testkit shortcut is added: the growth uses the existing `TreeSpec`/
//! `Forest` public surface, and the delete uses the existing raw-HTTP helpers
//! (`validate`/`delete_json_status`) against PUBLIC endpoints a frontend user
//! can reach.

use reqwest::StatusCode;

use crate::testkit::{
    delete_json_status, validate, ChatOp, DeleteMode, Forest, ForestGrow, TreeSpec,
};

/// The detect → delete → re-validate flow: validate reports the childless_u,
/// the offending node is deleted through the public messages route, and the
/// re-validate comes back clean.
#[tokio::test]
async fn validate_delete_then_clean() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate childless U (detect → delete → re-validate)")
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
                // Delete the run (A1) so U1 becomes a CHILDLESS U; the viewed path
                // retracts to end at the childless $run_u (the bug state), which
                // is now the current leaf — visible, no navigation needed.
                .delete("$run_a", DeleteMode::Single),
        )
        .await;

    let conv_id = forest.first_conv_id();

    // ── Step 1 — validate: capture the childless_u violation's node id. ────
    let (status, value) = validate(&forest.client, &forest.base_url, &conv_id).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "step 1: GET /validate must return 200, got {status}: {value}"
    );
    let arr = value["violations"].as_array().expect("violations is an array");
    let violation = arr
        .iter()
        .find(|v| v["type"] == "childless_u" && v["on_active_path"] == true)
        .expect(&format!(
            "step 1: no childless_u violation on the active path in {value}"
        ));
    // The offending node id comes from the read-only diagnostic itself.
    let node_id = violation["node_id"]
        .as_str()
        .expect("the childless_u violation carries a node_id string")
        .to_string();

    // ── Step 2 — delete the offending node (public messages route). ────────
    // The dense UUID-keyed bvcv is built from the tracked label-keyed map
    // (translate each label via the tree's label registry) — exactly what the
    // frontend threads to the messages delete route.
    let label_to_id = forest.first_tree().ctx.label_to_id.clone();
    let mut dense_bvcv = serde_json::Map::new();
    for (label, variant) in &forest.branch_viewed_child_variant {
        let uuid = label_to_id
            .get(label)
            .unwrap_or_else(|| {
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
        &format!(
            "{}/conversations/{}/messages/{}",
            forest.base_url, conv_id, node_id
        ),
        &del_body,
    )
    .await;
    assert_eq!(
        del_status,
        StatusCode::OK,
        "step 2: deleting the offending node must succeed, got {del_status}: {del_text}"
    );

    // ── Step 3 — re-validate: the conversation is clean. ───────────────────
    let (status2, value2) = validate(&forest.client, &forest.base_url, &conv_id).await;
    assert_eq!(
        status2,
        StatusCode::OK,
        "step 3: re-GET /validate must return 200, got {status2}: {value2}"
    );
    assert_eq!(
        value2["violations"].as_array().map(|a| a.len()),
        Some(0),
        "step 3: the conversation must be clean after the delete, got: {value2}"
    );
}
