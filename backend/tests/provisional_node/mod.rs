//! The provisional node: the placeholder row a branch/chat run persists before the LLM responds; promoted in
//! place on the first real message, rolled back on stop (the branch point's bvcv RE-PACKED to the SOURCE sibling,
//! deliberately unlike clamp-to-max; discriminator: lifecycle.rs rollback_repacks_to_the_source_not_the_max_survivor).
//! Wire contract: the `status` line's `node` is the FULL persisted row (the load shape), so the frontend adopts the
//! server-allocated node by id (frontend/branching.js adoptBranchNode) rather than minting placeholders or scanning
//! variants. Shapes: quiet branch + promotion + stop rollback in lifecycle.rs, the STALE shape in stale_notice.rs, mid-flight op guards in rejections.rs.

mod lifecycle;
mod rejections;
mod stale_notice;

pub(crate) use crate::testkit::{
    asserts, check_backend, get_backend_url, get_db_pool, get_parsed, next_line, post_json_status, post_run_stream,
    put_json_status, BranchCtx, Tree,
};
pub(crate) use reqwest::{Client, Response, StatusCode};

use crate::testkit::mock;

struct MidFlightBranch {
    node_id: String,
    u_id: String,
    run_id: String,
    variant: i64,
    resp: Response,
    buf: Vec<u8>,
}

async fn start_mid_flight_branch(client: &Client, conv_id: &str, base_url: &str) -> MidFlightBranch {
    let chat_lines = post_run_stream(
        client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": mock::hang(),
            "model_id": "mock-chat-v1",
        }),
    )
    .await;
    let chat_final = chat_lines.iter().find(|l| l.get("type").is_none()).expect("the chat completes with a final line");
    let head_id = chat_final["assistant_message_id"].as_str().expect("the head A id").to_string();
    let tree = Tree::from_api(client, base_url, conv_id, BranchCtx::new(conv_id.to_string())).await;
    let u_id = tree.sole_id("user");

    let branch_body = serde_json::json!({
        "run_id": format!("r_{head_id}"),
        "branch_viewed_child_variant": chat_final["branch_viewed_child_variant"],
    });
    let mut resp = client
        .post(format!("{base_url}/conversations/{conv_id}/branch"))
        .header("content-type", "application/json")
        .body(branch_body.to_string())
        .send()
        .await
        .expect("the branch request succeeds");
    asserts::status(resp.status(), StatusCode::OK);
    let mut buf: Vec<u8> = Vec::new();

    let status_line = next_line(&mut resp, &mut buf).await.expect("the branch relays its status line");
    assert_eq!(status_line["type"], "status", "line 0 is the status line: {status_line}");
    assert_eq!(status_line["stage"], "started", "line 0 is the started stage: {status_line}");
    assert_eq!(status_line["node"]["provisional"], true, "the provisional node is flagged: {status_line}");

    MidFlightBranch {
        node_id: status_line["node"]["id"].as_str().expect("the provisional node's id: {status_line}").to_string(),
        u_id: u_id.to_string(),
        run_id: status_line["node"]["run_id"]
            .as_str()
            .expect("the provisional node's run_id: {status_line}")
            .to_string(),
        variant: status_line["node"]["variant"].as_i64().expect("the provisional node's variant: {status_line}"),
        resp,
        buf,
    }
}

async fn stop_mid_flight_branch(client: &Client, base_url: &str, conv_id: &str, mf: &mut MidFlightBranch) {
    let (status, _) =
        post_json_status(client, &format!("{base_url}/conversations/{conv_id}/stop"), &serde_json::json!({})).await;
    asserts::status(status, StatusCode::OK);
    let stopped_line = next_line(&mut mf.resp, &mut mf.buf).await.expect("the stopped line is relayed");
    assert_eq!(stopped_line["type"], "stopped", "the terminal line is `stopped`: {stopped_line}");
}

/// The chat is quiet (the [MOCK_HANG] window), so only the branch's re-run of the EDITED U trips the
/// staleness scan — a marker added after a variant already exists, via a public edit op (a real user
/// capability, not a DSL hack). Seam: testkit/mock.rs force_staleness, parsed by staleness.rs parse_force_staleness.
async fn start_mid_flight_stale_branch(client: &Client, conv_id: &str, base_url: &str) -> MidFlightBranch {
    let chat_lines = post_run_stream(
        client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": "hello",
            "model_id": "mock-chat-v1",
        }),
    )
    .await;
    let chat_final = chat_lines
        .iter()
        .find(|l| l.get("type").is_none())
        .expect("the chat completes with a final line: {chat_lines:?}");
    let head_id = chat_final["assistant_message_id"]
        .as_str()
        .expect("the chat final line carries the head A id: {chat_final}")
        .to_string();
    let tree = Tree::from_api(client, base_url, conv_id, BranchCtx::new(conv_id.to_string())).await;
    let u_id = tree.sole_id("user");

    // A fresh uuid NOT in the `applications` table makes the branch's decide_notices emit a
    // 'removed' line, which fires the staleness notice (STALE shape); mechanism home staleness.rs (unit pin decide_notices_flags_a_removed_app_once).
    let force_uuid = uuid::Uuid::new_v4().to_string();
    let edit_body = serde_json::json!({
        "content": format!("{}\n{}", mock::hang(), mock::force_staleness(&[&force_uuid])),
        "branch_viewed_child_variant": chat_final["branch_viewed_child_variant"],
    });
    let edit_resp = client
        .put(format!("{base_url}/conversations/{conv_id}/messages/{u_id}"))
        .header("content-type", "application/json")
        .body(edit_body.to_string())
        .send()
        .await
        .expect("the edit request is sent");
    let edit_status = edit_resp.status();
    let _: serde_json::Value = edit_resp.json().await.expect("the edit response is JSON");
    asserts::status(edit_status, StatusCode::OK);

    let branch_body = serde_json::json!({
        "run_id": format!("r_{head_id}"),
        "branch_viewed_child_variant": chat_final["branch_viewed_child_variant"],
    });
    let mut resp = client
        .post(format!("{base_url}/conversations/{conv_id}/branch"))
        .header("content-type", "application/json")
        .body(branch_body.to_string())
        .send()
        .await
        .expect("the branch request succeeds");
    asserts::status(resp.status(), StatusCode::OK);
    let mut buf: Vec<u8> = Vec::new();

    let status_line = next_line(&mut resp, &mut buf).await.expect("the branch relays its status line");
    assert_eq!(status_line["type"], "status", "line 0 is the status line: {status_line}");
    assert_eq!(status_line["stage"], "started", "line 0 is the started stage: {status_line}");
    assert_eq!(status_line["node"]["provisional"], true, "the provisional notice is flagged: {status_line}");

    MidFlightBranch {
        node_id: status_line["node"]["id"].as_str().expect("the provisional notice's id: {status_line}").to_string(),
        u_id: u_id.to_string(),
        run_id: status_line["node"]["run_id"]
            .as_str()
            .expect("the provisional notice's run_id: {status_line}")
            .to_string(),
        variant: status_line["node"]["variant"].as_i64().expect("the provisional notice's variant: {status_line}"),
        resp,
        buf,
    }
}
