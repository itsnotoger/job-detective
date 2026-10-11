//! Plan 0102 increment 1: the `[U, N]` USER run.
//!
//! An insight conversation (`conversations.kind == 'insight'`) opens with a
//! user run: the first turn is the root user node U with a kind-notice N
//! directly under it, and the head of the run is the U node ITSELF. The user
//! run is the `[U, N]` unit — it starts from the U, preserving the notice, and
//! the assistant run's head hangs off N (shape U → N → A). Its `run_id` is
//! `'r_' || U.id` (the U node's id — the head-reference token). For an
//! ASSISTANT run the head is a MEMBER of the run (a C or A node that carries
//! the run's `run_id`); for a USER run the head is the branch point (the U
//! node, `role = 'user'`). The member N carries `run_id = 'r_' || U.id`.
//!
//! This is a RED (failing-before-fix) test: continuing from the `[U, N]`
//! start and branching the user run both break, for different but related
//! reasons:
//!
//! - **Continue (form-B, `run_id = None`)** — the run has not started yet, so
//!   the continue is the run_id-less form. `form_b` derives the viewed leaf by
//!   walking the selected path (U → N) and requires it to be a childless U or a
//!   recognized notice; it lands on the user-run N (role `synthetic`,
//!   `run_id = 'r_' || U.id`) and, before the fix, 400s ("the viewed leaf has
//!   role 'synthetic' — the run has already started"). The user-run N is not
//!   recognized as a startable leaf. After the fix, form-B recognizes the
//!   user-run N (child of U, no assistant-run children yet) and advances,
//!   minting the head A off N.
//!
//! - **Branch (`run_id = 'r_' || U.id`)** — the run is addressed by its
//!   run_id. The head-lookup corruption check (branching.rs) requires the head
//!   row's stored `run_id` to equal the requested run_id; the U node's stored
//!   `run_id` is `NULL`, so it never equals `'r_' || U.id` and the branch 500s
//!   ("id/run_id mismatch (corruption)"). After the fix, the head check
//!   recognizes the user-run head (the U node) and re-derives the run.
//!
//! The test uses the PUBLIC API only (like a frontend user): it creates the
//! insight conversation through the testkit's public chat/creation flow, then
//! drives the two operations directly against the `continue` and `branch`
//! endpoints. The testkit's `branch` DSL op auto-resolves `run_id` as
//! `'r_' || <assistant head A>.id` (via `run_anchor`, which skips synthetic
//! notices), so it cannot address the user run — the user run's head is the U
//! node, not A. A raw call with the explicit user-run id (and a `run_id`-less
//! continue) is the faithful public-API equivalent of a frontend user
//! continuing/branching the `[U, N]` start, not a shortcut.
//!
//! The bvcv payloads sent are the authoritative dense navigation state,
//! translated label → UUID. Both operations are asserted on their PRE-STREAM
//! validation (continue: the form-B startable-leaf check; branch: the
//! head-lookup check), which returns HTTP 200 once it passes; the test checks
//! only the status, not the stream. The continue sends the pre-advance `{U →
//! 1}` (N is a leaf, so unkeyed); after the continue mints the head A off N, N
//! is a child-bearing branch point (plan 0102 DD3), so the branch op re-GETs
//! the conversation to sync the dense bvcv and sends the now-two-entry map.

use crate::testkit::{get_parsed, post_json_status, DeleteMode, Forest, ForestGrow, TreeSpec};

/// Continuing from the `[U, N]` user-run start (form-B, `run_id = None`) and
/// branching the user run (`run_id = 'r_' || U.id`) both succeed after the fix:
/// the user run is a first-class, addressable run whose head is the U node.
/// Before the fix, the continue 400s (form-B does not recognize the user-run N
/// as a startable leaf) and the branch 500s (the head-lookup corruption check
/// does not recognize the U node as the head of run `'r_' || U.id`).
#[tokio::test]
async fn test_user_run_continue_and_branch() {
    let forest = Forest::fresh().await;

    // Create the insight conversation and reduce it to the childless `[U, N]`
    // user run. The public chat flow grows `U → N → A` (root U, kind-notice N,
    // then the first assistant reply A hanging off N); deleting A (the run
    // member, via the public runs route) leaves the childless `U → N` — the
    // user run before its assistant run has started. The user run's head is the
    // U node, addressed by `'r_' || U.id`.
    let forest = forest
        .grow(
            TreeSpec::new("User Run Continue And Branch")
                .root_user("hi")
                .root_assy("first take")
                .root_kind("insight")
                .delete("$root_assistant", DeleteMode::Single),
        )
        .await;

    let tree = forest.first_tree();
    let u_id = tree.ctx.require_id("$root_user");
    let user_run_id = format!("r_{}", u_id);

    let conv_id = forest.first_conv_id();

    // The bvcv payload for the continue: the testkit's tracked dense navigation
    // state (the authoritative frontend nav state), translated label → UUID. For
    // the childless `[U, N]` start this is exactly `{U → 1}` — N is a leaf (its
    // assistant run was deleted), so it is not yet keyed.
    let bvcv_before_continue = {
        let mut map = serde_json::Map::new();
        for (label, variant) in &forest.branch_viewed_child_variant {
            let uuid = tree.ctx.require_id(label);
            map.insert(uuid, serde_json::json!(*variant));
        }
        map
    };

    // (a) CONTINUE from the childless `[U, N]` start: the run has not started
    //     yet, so the continue is the run_id-less FORM-B (`run_id = None`).
    //     Before the fix form-B walks the selected path (U → N), lands on the
    //     user-run N, and 400s because the leaf is a synthetic with a run_id —
    //     the user-run N is not recognized as a startable leaf. After the fix
    //     it recognizes the user-run N (child of U, no assistant-run children)
    //     and advances, minting the head A off N.
    let continue_url = format!("{}/conversations/{}/continue", forest.base_url, conv_id);
    let continue_body = serde_json::json!({
        "run_id": null,
        "tools": [],
        "branch_viewed_child_variant": bvcv_before_continue,
    });
    let (status, body) = post_json_status(&forest.client, &continue_url, &continue_body).await;
    assert_eq!(
        status.as_u16(),
        200,
        "continue of the [U, N] user run (form-B, run_id=None) must succeed; got {}: {}",
        status,
        body
    );

    // The continue advanced the run: it minted the head A off the user-run N. N
    // is now a BRANCHING POINT with a child (plan 0102 DD3), so the dense bvcv
    // has gained an entry for N. A frontend user syncs its navigation state from
    // the backend immediately after an edit op — re-GET the conversation to
    // obtain the authoritative dense bvcv, and send THAT with the branch op.
    // (The raw continue does not update the testkit's tracked nav state, so the
    // pre-continue `{U → 1}` would now be stale.)
    let (get_status, get_body) =
        get_parsed(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    assert_eq!(get_status.as_u16(), 200, "GET of the conversation after the continue must succeed; got {}", get_status);
    let bvcv_after_continue = get_body["branch_viewed_child_variant"].clone();
    assert_eq!(
        bvcv_after_continue.as_object().map(|o| o.len()),
        Some(2),
        "after the continue the dense bvcv must key BOTH branch points (the U node and the now-child-bearing user-run N); got {:?}",
        bvcv_after_continue
    );

    // (b) BRANCH the user run: the run is addressed by its run_id
    //     `'r_' || U.id`. Before the fix the head-lookup corruption check 500s
    //     (the U node's stored run_id is NULL, so it never equals the requested
    //     run_id). After the fix the head check recognizes the user-run head (the
    //     U node) and re-derives the run as a new sibling under the U node.
    let branch_url = format!("{}/conversations/{}/branch", forest.base_url, conv_id);
    let branch_body = serde_json::json!({
        "run_id": user_run_id,
        "tools": [],
        "branch_viewed_child_variant": bvcv_after_continue,
    });
    let (status, body) = post_json_status(&forest.client, &branch_url, &branch_body).await;
    assert_eq!(
        status.as_u16(),
        200,
        "branch of the [U, N] user run (run_id={}) must succeed; got {}: {}",
        user_run_id,
        status,
        body
    );
}
