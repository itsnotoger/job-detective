use super::*;
use crate::testkit::seed_conversation;

#[tokio::test]
async fn edit_rejects_a_provisional_node_mid_flight() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "provisional_node").await;

    let mut mf = start_mid_flight_branch(&client, &conv_id, &base_url).await;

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

    stop_mid_flight_branch(&client, &base_url, &conv_id, &mut mf).await;
}

#[tokio::test]
async fn fork_rejects_a_selected_path_through_a_provisional_node() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "provisional_node").await;

    let mut mf = start_mid_flight_branch(&client, &conv_id, &base_url).await;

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

    let still_there: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ? AND provisional = 1", &mf.node_id)
            .fetch_one(&pool)
            .await
            .expect("the provisional count query runs");
    assert_eq!(still_there, 1, "the 400 is non-mutating (the provisional node persists): {0}", mf.node_id);

    stop_mid_flight_branch(&client, &base_url, &conv_id, &mut mf).await;
}

#[tokio::test]
async fn continue_rejects_a_provisional_head_run() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "provisional_node").await;

    let mut mf = start_mid_flight_branch(&client, &conv_id, &base_url).await;

    let mut bvcv = serde_json::Map::new();
    bvcv.insert(mf.u_id.clone(), serde_json::Value::from(mf.variant));
    let continue_body = serde_json::json!({
        "run_id": mf.run_id,
        "generate_reasoning": true,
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

    let still_there: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ? AND provisional = 1", &mf.node_id)
            .fetch_one(&pool)
            .await
            .expect("the provisional count query runs");
    assert_eq!(still_there, 1, "the 400 is non-mutating (the provisional node persists): {0}", mf.node_id);

    stop_mid_flight_branch(&client, &base_url, &conv_id, &mut mf).await;
}
