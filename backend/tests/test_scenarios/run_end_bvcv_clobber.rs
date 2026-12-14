use reqwest::{Client, StatusCode};
use serde_json::json;
use sqlx::sqlite::SqlitePool;

use crate::testkit::mock;
use crate::testkit::{
    asserts, check_backend, get_backend_url, get_db_pool, next_line, post_run_stream, put_json_status,
    seed_conversation,
};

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

    let chat_lines = post_run_stream(
        &client,
        &format!("{base_url}/"),
        &json!({ "conversation_id": conv_id, "message": mock::hang(), "model_id": "mock-chat-v1", "generate_reasoning": true }),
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

    let branch1_body =
        json!({ "run_id": run_id, "generate_reasoning": true, "branch_viewed_child_variant": post_chat_bvcv });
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

    let (status, _) = put_json_status(
        &client,
        &format!("{base_url}/conversations/{}/view", conv_id),
        &json!({ "branch_viewed_child_variant": { u_id.clone(): 1 } }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let u_bvcv_viewed_a1 = stored_bvcv(&pool, &u_id).await;
    assert_eq!(u_bvcv_viewed_a1, 1, "the navigation to A_1 landed: the U's stored bvcv is 1: {u_bvcv_viewed_a1}");

    // 4. MID-FLIGHT re-branch: the conversation's [MOCK_HANG] user message makes
    //    this branch hang, and raw .send() + next_line (vs the full branches
    //    above) lands the test inside that window.
    let branch2_body =
        json!({ "run_id": run_id, "generate_reasoning": true, "branch_viewed_child_variant": { u_id.clone(): 1 } });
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

    // 5. MID-RUN navigation to A_2: the frontend's 500ms debounced view flush does
    //    exactly this (a view PUT mid-generation).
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

    // 6. Drain to end-of-stream. The run-end clobber commits BEFORE the head and
    //    final lines relay (relay-after-commit), so once drained it is committed
    //    and the post-drain bvcv read observes it.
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

    let u_bvcv_final = stored_bvcv(&pool, &u_id).await;
    assert_eq!(
        u_bvcv_final, 2,
        "U12 navigation-snap: the mid-run navigation (2, A_2) must SURVIVE the branch run's completion — \
         the run-end wholesale bvcv write must not clobber it. \
         actual: {u_bvcv_final} (the clobber re-asserted the generated variant, A_3)"
    );
}
