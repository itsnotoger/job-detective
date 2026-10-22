//! Validate endpoint (plan 0051, inc 3a; rescope plan 0055; generalized by
//! plan 0099 D9) — the old `truncated_run` probe: a run cut off before its
//! final assistant node (its LEAF is a `tool_use` or `tool_result`) is now a
//! LEGAL resumable leaf under D9, NOT a violation. A `C` with a pending
//! non-continuation `tool_use` (interrupted mid-round) and an `R`
//! (interrupted between rounds) are both legal resumable states; their next
//! step is named by the D4 run-phase machine (execute tools → R → next round /
//! next LLM round) and advanced by the `continue` endpoint. The old
//! `truncated_run` violation category is gone.
//!
//! Setup (public API, like a frontend user):
//!   1. A native tool turn is grown via the public DSL:
//!      $root_user (U) -> $root_tool_use_1 (C, run head)
//!      -> $root_tool_result_1 (R)
//!      -> $root_assistant (A, final text)
//!      (the `[MOCK_NATIVE_TOOL]` marker + `query_sql` enabled re-fires the
//!      mock's native branch — the same growth `poc_native_tool_call.rs` uses.)
//!   2. The final A node is deleted via the PUBLIC messages route
//!      (`DELETE /conversations/{id}/messages/{A}`) — a subtree delete that
//!      removes only A. The run is now `U -> C -> R`, with R a LEAF whose
//!      `role = 'tool_result'`: an INTERRUPTED (resumable) RUN under D9. (The
//!      DSL's `.delete()` would route a run member to the runs route and delete
//!      the WHOLE run, so the truncation is driven through the raw public
//!      messages endpoint — the same access pattern the delete_then_clean test
//!      uses for its raw delete.)
//!
//! Then `GET /conversations/{id}/validate` must return 200 with
//! `violations == []` — the interrupted run is a legal resumable state, not a
//! corruption.
//!
//! No testkit shortcut is added: the growth uses the existing `TreeSpec`/
//! `Forest` public surface, the truncation uses the existing raw-HTTP helpers
//! against a public endpoint a frontend user can reach, and the GET is
//! asserted through the thin `validate()` helper.

use reqwest::StatusCode;

use crate::testkit::{delete_json_status, validate, Forest, ForestGrow, TreeSpec};

/// An interrupted run (a leaf `tool_use`/`tool_result` node) is a LEGAL
/// resumable state under D9 — the validate endpoint reports zero violations
/// for it (the old `truncated_run` category is gone).
#[tokio::test]
async fn test_validate_interrupted_run_is_legal() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate interrupted run (D9: legal resumable leaf)")
                // A native tool turn: U -> C (run head) -> R -> A (final text).
                .root_user("Check the weather in Paris. [MOCK_NATIVE_TOOL]")
                .root_assy("ignored — the mock decides")
                .root_tools(["query_sql"]),
        )
        .await;

    let tree = forest.first_tree();
    let conv_id = forest.first_conv_id();

    // The 4-node tool turn is intact before the truncation.
    assert_eq!(tree.message_count(), 4, "the tool turn persists a 4-node chain");
    let r_id = tree.ctx.require_id("$root_tool_result_1");
    let a_id = tree.ctx.require_id("$root_assistant");

    // ── Truncate the run: delete ONLY the final A node. ──────────────────
    // The messages DELETE route removes the target's subtree (single mode:
    // just A, a leaf). C -> R remain; R becomes a leaf `tool_result` — an
    // INTERRUPTED (resumable) run under D9 (next step = next LLM round). The
    // dense UUID-keyed bvcv is built from the tracked label-keyed map (exactly
    // what a frontend user threads to the route).
    let label_to_id = tree.ctx.label_to_id.clone();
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
        &format!("{}/conversations/{}/messages/{}", forest.base_url, conv_id, a_id),
        &del_body,
    )
    .await;
    assert_eq!(
        del_status,
        StatusCode::OK,
        "deleting the final A node (truncating the run) must succeed, got {del_status}: {del_text}"
    );

    // ── validate: the interrupted run is a legal resumable state. ─────────
    let (status, value) = validate(&forest.client, &forest.base_url, &conv_id).await;
    assert_eq!(status, StatusCode::OK, "GET /conversations/{{id}}/validate must return 200, got {status}: {value}");

    let arr = value["violations"].as_array().expect("violations is an array");
    // D9: the interrupted run (R, a leaf tool_result) is a legal resumable
    // state — zero violations. The old `truncated_run` category is gone.
    assert_eq!(arr.len(), 0, "an interrupted run is a legal resumable leaf under D9 (zero violations), got: {value}");
    // In particular the interrupted leaf R must NOT appear as a violation (the
    // pin for this leaf class: an `R` is resumable, next step = next LLM round).
    assert!(
        !arr.iter().any(|v| v["node_id"] == r_id),
        "the interrupted leaf {r_id} must not appear as a violation, got: {value}"
    );
}
