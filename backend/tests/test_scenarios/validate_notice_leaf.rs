//! Validate endpoint (plan 0096 I4): `GET /conversations/{id}/validate` flags a
//! `notice_leaf` — a LEAF synthetic run-boundary notice whose run was deleted
//! (a genuine dead end: `chat` rejects a turn from it, dca14ad). `notice_leaf`
//! is an ERROR and the only PATH-TIED kind (it participates in the leaf walk,
//! so `on_active_path` is true when the notice is the current leaf).
//!
//! Plan 0102 DD1 (the user turn as a first-class run) SUPERSEDED the original
//! premise of this file: the paused `[U, N]` (the insight kind notice N,
//! `run_id = 'r_' || U.id`, left childless under its U after its assistant run
//! was deleted) is now a LEGAL continuable state (the /continue form-B accepts
//! it), so validate must NOT flag it — pinned in
//! `test_scenarios/validate_paused_user_run.rs`. The genuine run_id-NULL dead
//! end (the chat-flow staleness notice left childless under its U after its run
//! was deleted) is pinned in `app_refetch/validate_staleness_leaf.rs`. The only
//! test that survives in this file is the mid-tree (non-leaf) regression below.
//!
//! No testkit shortcut is added: the growth uses the existing `TreeSpec`/
//! `Forest` public surface, and the GET is asserted through the thin
//! `validate()` helper (raw body, no panic on non-2xx).

use reqwest::StatusCode;

use crate::testkit::{validate, Forest, ForestGrow, TreeSpec};

/// Regression: a never-deleted insight conversation (`U0 → N → A0`, the kind
/// notice N mid-tree and a NON-leaf) must NOT report a `notice_leaf` — the check
/// targets LEAF synthetics only. Under DD1 the kind notice is a first-class
/// user-run member, but as a mid-tree non-leaf it is excluded by the childless
/// clause (not the user-run exclusion), so this regression stays valid.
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

    assert_eq!(status, StatusCode::OK, "GET /conversations/{{id}}/validate must return 200, got {status}: {value}");

    let arr = value["violations"].as_array().expect("violations is an array");

    // The mid-tree synthetic is NOT a leaf, so it must not trip notice_leaf.
    assert!(
        !arr.iter().any(|v| v["type"] == "notice_leaf"),
        "a mid-tree (non-leaf) synthetic must not report notice_leaf, got: {value}"
    );
}
