//! Validate endpoint (plan 0096 I4): `GET /conversations/{id}/validate` must
//! report a `notice_leaf` violation — a `role='synthetic'` run-boundary notice
//! that is a LEAF (its run was deleted) — the 0094/0096 post-delete shape
//! `U0 → N`. `chat` rejects a turn from such a leaf (dca14ad), but the
//! validation endpoint previously did not flag it (it returned `[]`), so this
//! catches validation up with the gate.
//!
//! `notice_leaf` is an ERROR and is PATH-TIED like `childless_u`: it
//! participates in the leaf walk, so `on_active_path` is true when the notice
//! is the current leaf.
//!
//! Setup (public API, like a frontend user — the 0094 shape):
//!   1. insight conversation: `U0 → N → A0` (N = the 0089 kind notice, a
//!      synthetic run-boundary node between the root U and the first run head).
//!   2. `chat` under A0 → a second turn: `U0 → N → A0 → U1 → A1`.
//!   3. `delete` the first run (A0) → the kind notice SURVIVES as the sole
//!      child of U0 and becomes a LEAF: `U0 → N` (N's parent is a U, and N has
//!      no children).
//! Then `GET /conversations/{id}/validate` must return 200 with a `notice_leaf`
//! violation for N: `level == "error"`, `on_active_path == true` (it is the
//! current leaf).
//!
//! Regression: a never-deleted insight conversation (`U0 → N → A0`, N
//! mid-tree, a NON-leaf) must NOT report a `notice_leaf` — the new check
//! targets LEAF synthetics only.
//!
//! No testkit shortcut is added: the growth uses the existing `TreeSpec`/
//! `Forest` public surface, and the GET is asserted through the thin
//! `validate()` helper (raw body, no panic on non-2xx).

use reqwest::StatusCode;

use crate::testkit::{validate, ChatOp, DeleteMode, Forest, ForestGrow, TreeSpec};

/// A `notice_leaf` violation (a synthetic run-boundary notice whose run was
/// deleted, leaving it a leaf) is reported by the validate endpoint on the
/// active path (it is the current leaf). Pre-fix the endpoint returned `[]`
/// for this shape, so this test FAILS before the fix (RED).
#[tokio::test]
async fn test_validate_reports_notice_leaf() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate notice leaf")
                // Insight conversation: U0 → N (the 0089 kind notice) → A0 (the
                // first run head).
                .root_user("hi")
                .root_assy("first take")
                .root_kind("insight")
                // Second turn under A0: U0 → N → A0 → U1 → A1.
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: "second turn",
                    user: "$second_user",
                    assy: "$second_reply",
                    tools: Vec::new(),
                })
                // Delete the first run (A0). The kind notice N is a
                // creation-only run-boundary marker (not a run member), so it
                // SURVIVES and becomes the sole child of U0 — a LEAF: U0 → N.
                .delete("$root_assistant", DeleteMode::Single),
        )
        .await;

    let tree = forest.first_tree();
    let conv_id = forest.first_conv_id();
    let notice_id = tree.ctx.require_id("$root_notice");

    let (status, value) = validate(&forest.client, &forest.base_url, &conv_id).await;

    assert_eq!(
        status,
        StatusCode::OK,
        "GET /conversations/{{id}}/validate must return 200, got {status}: {value}"
    );

    let arr = value["violations"].as_array().expect("violations is an array");

    // The `notice_leaf` for N (the current leaf) is present: level=error,
    // on_active_path=true. Pre-fix the array is empty, so this panics (RED).
    arr.iter()
        .find(|v| {
            v["type"] == "notice_leaf"
                && v["node_id"] == notice_id
                && v["level"] == "error"
                && v["on_active_path"] == true
        })
        .expect(&format!(
            "no notice_leaf violation (level=error, on_active_path=true) for {notice_id} in {value}"
        ));

    // Control (no false positive): the ONLY violation is the notice_leaf — no
    // childless_u (U0 has the notice as its child), no misplaced_notice (N's
    // parent is a U, not an assistant), no invariant (the bvcv stays valid).
    assert_eq!(
        arr.len(),
        1,
        "expected exactly one violation (the notice_leaf), got: {value}"
    );
}

/// Regression: a never-deleted insight conversation (`U0 → N → A0`, the kind
/// notice N mid-tree and a NON-leaf) must NOT report a `notice_leaf` — the new
/// check targets LEAF synthetics only.
#[tokio::test]
async fn test_validate_notice_leaf_ignores_mid_tree() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate notice leaf mid-tree")
                // Insight conversation, never deleted: U0 → N → A0. N is a
                // mid-tree (non-leaf) synthetic run-boundary node.
                .root_user("hi")
                .root_assy("first take")
                .root_kind("insight"),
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

    // The mid-tree synthetic is NOT a leaf, so it must not trip notice_leaf.
    assert!(
        !arr.iter().any(|v| v["type"] == "notice_leaf"),
        "a mid-tree (non-leaf) synthetic must not report notice_leaf, got: {value}"
    );
}
