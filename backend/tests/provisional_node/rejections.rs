//! The op-guards: editing, forking (through the provisional node's variant),
//! and continuing a provisional node mid-flight are all 400s — the escape
//! hatch is to wait for the run to complete or stop it.
use super::*;
use crate::testkit::seed_conversation;

/// Plan 0123 Inc 6 (edit guard): editing a provisional node is a 400 — the
/// node has no final content yet (it is the in-flight branch run's run-start
/// placeholder), and editing it would corrupt the run's promotion (which
/// overwrites the row in place). Consistent with the branch/fork/continue
/// op-guards: the 400 fires mid-flight (a provisional node only exists while a
/// generation is active) and names the offending node. The rejected edit is
/// non-mutating — the row is untouched (still present, still flagged
/// provisional, content unchanged).
#[tokio::test]
async fn edit_rejects_a_provisional_node_mid_flight() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "provisional_node").await;

    // Mid-flight: the provisional node (variant 2 under the U) is persisted
    // but not yet promoted (the branch's [MOCK_HANG] LLM window).
    let mut mf = start_mid_flight_branch(&client, &conv_id, &base_url).await;

    // Edit the provisional node → 400 (the edit guard). The target is the
    // provisional node (mf.node_id); the bvcv `{ U: mf.variant }` selects it
    // (PathCheck::TargetViewed) — but the guard fires before the bvcv
    // validation, so the 400 is returned regardless.
    let edit_content = "an edit of the provisional node";
    let (status, text) = put_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/messages/{}", mf.node_id),
        &serde_json::json!({
            "content": edit_content,
            "branch_viewed_child_variant": serde_json::json!({ mf.u_id.clone(): mf.variant }),
        }),
    )
    .await;
    asserts::status(status, StatusCode::BAD_REQUEST);
    assert!(text.contains(&mf.node_id), "the 400 names the offending node: {text}");
    assert!(text.contains("provisional"), "the 400 names the provisional reason: {text}");

    // The rejected edit is NON-MUTATING: the provisional row is untouched
    // (still present, still flagged provisional, content unchanged).
    let row = sqlx::query!("SELECT provisional FROM conversation_messages WHERE id = ?", mf.node_id)
        .fetch_optional(&pool)
        .await
        .expect("the row query runs")
        .expect("the provisional row is still present (the edit was rejected)");
    assert!(row.provisional, "the provisional flag is still set (the edit was rejected)");
    let payloads: Vec<String> =
        sqlx::query_scalar!("SELECT payload FROM content_blocks WHERE message_id = ?", mf.node_id)
            .fetch_all(&pool)
            .await
            .expect("the block payload query runs");
    assert!(
        payloads.iter().all(|p| !p.contains(edit_content)),
        "the content is unchanged (the edit was rejected): {payloads:?}"
    );

    // Cleanup: stop the in-flight branch (rolls the provisional node back).
    stop_mid_flight_branch(&client, &base_url, &conv_id, &mut mf).await;
}

/// A fork whose selected path passes through a provisional node is a 400 (the
/// escape hatch: wait for the run to complete or stop it). The branch
/// re-pointed the U's stored bvcv to the provisional node's variant (2), so the
/// mid-flight navigation state `{ U_id: 2 }` selects the provisional node —
/// forking it would clone a half-run into the new conversation. The op guard
/// scans the selected path (a provisional node is always a leaf, so a path
/// scan is a complete test) and rejects, naming the offending node.
#[tokio::test]
async fn fork_rejects_a_selected_path_through_a_provisional_node() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "provisional_node").await;

    // Mid-flight: the provisional node (variant 2 under the U) is persisted but
    // not yet promoted (the branch's LLM is in its [MOCK_HANG] 3s window).
    let mut mf = start_mid_flight_branch(&client, &conv_id, &base_url).await;

    // Fork with the mid-flight navigation state (bvcv { U_id: variant }, which
    // selects the provisional node). The forking point is the U (the branch
    // point), which is on the selected path.
    let mut bvcv = serde_json::Map::new();
    bvcv.insert(mf.u_id.clone(), serde_json::Value::from(mf.variant));
    let fork_body = serde_json::json!({
        "forking_point_id": mf.u_id,
        "branch_viewed_child_variant": bvcv,
    });
    let resp = client
        .post(format!("{base_url}/conversations/{conv_id}/fork"))
        .header("content-type", "application/json")
        .body(fork_body.to_string())
        .send()
        .await
        .expect("the fork request is sent");
    let status = resp.status();
    let body: serde_json::Value = resp.json().await.expect("the fork response is JSON");
    asserts::status(status, StatusCode::BAD_REQUEST);
    let error = body["error"].as_str().unwrap_or("");
    assert!(error.contains("provisional"), "the fork error names the provisional node: {body}");
    assert!(error.contains(&mf.node_id), "the fork error names the offending node's id: {body}");

    // The 400 is non-mutating: the provisional node is still in the DB (the op
    // guard rejects without deleting it — the run is still in-flight).
    let still_there: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ? AND provisional = 1", &mf.node_id)
            .fetch_one(&pool)
            .await
            .expect("the provisional count query runs");
    assert_eq!(still_there, 1, "the 400 is non-mutating (the provisional node persists): {0}", mf.node_id);

    // Cleanup: stop the in-flight branch (rolls the provisional node back).
    stop_mid_flight_branch(&client, &base_url, &conv_id, &mut mf).await;
}

/// A continue targeting the provisional node's run is a 400 (the escape hatch:
/// wait for the run to complete or stop it). The provisional node IS the
/// branch's run head (the quiet-branch id-match: node id == head id, so its
/// `run_id` is `r_<node id>`); continuing it would advance a half-run. The op
/// guard fires on the head PK lookup — before any bvcv validation — so a valid
/// navigation state is not required for the 400.
#[tokio::test]
async fn continue_rejects_a_provisional_head_run() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "provisional_node").await;

    // Mid-flight: the provisional node (the branch's run head) is persisted but
    // not yet promoted (the branch's LLM is in its [MOCK_HANG] 3s window).
    let mut mf = start_mid_flight_branch(&client, &conv_id, &base_url).await;

    // Continue the provisional node's run (its run_id, read off the status
    // line). The head PK lookup finds the provisional row and the op guard
    // rejects before any bvcv validation (a valid state is included to mirror
    // the frontend, but is not load-bearing for the 400).
    let mut bvcv = serde_json::Map::new();
    bvcv.insert(mf.u_id.clone(), serde_json::Value::from(mf.variant));
    let continue_body = serde_json::json!({
        "run_id": mf.run_id,
        "branch_viewed_child_variant": bvcv,
    });
    let resp = client
        .post(format!("{base_url}/conversations/{conv_id}/continue"))
        .header("content-type", "application/json")
        .body(continue_body.to_string())
        .send()
        .await
        .expect("the continue request is sent");
    let status = resp.status();
    let body: serde_json::Value = resp.json().await.expect("the continue response is JSON");
    asserts::status(status, StatusCode::BAD_REQUEST);
    let error = body["error"].as_str().unwrap_or("");
    assert!(error.contains("provisional"), "the continue error names the provisional node: {body}");
    assert!(error.contains(&mf.node_id), "the continue error names the offending head's id: {body}");

    // The 400 is non-mutating: the provisional node is still in the DB (the run
    // is still in-flight).
    let still_there: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ? AND provisional = 1", &mf.node_id)
            .fetch_one(&pool)
            .await
            .expect("the provisional count query runs");
    assert_eq!(still_there, 1, "the 400 is non-mutating (the provisional node persists): {0}", mf.node_id);

    // Cleanup: stop the in-flight branch (rolls the provisional node back).
    stop_mid_flight_branch(&client, &base_url, &conv_id, &mut mf).await;
}
