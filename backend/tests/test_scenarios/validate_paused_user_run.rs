//! Plan 0102 increment 5 issue 2: validate must not flag the paused `[U, N]`.
//!
//! The first-class user run (plan 0102 DD1/DD3): an insight conversation
//! opens with the user run — the root user node U, the kind-notice N directly
//! under it (a RUN MEMBER: `run_id = 'r_' || U.id`), and the assistant run's
//! head hanging off N. Deleting the assistant run (the public runs route)
//! leaves the childless `U → N` — the user run PAUSED before its assistant
//! run has started.
//!
//! That state is LEGAL and CONTINUABLE: the `/continue` endpoint's form-B
//! (`run_id = None`) accepts exactly the user-run N (a synthetic child of a U
//! with `run_id = 'r_' || U.id` and no assistant-run children), and the
//! frontend offers the Continue affordance from it. But the validate
//! endpoint's `notice_leaf` check (plan 0096 I4) predates the first-class
//! user run and flags ANY childless synthetic under a user — so it reports
//! `notice_leaf` → "Can't continue from here" for a state the continue
//! endpoint accepts. Validate and continue contradict each other on
//! identical state.
//!
//! Fix (issue 2): the `notice_leaf` query excludes the first-class user-run N
//! (the user-run-member discriminator: `run_id = 'r_' || parent.id` under a
//! U). This test asserts the GREEN state: a paused `[U, N]` validates with NO
//! `notice_leaf` violation and NO Error-level violation. It FAILS before the
//! fix (RED): the un-excluded query flags N.
//!
//! The keep-flagging side (a genuine dead end: a run_id-NULL chat-flow
//! staleness notice left childless under its U after its run was deleted) is
//! pinned separately in `app_refetch/validate_staleness_leaf.rs` — the
//! kind-notice flow can no longer produce that shape (DD1 made the kind
//! notice a run member with `run_id = 'r_' || U.id`).
//!
//! Setup (public API, like a frontend user — the same pattern as
//! `user_run_continue_and_branch.rs`, increment 1): the public chat flow
//! grows `U → N → A`, and the public run delete removes A, leaving the
//! paused `U → N`. No testkit shortcut: the growth uses the existing
//! `TreeSpec`/`Forest` public surface, and the GET is asserted through the
//! thin `validate()` helper (raw body, no panic on non-2xx).

use reqwest::StatusCode;

use crate::testkit::{get_parsed, validate, DeleteMode, Forest, ForestGrow, TreeSpec};

/// The paused `[U, N]` user run is a legal, continuable state: validate must
/// report NO `notice_leaf` for the first-class user-run N and NO Error-level
/// violation at all. Before the fix (RED), the `notice_leaf` query flags any
/// childless synthetic under a user — including the first-class N — so this
/// test fails with the false-positive violation present.
#[tokio::test]
async fn test_validate_paused_user_run_no_notice_leaf() {
    // Create the insight conversation and reduce it to the childless `[U, N]`
    // user run: the public chat flow grows `U → N → A` (root U, the
    // first-class kind-notice N with `run_id = 'r_' || U.id`, then the first
    // assistant reply A hanging off N); deleting A's run (the public runs
    // route) leaves the paused `U → N`.
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate Paused User Run")
                .root_user("hi")
                .root_assy("first take")
                .root_kind("insight")
                .delete("$root_assistant", DeleteMode::Single),
        )
        .await;

    let tree = forest.first_tree();
    let conv_id = forest.first_conv_id();
    let u_id = tree.ctx.require_id("$root_user");
    let notice_id = tree.ctx.require_id("$root_notice");

    // Premise guard: the surviving N is the FIRST-CLASS user-run member
    // (`run_id = 'r_' || U.id`), not a legacy run-boundary marker (run_id
    // NULL) — read through the public conversation GET (the frontend's own
    // read path). If the setup ever drifts to the legacy shape, this panics
    // with the row, rather than letting the assertion below test the wrong
    // state.
    let (status, conv) = get_parsed(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    assert_eq!(status, StatusCode::OK, "GET of the conversation must succeed: {conv}");
    let messages = conv["messages"].as_array().expect("the conversation carries its messages");
    let notice_row = messages
        .iter()
        .find(|m| m["id"] == serde_json::json!(notice_id))
        .unwrap_or_else(|| panic!("the surviving kind notice {notice_id} must be in the conversation tree: {conv}"))
        .clone();
    assert_eq!(
        notice_row["run_id"],
        serde_json::json!(format!("r_{u_id}")),
        "the surviving N is the first-class user-run member (run_id = 'r_' || U.id): {notice_row}"
    );

    // The validate endpoint must NOT flag the paused `[U, N]`: no `notice_leaf`
    // for the first-class N, and no Error-level violation at all — the state
    // is legal and continuable (/continue form-B accepts it).
    let (status, value) = validate(&forest.client, &forest.base_url, &conv_id).await;
    assert_eq!(status, StatusCode::OK, "GET /conversations/{{id}}/validate must return 200, got {status}: {value}");

    let arr = value["violations"].as_array().expect("violations is an array");

    assert!(
        !arr.iter().any(|v| v["type"] == "notice_leaf"),
        "the paused user-run [U, N] is a legal continuable state (the /continue form-B accepts the first-class N); validate must not report notice_leaf, got: {value}"
    );
    assert!(
        !arr.iter().any(|v| v["level"] == "error"),
        "the paused user-run [U, N] must not produce any Error-level violation, got: {value}"
    );
}
