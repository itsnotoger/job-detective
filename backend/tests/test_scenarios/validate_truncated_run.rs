//! Validate endpoint (plan 0051, inc 3a) — the `truncated_run` probe: a run
//! cut off before its final assistant node (its LEAF is a `tool_use` or
//! `tool_result`) is reported as a `truncated_run` violation with a
//! `delete_run` proposed fix targeting the run's id.
//!
//! Setup (public API, like a frontend user):
//!   1. A native tool turn is grown via the public DSL:
//!        $root_user (U) -> $root_tool_use_1 (C, run head)
//!                        -> $root_tool_result_1 (R)
//!                        -> $root_assistant (A, final text)
//!      (the `[MOCK_NATIVE_TOOL]` marker + `poc_echo` enabled re-fires the
//!      mock's native branch — the same growth `poc_native_tool_call.rs` uses.)
//!   2. The final A node is deleted via the PUBLIC messages route
//!      (`DELETE /conversations/{id}/messages/{A}`) — a subtree delete that
//!      removes only A. The run is now `U -> C -> R`, with R a LEAF whose
//!      `role = 'tool_result'`: a TRUNCATED RUN. (The DSL's `.delete()` would
//!      route a run member to the runs route and delete the WHOLE run, so the
//!      truncation is driven through the raw public messages endpoint — the
//!      same access pattern the fixup-flow test uses for its raw delete.)
//!
//! Then `GET /conversations/{id}/validate` must return 200 with a
//! `truncated_run` violation for R: `on_active_path == true` (R is the
//! current leaf) and a `delete_run` proposed fix targeting the run's id
//! (`"r_" + <run head C id>`).
//!
//! No testkit shortcut is added: the growth uses the existing `TreeSpec`/
//! `Forest` public surface, the truncation uses the existing raw-HTTP helpers
//! against a public endpoint a frontend user can reach, and the GET is
//! asserted through the thin `validate()` helper.

use reqwest::StatusCode;

use crate::testkit::{delete_json_status, validate, Forest, ForestGrow, TreeSpec};

/// A truncated run (a leaf `tool_use`/`tool_result` node) is reported by the
/// validate endpoint with a `delete_run` proposed fix targeting the run's id.
#[tokio::test]
async fn test_validate_reports_truncated_run() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate truncated run")
                // A native tool turn: U -> C (run head) -> R -> A (final text).
                .root_user("Check the weather in Paris. [MOCK_NATIVE_TOOL]")
                .root_assy("ignored — the mock decides")
                .root_tools(["poc_echo"]),
        )
        .await;

    let tree = forest.first_tree();
    let conv_id = forest.first_conv_id();

    // The 4-node tool turn is intact before the truncation.
    assert_eq!(tree.message_count(), 4, "the tool turn persists a 4-node chain");
    let r_id = tree.ctx.require_id("$root_tool_result_1");
    let a_id = tree.ctx.require_id("$root_assistant");
    // The run id is "r_" + the run head's (C node's) id — the namespacing
    // invariant the validate endpoint's `delete_run` fix must target.
    let head_id = tree.ctx.require_id("$root_tool_use_1");
    let run_id = format!("r_{head_id}");

    // ── Truncate the run: delete ONLY the final A node. ──────────────────
    // The messages DELETE route removes the target's subtree (single mode:
    // just A, a leaf). C -> R remain; R becomes a leaf `tool_result` — the
    // truncated run. The dense UUID-keyed bvcv is built from the tracked
    // label-keyed map (exactly what a frontend user threads to the route).
    let label_to_id = tree.ctx.label_to_id.clone();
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
            forest.base_url, conv_id, a_id
        ),
        &del_body,
    )
    .await;
    assert_eq!(
        del_status,
        StatusCode::OK,
        "deleting the final A node (truncating the run) must succeed, got {del_status}: {del_text}"
    );

    // ── validate: the truncated run is reported. ───────────────────────────
    let (status, value) = validate(&forest.client, &forest.base_url, &conv_id).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "GET /conversations/{{id}}/validate must return 200, got {status}: {value}"
    );

    let arr = value["violations"].as_array().expect("violations is an array");
    // There must be a `truncated_run` entry for R (the leaf tool_result): on
    // the active path (it is the current leaf) with a `delete_run` fix
    // targeting the run's id. Fail with the raw body if no such entry exists.
    arr.iter()
        .find(|v| {
            v["type"] == "truncated_run"
                && v["node_id"] == r_id
                && v["on_active_path"] == true
                && v["proposed_fix"]["op"] == "delete_run"
                && v["proposed_fix"]["target"] == run_id
        })
        .expect(&format!(
            "no truncated_run violation for $root_tool_result_1 (delete_run fix targeting {run_id}) in {value}"
        ));
}
