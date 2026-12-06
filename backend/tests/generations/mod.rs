//! Generation public-API contract through HTTP + the DB: stop, attach (replay + survival), the one-in-flight-generation guard, and the mid-run status/error lines.

use reqwest::{Client, Response, StatusCode};

use crate::testkit::mock;
use crate::testkit::{
    asserts, check_backend, delete_json_status, get_backend_url, get_db_pool, get_json_status, get_parsed, next_line,
    post_json_status, seed_conversation, BranchCtx, Forest, ForestGrow, Tree, TreeSpec,
};

/// Send a chat (`POST /`) with `[MOCK_HANG]` and return the streaming response
/// (200 confirmed). The seam sleeps the LLM call for a bounded 3s (mock.rs
/// [MOCK_HANG]); the U is committed + relayed (unit 0) BEFORE the LLM call
/// (chat.rs), so once the U line is read the generation is mid-flight — the
/// stop / attach window.
async fn send_hang_chat(client: &Client, base_url: &str, conv_id: &str) -> Response {
    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": mock::hang(),
        "model_id": "mock-chat-v1",
    });
    let resp = client
        .post(format!("{base_url}/"))
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .expect("POST {base_url} failed (transport error — is the backend running?)");
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        panic!("POST / failed with status {status}: body={text}");
    }
    resp
}

#[tokio::test]
async fn generations_list_is_empty_when_idle() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, value) = get_parsed(&client, &format!("{base_url}/generations")).await;
    asserts::status(status, StatusCode::OK);
    assert_eq!(value, serde_json::json!({ "generations": [] }), "the idle list is exactly the empty list: {value}");
}

#[tokio::test]
async fn stop_unknown_conversation_is_404() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, text) =
        post_json_status(&client, &format!("{base_url}/conversations/does-not-exist/stop"), &serde_json::json!({}))
            .await;
    asserts::status(status, StatusCode::NOT_FOUND);
    assert!(text.contains("Conversation not found"), "the 404 names the missing conversation: {text}");
}

#[tokio::test]
async fn stop_idle_conversation_is_409() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "generations").await;

    let (status, text) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/stop"), &serde_json::json!({})).await;
    asserts::status(status, StatusCode::CONFLICT);
    assert!(text.contains("no active generation for conversation"), "the 409 names the idle state: {text}");
}

#[tokio::test]
async fn stream_idle_conversation_is_409() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "generations").await;

    let (status, text) = get_json_status(&client, &format!("{base_url}/conversations/{conv_id}/stream")).await;
    asserts::status(status, StatusCode::CONFLICT);
    assert!(text.contains("no active generation for conversation"), "the 409 names the idle state: {text}");
}

#[tokio::test]
async fn stop_mid_flight_ends_the_generation_at_its_leaf() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "generations").await;

    let mut resp = send_hang_chat(&client, &base_url, &conv_id).await;
    let mut buf: Vec<u8> = Vec::new();

    let u_line = next_line(&mut resp, &mut buf).await.expect("the U line is relayed");
    assert_eq!(u_line["type"], "message", "line 1 is a relayed message line: {u_line}");
    assert_eq!(u_line["message"]["role"], "user", "line 1 is the U node: {u_line}");
    assert_eq!(u_line["seq"], 1, "the U node is seq 1: {u_line}");

    let started_line = next_line(&mut resp, &mut buf).await.expect("the started line is relayed");
    assert_eq!(started_line["type"], "status", "line 2 is a status line: {started_line}");
    assert_eq!(started_line["stage"], "started", "line 2 is the started stage: {started_line}");
    assert_eq!(started_line["seq"], 2, "the started line is seq 2: {started_line}");

    let (status, view) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&view, "/active_generation_seq", &serde_json::json!(2));

    let (status, text) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/stop"), &serde_json::json!({})).await;
    asserts::status(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&text).expect("the stop response is JSON"),
        serde_json::json!({ "status": "stopped", "conversation_id": conv_id }),
        "the stop response confirms the stop: {text}"
    );

    let stopped_line = next_line(&mut resp, &mut buf).await.expect("the stopped line is relayed");
    assert_eq!(stopped_line["type"], "stopped", "the terminal line is `stopped`: {stopped_line}");
    assert_eq!(stopped_line["seq"], 3, "the stopped line is seq 3: {stopped_line}");
    assert!(
        next_line(&mut resp, &mut buf).await.is_none(),
        "the stream ends after the stopped line (the channel closed on task exit)"
    );

    let (status, gen) = get_parsed(&client, &format!("{base_url}/generations")).await;
    asserts::status(status, StatusCode::OK);
    assert_eq!(
        gen,
        serde_json::json!({ "generations": [] }),
        "the generation is no longer active after the stop: {gen}"
    );

    let (status, view) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    asserts::status(status, StatusCode::OK);
    assert!(view["active_generation_seq"].is_null(), "the sync watermark is null after the generation ended: {view}");

    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("user").len(), 1, "U (unit 0) is committed");
    assert_eq!(tree.ids_by_role("assistant").len(), 0, "the aborted A round committed nothing");
    assert_eq!(tree.ids_by_role("tool_use").len(), 0, "no tool node is committed");
    assert_eq!(tree.ids_by_role("tool_result").len(), 0, "no result node is committed");
}

#[tokio::test]
async fn attach_replays_the_ring_and_survives_the_original_client_drop() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "generations").await;

    let mut resp = send_hang_chat(&client, &base_url, &conv_id).await;
    let mut buf: Vec<u8> = Vec::new();

    let u_line = next_line(&mut resp, &mut buf).await.expect("the U line is relayed");
    assert_eq!(u_line["type"], "message", "line 1 is a relayed message line: {u_line}");
    assert_eq!(u_line["message"]["role"], "user", "line 1 is the U node: {u_line}");
    assert_eq!(u_line["seq"], 1, "the U node is seq 1: {u_line}");

    let started_line = next_line(&mut resp, &mut buf).await.expect("the started line is relayed");
    assert_eq!(started_line["type"], "status", "line 2 is a status line: {started_line}");
    assert_eq!(started_line["stage"], "started", "line 2 is the started stage: {started_line}");
    assert_eq!(started_line["seq"], 2, "the started line is seq 2: {started_line}");

    let u_id = u_line["message"]["id"].as_str().expect("the relayed U carries its node id: {u_line}");
    let (status, gen) = get_parsed(&client, &format!("{base_url}/generations")).await;
    asserts::status(status, StatusCode::OK);
    assert_eq!(
        gen,
        serde_json::json!({ "generations": [{ "conversation_id": conv_id, "seq": 2, "anchor_node": u_id }] }),
        "the generation is listed at seq 2 mid-flight, anchored on the send's U: {gen}"
    );

    let attach_resp = client
        .get(format!("{base_url}/conversations/{conv_id}/stream"))
        .send()
        .await
        .expect("the attach request succeeds");
    asserts::status(attach_resp.status(), StatusCode::OK);
    let content_type = attach_resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    assert!(content_type.starts_with("application/x-ndjson"), "the attach stream is NDJSON: {content_type}");

    drop(resp);
    drop(buf);

    let mut attach = attach_resp;
    let mut abuf: Vec<u8> = Vec::new();
    let replay_u = next_line(&mut attach, &mut abuf).await.expect("the attach replays the U line");
    assert_eq!(replay_u["type"], "message", "the attach's first line is the replayed U: {replay_u}");
    assert_eq!(replay_u["message"]["role"], "user", "the replayed line is the U node: {replay_u}");
    assert_eq!(replay_u["seq"], 1, "the replayed U is seq 1: {replay_u}");

    let replay_started = next_line(&mut attach, &mut abuf).await.expect("the attach replays the started line");
    assert_eq!(replay_started["type"], "status", "the attach's second line is the replayed status: {replay_started}");
    assert_eq!(replay_started["stage"], "started", "the replayed status is the started stage: {replay_started}");
    assert_eq!(replay_started["seq"], 2, "the replayed status line is seq 2: {replay_started}");

    let live_a = next_line(&mut attach, &mut abuf).await.expect("the attach receives the live A line");
    assert_eq!(live_a["type"], "message", "the attach's third line is the live A: {live_a}");
    assert_eq!(live_a["message"]["role"], "assistant", "the live line is the A node: {live_a}");
    assert_eq!(live_a["seq"], 3, "the live A is seq 3: {live_a}");

    let final_line = next_line(&mut attach, &mut abuf).await.expect("the attach receives the final line");
    assert!(final_line.get("type").is_none(), "the final line is type-less (the completion marker): {final_line}");
    assert_eq!(final_line["seq"], 4, "the final line is seq 4: {final_line}");
    assert_eq!(final_line["conversation_id"], conv_id, "the final line's conversation_id matches: {final_line}");

    assert!(
        next_line(&mut attach, &mut abuf).await.is_none(),
        "the attach stream ends with the generation (the channel closed on task exit)"
    );

    let (status, gen) = get_parsed(&client, &format!("{base_url}/generations")).await;
    asserts::status(status, StatusCode::OK);
    assert_eq!(
        gen,
        serde_json::json!({ "generations": [] }),
        "the generation is no longer active after completion: {gen}"
    );

    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("user").len(), 1, "U is committed");
    assert_eq!(
        tree.ids_by_role("assistant").len(),
        1,
        "A is committed — the run completed despite the original client's disconnect"
    );
}

/// A second generation for the same conversation is a 409 Conflict from the
/// registry. The public-API route to the guard is a second `branch` while the
/// first branch is in flight: branch has no leaf check, whereas a second
/// `chat` 400s at the leaf check first (chat.rs is_leaf + leaf-assistant
/// checks run before the registry insert; branching.rs has no such check).
#[tokio::test]
async fn second_branch_while_generation_active_is_409() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "generations").await;

    let chat_lines = crate::testkit::post_run_stream(
        &client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": mock::hang(),
            "model_id": "mock-chat-v1",
        }),
    )
    .await;
    let final_line =
        chat_lines.iter().find(|line| line.get("type").is_none()).expect("the chat completes with a final line");
    let head_id = final_line["assistant_message_id"].as_str().expect("the final line carries the head A id");
    let run_id = format!("r_{head_id}");

    let branch_body = serde_json::json!({
        "run_id": run_id,
        "branch_viewed_child_variant": final_line["branch_viewed_child_variant"],
    });
    let mut first_branch = client
        .post(format!("{base_url}/conversations/{conv_id}/branch"))
        .header("content-type", "application/json")
        .body(branch_body.to_string())
        .send()
        .await
        .expect("the first branch request succeeds");
    asserts::status(first_branch.status(), StatusCode::OK);

    let (status, text) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/branch"), &branch_body).await;
    asserts::status(status, StatusCode::CONFLICT);
    assert!(text.contains("a generation is already active"), "the 409 names the double-spawn state: {text}");

    let mut bbuf: Vec<u8> = Vec::new();
    let started_line = next_line(&mut first_branch, &mut bbuf).await.expect("the first branch relays its started line");
    assert_eq!(started_line["type"], "status", "the first branch's line 1 is the status line: {started_line}");
    assert_eq!(started_line["stage"], "started", "the first branch's status line is the started stage: {started_line}");
    assert_eq!(started_line["seq"], 1, "the started line is seq 1: {started_line}");
    let head_line = next_line(&mut first_branch, &mut bbuf).await.expect("the first branch relays its head A");
    assert_eq!(head_line["type"], "message", "the first branch's line 2 is the head A: {head_line}");
    assert_eq!(head_line["message"]["role"], "assistant", "the head is an assistant node: {head_line}");
    assert_eq!(head_line["seq"], 2, "the head A is seq 2: {head_line}");
    let branch_final = next_line(&mut first_branch, &mut bbuf).await.expect("the first branch's final line");
    assert!(branch_final.get("type").is_none(), "the first branch's final line is type-less: {branch_final}");
    assert_eq!(branch_final["seq"], 3, "the first branch's final line is seq 3: {branch_final}");
    assert!(
        next_line(&mut first_branch, &mut bbuf).await.is_none(),
        "the first branch's stream ends with the generation"
    );

    let (status, gen) = get_parsed(&client, &format!("{base_url}/generations")).await;
    asserts::status(status, StatusCode::OK);
    assert_eq!(
        gen,
        serde_json::json!({ "generations": [] }),
        "the generation is no longer active after the branch completes: {gen}"
    );
}

#[tokio::test]
async fn guard_stops_inflight_generation_and_leaves_no_orphan() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, guard) = seed_conversation(&pool, "generations").await;

    let mut resp = send_hang_chat(&client, &base_url, &conv_id).await;
    let mut buf: Vec<u8> = Vec::new();
    let u_line = next_line(&mut resp, &mut buf).await.expect("the U line is relayed");
    assert_eq!(u_line["seq"], 1, "mid-flight: the U node is seq 1: {u_line}");

    drop(resp);
    drop(buf);

    drop(guard);

    let orphan: i64 = sqlx::query_scalar!("SELECT COUNT(*) FROM conversations WHERE id = ?", &conv_id)
        .fetch_one(&pool)
        .await
        .expect("count the orphan conversation");
    assert_eq!(
        orphan, 0,
        "no orphan conversation remains after the guard stops the in-flight generation and deletes the conversation"
    );
}

fn bvcv_map(u_id: &str) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    m.insert(u_id.to_string(), serde_json::json!(1));
    serde_json::Value::Object(m)
}

#[tokio::test]
async fn status_started_line_is_seqd_between_u_and_head() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;
    let (conv_id, _guard) = seed_conversation(&pool, "generations").await;

    let lines = crate::testkit::post_run_stream(
        &forest.client,
        &format!("{}/", forest.base_url),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": "hello",
            "model_id": "mock-chat-v1",
        }),
    )
    .await;

    assert_eq!(lines.len(), 4, "exactly 4 lines (U, status, A + final): {lines:?}");

    assert_eq!(lines[0]["type"], "message", "line 0 is a relayed message line: {lines:?}");
    assert_eq!(lines[0]["message"]["role"], "user", "line 0 is the U: {lines:?}");
    assert_eq!(lines[0]["seq"], 1, "the U is seq 1: {lines:?}");

    assert_eq!(lines[1]["type"], "status", "line 1 is the status line: {lines:?}");
    assert_eq!(lines[1]["stage"], "started", "line 1 is the started stage: {lines:?}");
    assert_eq!(lines[1]["seq"], 2, "the status line is seq 2: {lines:?}");

    assert_eq!(lines[2]["type"], "message", "line 2 is a relayed message line: {lines:?}");
    assert_eq!(lines[2]["message"]["role"], "assistant", "line 2 is the head A: {lines:?}");
    assert_eq!(lines[2]["seq"], 3, "the head A is seq 3: {lines:?}");

    assert!(lines[3].get("type").is_none(), "line 3 is the final (type-less) line: {lines:?}");
    assert_eq!(lines[3]["seq"], 4, "the final line is seq 4: {lines:?}");

    assert!(
        lines[0]["seq"].as_u64() < lines[1]["seq"].as_u64() && lines[1]["seq"].as_u64() < lines[2]["seq"].as_u64(),
        "the status line's seq (2) is strictly between the U's (1) and the head A's (3): {lines:?}"
    );
}

#[tokio::test]
async fn status_line_recurs_once_per_round_before_its_content() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;
    let (conv_id, _guard) = seed_conversation(&pool, "generations").await;

    let lines = crate::testkit::post_run_stream(
        &forest.client,
        &format!("{}/", forest.base_url),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": mock::native_tool(None),
            "model_id": "mock-chat-v1",
            "tools": ["query_sql"],
        }),
    )
    .await;

    assert_eq!(lines.len(), 7, "exactly 7 lines (U, st, C, R, st, A + final): {lines:?}");

    assert_eq!(lines[0]["type"], "message", "line 0 is the U: {lines:?}");
    assert_eq!(lines[0]["message"]["role"], "user", "line 0 is the U: {lines:?}");
    assert_eq!(lines[1]["type"], "status", "line 1 is the round-1 status: {lines:?}");
    assert_eq!(lines[2]["type"], "message", "line 2 is the C: {lines:?}");
    assert_eq!(lines[2]["message"]["role"], "tool_use", "line 2 is the C (round 1's content): {lines:?}");
    assert_eq!(lines[3]["type"], "message", "line 3 is the R: {lines:?}");
    assert_eq!(lines[3]["message"]["role"], "tool_result", "line 3 is the R: {lines:?}");
    assert_eq!(lines[4]["type"], "status", "line 4 is the round-2 status: {lines:?}");
    assert_eq!(lines[5]["type"], "message", "line 5 is the A: {lines:?}");
    assert_eq!(lines[5]["message"]["role"], "assistant", "line 5 is the A (round 2's content): {lines:?}");
    assert!(lines[6].get("type").is_none(), "line 6 is the final (type-less) line: {lines:?}");

    let status_lines: Vec<&serde_json::Value> = lines.iter().filter(|l| l["type"] == "status").collect();
    assert_eq!(status_lines.len(), 2, "exactly one status line per LLM round (2 rounds): {lines:?}");
    for st in &status_lines {
        assert_eq!(st["stage"], "started", "every status line is the started stage: {st}");
    }

    assert!(lines[1]["seq"].as_u64() < lines[2]["seq"].as_u64(), "the round-1 status precedes the C: {lines:?}");
    assert!(lines[4]["seq"].as_u64() < lines[5]["seq"].as_u64(), "the round-2 status precedes the A: {lines:?}");
    assert!(
        lines[1]["seq"].as_u64() < lines[4]["seq"].as_u64(),
        "the status lines are monotonic across rounds: {lines:?}"
    );
}

/// The continue path owns a generation too — all paths start it through call_llm → send_started (llm/mod.rs).
#[tokio::test]
async fn continue_path_emits_status_before_continued_head() {
    let forest = Forest::fresh().await;

    let spec = TreeSpec::new("generations_continue_status")
        .root_user(mock::ask_calibration(None))
        .root_tools(["ask_calibration"])
        .root_assy("ignored — the mock decides");
    let forest = forest.grow(spec).await;
    let tree = forest.first_tree();
    let conv_id = tree.conversation_id.clone();
    let u_id = tree.sole_id("user");
    let head_id = tree.sole_head_id("tool_use");

    // A module-UNIQUE answer so the cleanup below finds + deletes exactly this row (it searches by question + answer).
    const ANSWER: &str = "status-line continue probe (generations module)";
    let continue_body = serde_json::json!({
        "run_id": format!("r_{head_id}"),
        "tools": ["ask_calibration"],
        "answers": [{ "tool_use_id": "mock_tu_1", "content": ANSWER }],
        "branch_viewed_child_variant": bvcv_map(&u_id),
    });
    let lines = crate::testkit::post_run_stream(
        &forest.client,
        &format!("{}/conversations/{}/continue", forest.base_url, conv_id),
        &continue_body,
    )
    .await;

    assert_eq!(lines.len(), 4, "the continue yields 4 lines (R, status, A + final): {lines:?}");

    assert_eq!(lines[0]["type"], "message", "line 0 is a relayed message line: {lines:?}");
    assert_eq!(lines[0]["message"]["role"], "tool_result", "line 0 is the R (the answer): {lines:?}");
    assert_eq!(lines[0]["seq"], 1, "the R is seq 1: {lines:?}");

    assert_eq!(lines[1]["type"], "status", "line 1 is the status line: {lines:?}");
    assert_eq!(lines[1]["stage"], "started", "line 1 is the started stage: {lines:?}");
    assert_eq!(lines[1]["seq"], 2, "the status line is seq 2: {lines:?}");

    assert_eq!(lines[2]["type"], "message", "line 2 is a relayed message line: {lines:?}");
    assert_eq!(lines[2]["message"]["role"], "assistant", "line 2 is the continued head A: {lines:?}");
    assert_eq!(lines[2]["seq"], 3, "the continued head A is seq 3: {lines:?}");

    assert!(lines[3].get("type").is_none(), "line 3 is the final (type-less) line: {lines:?}");
    assert_eq!(lines[3]["seq"], 4, "the final line is seq 4: {lines:?}");
    assert!(lines[3]["reply"].is_string(), "the continue completes with a reply: {lines:?}");

    assert!(
        lines[1]["seq"].as_u64() < lines[2]["seq"].as_u64(),
        "the status line precedes the continued head A: {lines:?}"
    );

    const MOCK_QUESTION: &str = "mock calibration question (pause 1/1 of the run)";
    let (status, list) = get_parsed(&forest.client, &format!("{}/calibration/questions", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    let row_id = list
        .as_array()
        .expect("the library list is an array: {list}")
        .iter()
        .find(|row| row["question"] == MOCK_QUESTION && row["answer"] == ANSWER)
        .expect("the test's recorded row exists: {list}")["id"]
        .as_str()
        .expect("the row has an id: {list}")
        .to_string();
    let (status, _) = delete_json_status(
        &forest.client,
        &format!("{}/calibration/questions/{}", forest.base_url, row_id),
        &serde_json::json!({}),
    )
    .await;
    asserts::status(status, StatusCode::OK);
}

#[tokio::test]
async fn attach_replays_the_status_line_with_zero_content() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "generations").await;

    let mut resp = send_hang_chat(&client, &base_url, &conv_id).await;
    let mut buf: Vec<u8> = Vec::new();

    let u_line = next_line(&mut resp, &mut buf).await.expect("the U line is relayed");
    assert_eq!(u_line["seq"], 1, "the U is seq 1: {u_line}");
    let started_line = next_line(&mut resp, &mut buf).await.expect("the started line is relayed");
    assert_eq!(started_line["seq"], 2, "the started line is seq 2: {started_line}");

    let attach_resp = client
        .get(format!("{base_url}/conversations/{conv_id}/stream"))
        .send()
        .await
        .expect("the attach request succeeds");
    asserts::status(attach_resp.status(), StatusCode::OK);

    let mut attach = attach_resp;
    let mut abuf: Vec<u8> = Vec::new();

    let replay_u = next_line(&mut attach, &mut abuf).await.expect("the attach replays the U line");
    assert_eq!(replay_u["type"], "message", "the attach's first line is the replayed U: {replay_u}");
    assert_eq!(replay_u["message"]["role"], "user", "the replayed line is the U: {replay_u}");
    assert_eq!(replay_u["seq"], 1, "the replayed U is seq 1: {replay_u}");

    let replay_started = next_line(&mut attach, &mut abuf).await.expect("the attach replays the status line");
    assert_eq!(replay_started["type"], "status", "the attach's second line is the replayed status: {replay_started}");
    assert_eq!(replay_started["stage"], "started", "the replayed status is the started stage: {replay_started}");
    assert_eq!(replay_started["seq"], 2, "the replayed status line is seq 2: {replay_started}");

    let u_id = u_line["message"]["id"].as_str().expect("the relayed U carries its node id: {u_line}");
    let (status, gen) = get_parsed(&client, &format!("{base_url}/generations")).await;
    asserts::status(status, StatusCode::OK);
    assert_eq!(
        gen,
        serde_json::json!({ "generations": [{ "conversation_id": conv_id, "seq": 2, "anchor_node": u_id }] }),
        "the watermark is exactly 2 (U + status — zero content lines beyond the U), anchored on the send's U: {gen}"
    );

    let live_a = next_line(&mut attach, &mut abuf).await.expect("the attach receives the live A line");
    assert_eq!(live_a["type"], "message", "the attach's third line is the live A: {live_a}");
    assert_eq!(live_a["message"]["role"], "assistant", "the live line is the A node: {live_a}");
    assert_eq!(live_a["seq"], 3, "the live A is seq 3: {live_a}");
    let final_line = next_line(&mut attach, &mut abuf).await.expect("the attach receives the final line");
    assert!(final_line.get("type").is_none(), "the final line is type-less: {final_line}");
    assert_eq!(final_line["seq"], 4, "the final line is seq 4: {final_line}");
    assert!(next_line(&mut attach, &mut abuf).await.is_none(), "the attach stream ends with the generation");
}

#[tokio::test]
async fn provider_error_still_terminates_with_error_after_started() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "generations").await;

    let lines = crate::testkit::post_run_stream(
        &client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": mock::error(),
            "model_id": "mock-chat-v1",
        }),
    )
    .await;

    assert_eq!(lines.len(), 3, "exactly 3 lines (U, status + error — no final): {lines:?}");

    assert_eq!(lines[0]["type"], "message", "line 0 is a relayed message line: {lines:?}");
    assert_eq!(lines[0]["message"]["role"], "user", "line 0 is the U: {lines:?}");
    assert_eq!(lines[0]["seq"], 1, "the U is seq 1: {lines:?}");

    assert_eq!(lines[1]["type"], "status", "line 1 is the started ping (it fired before the failure): {lines:?}");
    assert_eq!(lines[1]["stage"], "started", "line 1 is the started stage: {lines:?}");
    assert_eq!(lines[1]["seq"], 2, "the started ping is seq 2: {lines:?}");
    assert_eq!(lines[2]["type"], "error", "line 2 is the terminal error line: {lines:?}");
    assert_eq!(lines[2]["seq"], 3, "the error line is seq 3: {lines:?}");
    let error_text = lines[2]["error"].as_str().expect("the error line carries the raw detail: {lines:?}");
    assert!(
        error_text.contains("mock provider error"),
        "the error names the mock seam (raw detail, never obfuscated): {error_text}"
    );

    assert_eq!(lines[2]["conversation_id"], conv_id, "the in-stream error line carries the conversation id: {lines:?}");

    assert!(
        !lines.iter().any(|l| l.get("type").is_none()),
        "no final line after a provider error (the ping did not swallow it): {lines:?}"
    );

    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("user").len(), 1, "U (unit 0) is committed");
    assert_eq!(tree.ids_by_role("assistant").len(), 0, "no A committed");
    assert_eq!(tree.ids_by_role("tool_use").len(), 0, "no tool node committed");
}

#[tokio::test]
async fn provider_error_on_new_chat_error_line_carries_minted_id() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let lines = crate::testkit::post_run_stream(
        &client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": null,
            "message": mock::error(),
            "model_id": "mock-chat-v1",
        }),
    )
    .await;

    assert_eq!(lines.len(), 3, "exactly 3 lines (U, status + error — no final): {lines:?}");
    assert_eq!(lines[0]["type"], "message", "line 0 is the U: {lines:?}");
    assert_eq!(lines[0]["message"]["role"], "user", "line 0 is a user node: {lines:?}");
    assert_eq!(lines[1]["type"], "status", "line 1 is the started ping: {lines:?}");
    assert_eq!(lines[1]["stage"], "started", "line 1 is the started stage: {lines:?}");
    assert_eq!(lines[2]["type"], "error", "line 2 is the terminal error line: {lines:?}");
    assert!(!lines.iter().any(|l| l.get("type").is_none()), "no final line after a provider error: {lines:?}");

    let minted = lines[2]["conversation_id"]
        .as_str()
        .unwrap_or_else(|| panic!(
            "the in-stream error line must carry the minted conversation id (the client keys its U11 record off it): {lines:?}"
        ));
    assert!(!minted.is_empty(), "the minted id is non-empty: {lines:?}");

    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(minted);

    let (status, conv) = get_parsed(&client, &format!("{base_url}/conversations/{minted}")).await;
    asserts::status(status, StatusCode::OK);
    let messages = conv["messages"].as_array().expect("the minted conversation carries its messages");
    assert_eq!(messages.len(), 1, "exactly the U committed (no A, no tool node): {conv}");
    assert_eq!(messages[0]["role"], "user", "the committed node is the U: {conv}");
}

#[tokio::test]
async fn status_line_creates_no_db_row() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;
    let (conv_id, _guard) = seed_conversation(&pool, "generations").await;

    let lines = crate::testkit::post_run_stream(
        &forest.client,
        &format!("{}/", forest.base_url),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": "hello",
            "model_id": "mock-chat-v1",
        }),
    )
    .await;

    assert!(
        lines.iter().any(|l| l["type"] == "status" && l["stage"] == "started"),
        "the status/started line is relayed: {lines:?}"
    );
    assert!(lines.iter().any(|l| l.get("type").is_none()), "the run completed: {lines:?}");

    let tree = Tree::from_api(&forest.client, &forest.base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.count(), 2, "exactly two rows (U + A) — the status line created no DB row");
    assert_eq!(tree.ids_by_role("user").len(), 1, "U");
    assert_eq!(tree.ids_by_role("assistant").len(), 1, "A");
    assert_eq!(tree.ids_by_role("synthetic").len(), 0, "no synthetic row");
    assert_eq!(tree.ids_by_role("tool_use").len(), 0, "no tool node");
    assert_eq!(tree.ids_by_role("tool_result").len(), 0, "no result node");
}
