//! Validate endpoint (plan 0051, inc 3a) — the full fix-up flow, driven with
//! raw PUBLIC HTTP for the fix-up portion, exactly as a frontend user would:
//!   1. validate → capture the childless_u violation + its `delete_node` fix.
//!   2. apply the fix: DELETE the childless U (the messages route), threading
//!      the dense UUID-keyed bvcv (translated from the tracked label-keyed map).
//!      Deleting the childless leaf U retracts the view to $root_assistant,
//!      which becomes the current leaf.
//!   3. re-validate → the childless_u violation is gone (`violations == []`).
//!   4. the previously-rejected chat under $root_assistant now works (200),
//!      threading the bvcv straight from the DELETE response — exactly what the
//!      frontend does (no hand-merged subset).
//!
//! Setup (public API, like a frontend user): the same childless-U state as
//! `validate_childless_u.rs`. After `grow()`: childless $run_u, current leaf =
//! $run_u, tracked (label-keyed) bvcv = `{ "$root_user": 1 }`.
//!
//! No testkit shortcut is added: the growth uses the existing `TreeSpec`/
//! `Forest` public surface, and the fix-up uses the existing raw-HTTP helpers
//! (`validate`/`delete_json_status`/`post_json`) against PUBLIC endpoints a
//! frontend user can reach.
//!
//! TODAY THIS FAILS: step 1's validate 404s (the route does not exist — the
//! RED state).

use reqwest::StatusCode;

use crate::testkit::{
    delete_json_status, post_json, validate, ChatOp, DeleteMode, Forest, ForestGrow, TreeSpec,
};

/// The full fix-up flow: validate → delete the childless U → re-validate (clean)
/// → chat under the now-valid leaf assistant succeeds.
#[tokio::test]
async fn test_validate_fixup_flow_resolves_childless_u() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate childless U (fix-up flow)")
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
                // retracts to end at the childless $run_u (the bug state).
                .delete("$run_a", DeleteMode::Single),
        )
        .await;

    let conv_id = forest.first_conv_id();

    // ── Step 1 — validate & capture the childless_u fix. ──────────────────
    let (status, value) = validate(&forest.client, &forest.base_url, &conv_id).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "step 1: GET /validate must return 200, got {status}: {value}"
    );
    let run_u_id = forest.first_tree().ctx.require_id("$run_u").to_string();
    let arr = value["violations"].as_array().expect("violations is an array");
    arr.iter()
        .find(|v| {
            v["type"] == "childless_u"
                && v["node_id"] == run_u_id
                && v["on_active_path"] == true
                && v["proposed_fix"]["op"] == "delete_node"
                && v["proposed_fix"]["target"] == run_u_id
        })
        .expect(&format!(
            "step 1: no childless_u violation for $run_u (delete_node fix) in {value}"
        ));

    // ── Step 2 — apply the proposed fix: DELETE the childless leaf U. ──────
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
        &format!("{}/conversations/{}/messages/{}", forest.base_url, conv_id, run_u_id),
        &del_body,
    )
    .await;
    assert_eq!(
        del_status,
        StatusCode::OK,
        "step 2: deleting the childless U must succeed, got {del_status}: {del_text}"
    );
    let del_value: serde_json::Value =
        serde_json::from_str(&del_text).expect("delete response body is valid JSON");

    // ── Step 3 — re-validate: the childless U is gone. ─────────────────────
    let (status2, value2) = validate(&forest.client, &forest.base_url, &conv_id).await;
    assert_eq!(
        status2,
        StatusCode::OK,
        "step 3: re-GET /validate must return 200, got {status2}: {value2}"
    );
    assert_eq!(
        value2["violations"].as_array().map(|a| a.len()),
        Some(0),
        "step 3: the childless_u violation must be gone after the fix, got: {value2}"
    );

    // ── Step 4 — the previously-rejected chat now works. ───────────────────
    // The current leaf is now $root_assistant (a leaf assistant = a valid
    // generation point). The chat endpoint is POST {base_url}/ (ROOT) with
    // `conversation_id` in the body — NOT /conversations/:id. Its bvcv is
    // threaded straight from the DELETE response (exactly what the frontend
    // does — no hand-merged subset).
    let root_assistant_id = forest
        .first_tree()
        .ctx
        .require_id("$root_assistant")
        .to_string();
    let chat_bvcv = del_value["branch_viewed_child_variant"].clone();
    let chat_body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "Any other details?",
        "model_id": "test-model",
        "parent_id": root_assistant_id,
        "tools": [],
        "branch_viewed_child_variant": chat_bvcv,
    });
    // `post_json` returns the parsed body on success (the chat endpoint returns
    // 200) and panics on any non-2xx — so reaching this line (without a panic)
    // asserts the previously-rejected chat now returned 200.
    let _chat_resp: serde_json::Value =
        post_json(&forest.client, &format!("{}/", forest.base_url), &chat_body).await;
}
