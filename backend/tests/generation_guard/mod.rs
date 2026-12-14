//! Edit ops against a conversation with an ACTIVE generation are 409 Conflict (read-only hardening).

use reqwest::{Client, StatusCode};

use crate::testkit::mock;
use crate::testkit::{
    asserts, check_backend, delete_json_status, get_backend_url, get_db_pool, next_line, post_json_status,
    post_run_stream, put_json_status, seed_conversation,
};

fn u_id_from_lines(lines: &[serde_json::Value]) -> String {
    lines
        .iter()
        .find(|line| line.get("type").is_some_and(|t| t == "message"))
        .and_then(|line| line["message"]["id"].as_str())
        .expect("the chat stream relays the U node (unit 0)")
        .to_string()
}

fn head_and_bvcv(lines: &[serde_json::Value]) -> (String, serde_json::Value) {
    let final_line =
        lines.iter().find(|line| line.get("type").is_none()).expect("the chat completes with a final line");
    let head_id =
        final_line["assistant_message_id"].as_str().expect("the final line carries the head A id").to_string();
    (head_id, final_line["branch_viewed_child_variant"].clone())
}

/// While a generation is active: edit-message / delete-message / delete-run are 409 (the conflict names the active generation); fork is the accepted exception (200); after completion the same ops succeed.
#[tokio::test]
async fn edit_delete_409_while_generation_active_then_ok_after() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, mut guard) = seed_conversation(&pool, "generation-guard").await;

    let chat1 = post_run_stream(
        &client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": format!("{} first question", mock::hang()),
            "model_id": "mock-chat-v1",
            "generate_reasoning": true,
        }),
    )
    .await;
    let u1_id = u_id_from_lines(&chat1);
    let (a1_id, bvcv1) = head_and_bvcv(&chat1);
    assert_eq!(bvcv1, serde_json::json!({ u1_id.clone(): 1 }), "the post-chat dense bvcv is {{ U1: 1 }}: {bvcv1}");

    let mut resp = client
        .post(format!("{base_url}/"))
        .header("content-type", "application/json")
        .body(
            serde_json::json!({
                "conversation_id": conv_id,
                "message": "second question",
                "model_id": "mock-chat-v1",
                "generate_reasoning": true,
                "branch_viewed_child_variant": bvcv1,
            })
            .to_string(),
        )
        .send()
        .await
        .expect("the hang chat request succeeds (transport error — is the backend running?)");
    asserts::status(resp.status(), StatusCode::OK);
    let mut buf: Vec<u8> = Vec::new();
    let first = next_line(&mut resp, &mut buf).await.expect("the U node is relayed first (unit 0)");
    assert_eq!(first["type"].as_str(), Some("message"), "the chat's first line is the U node: {first}");
    let u2_id = first["message"]["id"].as_str().expect("the U node line carries its id").to_string();
    assert_eq!(first["message"]["role"].as_str(), Some("user"), "the first relayed node is the U: {first}");

    let bvcv_mid = serde_json::json!({ u1_id.clone(): 1 });

    let (status, text) = put_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/messages/{u2_id}"),
        &serde_json::json!({ "content": "edited", "branch_viewed_child_variant": bvcv_mid }),
    )
    .await;
    asserts::status(status, StatusCode::CONFLICT);
    assert!(text.contains("a generation is already active"), "the 409 names the active generation: {text}");

    let (status, text) = delete_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/messages/{u2_id}"),
        &serde_json::json!({ "branch_viewed_child_variant": bvcv_mid }),
    )
    .await;
    asserts::status(status, StatusCode::CONFLICT);
    assert!(text.contains("a generation is already active"), "the 409 names the active generation: {text}");

    let (status, text) = delete_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/runs/r_{a1_id}"),
        &serde_json::json!({ "branch_viewed_child_variant": bvcv_mid }),
    )
    .await;
    asserts::status(status, StatusCode::CONFLICT);
    assert!(text.contains("a generation is already active"), "the 409 names the active generation: {text}");

    // (d) fork (at A1, on the selected path) → 200: the one edit op not banned —
    // the clone ends at A1, before the in-flight A2; that incomplete-clone race is accepted by design.
    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/fork"),
        &serde_json::json!({ "forking_point_id": a1_id.clone(), "branch_viewed_child_variant": bvcv_mid }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let forked: serde_json::Value = serde_json::from_str(&text).expect("the fork response is JSON");
    let forked_id = forked["id"].as_str().expect("the fork response carries the new conversation id").to_string();
    guard.track(&forked_id);

    let mut lines: Vec<serde_json::Value> = vec![first];
    while let Some(line) = next_line(&mut resp, &mut buf).await {
        lines.push(line);
    }
    let (a2_id, bvcv_done) = head_and_bvcv(&lines);
    assert_eq!(
        bvcv_done,
        serde_json::json!({ u1_id.clone(): 1, u2_id.clone(): 1 }),
        "the post-chat dense bvcv is {{ U1: 1, U2: 1 }}: {bvcv_done}"
    );

    let (status, _) = put_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/messages/{u2_id}"),
        &serde_json::json!({ "content": "edited after completion", "branch_viewed_child_variant": bvcv_done }),
    )
    .await;
    asserts::status(status, StatusCode::OK);

    let (status, text) = delete_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/runs/r_{a2_id}"),
        &serde_json::json!({ "branch_viewed_child_variant": bvcv_done }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let after_run_delete: serde_json::Value = serde_json::from_str(&text).expect("the delete response is JSON");
    let bvcv_after_run_delete = after_run_delete["branch_viewed_child_variant"].clone();
    asserts::field(&after_run_delete, "/branch_viewed_child_variant", &serde_json::json!({ u1_id: 1 }));

    let (status, _) = delete_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/messages/{u2_id}"),
        &serde_json::json!({ "branch_viewed_child_variant": bvcv_after_run_delete }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
}
