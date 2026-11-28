//! U12 navigation-snap (plan 0132): the run-END wholesale bvcv write in
//! `persist_head`'s branch case (backend/src/handlers/tool_loop/persist.rs)
//! clobbers a mid-run navigation.
//!
//! The user's repro, reproduced exactly over the public API (a frontend user's
//! actions): view A_1, branch its run, navigate to the sibling A_2 mid-run; the
//! run completes and the clobber re-asserts the branch point to the generated
//! variant (A_3), snapping the view back. The test is:
//!
//!   1. chat [MOCK_HANG] → U (v0) + A_1 (v1)
//!   2. a FULL branch of r_<A_1> → A_2 (v2); now U has two children, bvcv[U]=2
//!   3. navigate to A_1 (PUT /view, bvcv {U:1})
//!   4. a MID-FLIGHT re-branch of r_<A_1> (raw `.send()` + `next_line` places the
//!      test deterministically in the [MOCK_HANG] window); run start re-points
//!      bvcv[U] to the provisional variant (3)
//!   5. MID-RUN navigate to A_2 (PUT /view, bvcv {U:2}) — interleaved in the window
//!   6. drain the run to completion (the clobber runs at run end, committed before
//!      the final line is relayed)
//!   7. ASSERT the stored bvcv[U] is the mid-run navigation (2, A_2).
//!
//! This test is the regression guard for the run-end clobber: with the fix in
//! place the mid-run navigation (2, A_2) SURVIVES the branch run's completion,
//! so the stored bvcv[U] is 2. Against the pre-fix backend the run-end wholesale
//! write re-asserted U → the generated variant (3, A_3), so the stored bvcv[U]
//! was 3 where the mid-run navigation (2) is expected (the test failed, exposing
//! the bug).
//!
//! Public-API only: every mutation is a real HTTP endpoint (chat, branch,
//! `PUT /view`); `next_line` is a testkit read helper, not a backend API. The
//! mid-flight branch uses raw `.send()` + `next_line` — the same seam the
//! `provisional_node` tests use for a mid-run GET — because the synchronous
//! DSL cannot interleave a view flush inside a run. Teardown is `seed_conversation`'s
//! `ConvGuard` (stops in-flight generation + deletes the conversation) — no
//! orphan rows.

use reqwest::{Client, StatusCode};
use serde_json::json;
use sqlx::sqlite::SqlitePool;

use crate::testkit::mock;
use crate::testkit::{
    asserts, check_backend, get_backend_url, get_db_pool, next_line, post_run_stream, put_json_status,
    seed_conversation,
};

/// Read a node's stored dense bvcv (the `branch_viewed_child_variant` column)
/// directly from the DB — the authoritative post-run state the clobber writes.
async fn stored_bvcv(pool: &SqlitePool, node_id: &str) -> i64 {
    sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?", node_id)
        .fetch_one(pool)
        .await
        .expect("the node's bvcv query runs")
}

#[tokio::test]
async fn mid_run_navigation_survives_branch_completion() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "u12_navigation_snap").await;

    // 1. Chat [MOCK_HANG] → U (v0) + A_1 (v1). The final line carries the head
    //    A_1 id, the U id, and the post-chat bvcv { U: 1 }.
    let chat_lines = post_run_stream(
        &client,
        &format!("{base_url}/"),
        &json!({ "conversation_id": conv_id, "message": mock::hang(), "model_id": "mock-chat-v1" }),
    )
    .await;
    let chat_final = chat_lines
        .iter()
        .find(|l| l.get("type").is_none())
        .expect("the chat completes with a final line: {chat_lines:?}");
    let a1_id = chat_final["assistant_message_id"].as_str().expect("the head A_1 id: {chat_final}").to_string();
    let u_id = chat_final["user_message_id"].as_str().expect("the U id: {chat_final}").to_string();
    let run_id = format!("r_{a1_id}");
    let post_chat_bvcv = chat_final["branch_viewed_child_variant"].clone();

    // 2. Branch the run r_<A_1> (a FULL branch — it completes), creating A_2 (v2),
    //    a sibling of A_1. After this the U has two children (A_1 v1, A_2 v2) and the
    //    stored bvcv[U] is re-pointed to the new head (2).
    let branch1_body = json!({ "run_id": run_id, "branch_viewed_child_variant": post_chat_bvcv });
    let branch1_lines =
        post_run_stream(&client, &format!("{base_url}/conversations/{conv_id}/branch"), &branch1_body).await;
    let branch1_final = branch1_lines
        .iter()
        .find(|l| l.get("type").is_none())
        .expect("the first branch completes with a final line: {branch1_lines:?}");
    let a2_id = branch1_final["assistant_message_id"].as_str().expect("the head A_2 id: {branch1_final}").to_string();
    assert_ne!(a2_id, a1_id, "the first branch created a NEW head (A_2), distinct from A_1: {a2_id} vs {a1_id}");

    let u_bvcv_after_branch1 = stored_bvcv(&pool, &u_id).await;
    assert_eq!(
        u_bvcv_after_branch1, 2,
        "after the first branch the U's stored bvcv is 2 (A_2, the new head): {u_bvcv_after_branch1}"
    );

    // 3. The user navigates to A_1 (the non-max sibling) — the frontend's view flush
    //    does exactly this (PUT /view with the dense bvcv { U: 1 }).
    let (status, _) = put_json_status(
        &client,
        &format!("{base_url}/conversations/{}/view", conv_id),
        &json!({ "branch_viewed_child_variant": { u_id.clone(): 1 } }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let u_bvcv_viewed_a1 = stored_bvcv(&pool, &u_id).await;
    assert_eq!(u_bvcv_viewed_a1, 1, "the navigation to A_1 landed: the U's stored bvcv is 1: {u_bvcv_viewed_a1}");

    // 4. The user branches r_<A_1> AGAIN (regenerate). This branch goes MID-FLIGHT
    //    (the [MOCK_HANG] window): it persists a provisional node A_3 (v3) and
    //    re-points the stored bvcv[U] to 3 (run-start "view follows the run").
    //    Raw .send() + next_line places the test deterministically mid-flight (the
    //    provisional persist precedes the status line, which precedes the 3s LLM
    //    window) — the same seam the provisional_node tests use for a mid-run GET.
    let branch2_body = json!({ "run_id": run_id, "branch_viewed_child_variant": { u_id.clone(): 1 } });
    let mut branch2 = client
        .post(format!("{base_url}/conversations/{conv_id}/branch"))
        .header("content-type", "application/json")
        .body(branch2_body.to_string())
        .send()
        .await
        .expect("the second branch request succeeds");
    asserts::status(branch2.status(), StatusCode::OK);
    let mut buf: Vec<u8> = Vec::new();
    let status_line = next_line(&mut branch2, &mut buf).await.expect("the second branch relays its status line");
    assert_eq!(status_line["type"], "status", "line 0 is the status line: {status_line}");
    assert_eq!(status_line["stage"], "started", "line 0 is the started stage: {status_line}");
    let a3_id = status_line["node"]["id"].as_str().expect("the provisional node's id: {status_line}").to_string();
    let a3_variant = status_line["node"]["variant"].as_i64().expect("the provisional node's variant: {status_line}");
    assert_eq!(a3_variant, 3, "the second branch's provisional node is the next variant (3): {status_line}");

    let u_bvcv_run_start = stored_bvcv(&pool, &u_id).await;
    assert_eq!(
        u_bvcv_run_start, 3,
        "at run start the U's stored bvcv is re-pointed to the provisional's variant (3): {u_bvcv_run_start}"
    );

    // 5. MID-RUN navigation: the user navigates to the sibling A_2 while the branch
    //    is still generating (the frontend's 500ms debounced view flush does exactly
    //    this). Interleaved during the [MOCK_HANG] window — the view PUT has no
    //    generation guard, so it lands and is written.
    let (status, _) = put_json_status(
        &client,
        &format!("{base_url}/conversations/{}/view", conv_id),
        &json!({ "branch_viewed_child_variant": { u_id.clone(): 2 } }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let u_bvcv_mid_run = stored_bvcv(&pool, &u_id).await;
    assert_eq!(
        u_bvcv_mid_run, 2,
        "the mid-run navigation landed: the U's stored bvcv is 2 (A_2) before the run completes: {u_bvcv_mid_run}"
    );

    // 6. Drain the rest of the stream: the promoted head A_3 (the same id as the
    //    provisional), then the final type-less BranchResponse, then end-of-stream.
    //    The clobber (the bug) runs in persist_head at run end — committed BEFORE
    //    these lines are relayed (relay-after-commit) — so once the final line is
    //    drained the clobber is definitely committed.
    let head_line = next_line(&mut branch2, &mut buf).await.expect("the promoted head is relayed");
    assert_eq!(head_line["type"].as_str(), Some("message"), "line 1 is a relayed message line: {head_line}");
    assert_eq!(
        head_line["message"]["id"].as_str(),
        Some(a3_id.as_str()),
        "the promoted head's id == the provisional node's id: {head_line} vs {a3_id}"
    );
    let final_line = next_line(&mut branch2, &mut buf).await.expect("the final BranchResponse is relayed");
    assert!(final_line.get("type").is_none(), "the final line is type-less: {final_line}");
    assert_eq!(
        final_line["assistant_message_id"].as_str(),
        Some(a3_id.as_str()),
        "the final line carries the head A_3 id: {final_line} vs {a3_id}"
    );
    assert!(next_line(&mut branch2, &mut buf).await.is_none(), "the stream ends after the final line");

    // 7. THE GUARD: the stored bvcv at the branch point must be the mid-run
    //    navigation (2, A_2) — it must SURVIVE the run's completion. The run-end
    //    wholesale bvcv write (the clobber) is gone, so the mid-run navigation is
    //    the last writer and survives.
    let u_bvcv_final = stored_bvcv(&pool, &u_id).await;
    assert_eq!(
        u_bvcv_final, 2,
        "U12 navigation-snap: the mid-run navigation (2, A_2) must SURVIVE the branch run's completion — \
         the run-end wholesale bvcv write must not clobber it. \
         actual: {u_bvcv_final} (the clobber re-asserted the generated variant, A_3)"
    );
}
