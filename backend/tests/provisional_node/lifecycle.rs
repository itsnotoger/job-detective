//! The quiet-branch provisional lifecycle: the `status`/`started` line carries
//! the full provisional row, the mid-generation GET carries the provisional
//! head, promotion commits the same id on completion, and a stop rolls the row
//! back — re-packing the branch point's bvcv to the source, not the max
//! survivor.
use super::*;

/// A quiet branch's `status`/`started` line carries the provisional node — the
/// full persisted row (the load shape) with the FINAL identity — and the run's
/// completion PROMOTES it: the relayed head A (the same id, the quiet-branch
/// id-match) and the view-GET both report `provisional: false`.
#[tokio::test]
async fn branch_status_line_carries_the_provisional_node_and_promotes_on_completion() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = ConvGuard::new();
    guard.track(&conv_id);

    // A quiet U→A chat ("hello", no hang): U (variant 0) + head A (variant 1).
    // The final line carries the head A id and the post-chat bvcv { U_id: 1 }.
    let chat_lines = post_run_stream(
        &client,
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
    let head_id =
        chat_final["assistant_message_id"].as_str().expect("the chat final line carries the head A id: {chat_final}");
    let run_id = format!("r_{head_id}");
    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    let u_ids = tree.ids_by_role("user");
    let [u_id] = u_ids.as_slice() else { panic!("expected exactly one user node, got {u_ids:?}") };

    // Branch the run (a QUIET branch: the U message is "hello", no staleness).
    // The branch re-runs the run; its provisional node is persisted at run
    // start and carried on the status/started line. The branch body uses the
    // chat's authoritative post-chat bvcv (an empty {} is a navigation
    // mismatch — the branch validates the navigation state).
    let branch_body = serde_json::json!({
        "run_id": run_id,
        "branch_viewed_child_variant": chat_final["branch_viewed_child_variant"],
    });
    let branch_lines =
        post_run_stream(&client, &format!("{base_url}/conversations/{conv_id}/branch"), &branch_body).await;
    assert_eq!(branch_lines.len(), 3, "exactly 3 lines (status, head A + final): {branch_lines:?}");

    // Line 0: the status/started line (seq 1) carries the provisional node —
    // the FULL persisted row (the load shape), with the FINAL identity.
    let status_line = &branch_lines[0];
    assert_eq!(status_line["type"], "status", "line 0 is the status line: {status_line}");
    assert_eq!(status_line["stage"], "started", "line 0 is the started stage: {status_line}");
    assert_eq!(status_line["seq"], 1, "the status line is seq 1: {status_line}");
    let node = &status_line["node"];
    assert!(node.is_object(), "the status line carries the provisional node: {status_line}");
    let node_id = node["id"].as_str().expect("the provisional node's id: {node}");
    assert_eq!(node["provisional"], true, "the provisional node is flagged: {node}");
    assert_eq!(node["role"], "assistant", "a quiet branch's provisional node is the head slot (assistant): {node}");
    assert_eq!(
        node["parent_message_id"],
        u_id.to_string(),
        "the provisional node hangs off the U (the branch point): {node}"
    );
    assert_eq!(node["variant"], 2, "the provisional node is the next variant under the U (2): {node}");
    // The provisional node carries the NEW branch run's run_id — a FRESH id
    // (`r_` + its own id, the pre-generated head id), NOT the branched run's id
    // (`run_id` above is the run being branched; the branch mints a new run).
    // Quiet-branch id-match: the provisional node id IS that head id.
    assert_eq!(
        node["run_id"],
        format!("r_{node_id}"),
        "the provisional node carries the new branch run's run_id (r_<its own id>): {node}"
    );

    // Line 1: the promoted head A (seq 2) — the SAME id as the provisional node
    // (the quiet-branch id-match: provisional id == final head id), and its
    // flag is CLEARED (promotion).
    let head_line = &branch_lines[1];
    assert_eq!(head_line["type"], "message", "line 1 is a relayed message line: {head_line}");
    assert_eq!(head_line["message"]["role"], "assistant", "line 1 is the head A: {head_line}");
    assert_eq!(head_line["seq"], 2, "the head A is seq 2: {head_line}");
    assert_eq!(
        head_line["message"]["id"], node["id"],
        "the id-match: the promoted head's id == the provisional node's id: {head_line} vs {node}"
    );
    assert_eq!(
        head_line["message"]["provisional"], false,
        "promotion clears the provisional flag on the relayed head: {head_line}"
    );

    // Line 2: the type-less final (seq 3) — the BranchResponse.
    let branch_final = &branch_lines[2];
    assert!(branch_final.get("type").is_none(), "line 2 is the final (type-less) line: {branch_final}");
    assert_eq!(branch_final["seq"], 3, "the final line is seq 3: {branch_final}");
    assert_eq!(
        branch_final["variant"], 2,
        "the branch final line carries the new branch's variant (2): {branch_final}"
    );
    assert_eq!(
        branch_final["assistant_message_id"], node["id"],
        "the branch head id == the provisional node's id: {branch_final} vs {node}"
    );

    // The node is PROMOTED in the DB (the flag is cleared): the frontend's
    // view-GET sees provisional=false on the head.
    let (status, view) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    asserts::status(status, StatusCode::OK);
    let head_node = view["messages"]
        .as_array()
        .expect("the view carries the messages: {view}")
        .iter()
        .find(|m| m["id"] == node["id"])
        .expect("the head node is in the view: {view}");
    assert_eq!(head_node["provisional"], false, "the head is promoted (provisional=false) in the view: {head_node}");
    assert_eq!(head_node["variant"], 2, "the head is variant 2 in the view: {head_node}");
}

/// Plan 0125 Inc 2 — the WIRE CONTRACT the frontend's attach-path fix relies on:
/// the quiet-branch provisional→promoted SAME-ID in-place UPDATE. A GET snapshot
/// taken DURING the first LLM round (the provisional is committed but NOT yet
/// promoted — the 0125 reload window) carries the provisional node in the head
/// slot (an EMPTY assistant row, provisional flag set), and the post-promotion
/// `message` line for the head RE-COMMITS the SAME id with the FINAL (promoted)
/// content and the provisional flag CLEARED. The relayed line therefore re-commits
/// an already-known id with the newer form — exactly the shape the frontend's
/// `seq > seqWatermark`-only application (plan 0125) depends on.
///
/// Determinism: `[MOCK_HANG]` (via `start_mid_flight_branch`) widens the first
/// round to a 3s LLM window, and reading the branch's status line places the test
/// deterministically mid-flight (the provisional persist precedes the status line,
/// which precedes the LLM call's 3s window). A GET landing in that window is
/// therefore GUARANTEED to snapshot [provisional committed, promotion not yet
/// committed] — no timing race. The promotion commit, and the relay of the head
/// line, happen only after the 3s window (relay-after-commit, plan 0125 Q1).
#[tokio::test]
async fn mid_generation_get_carries_the_provisional_head_and_promotion_recommits_the_same_id() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = ConvGuard::new();
    guard.track(&conv_id);

    // Mid-flight: a QUIET branch whose provisional node (the head slot, an empty
    // assistant row) is persisted but NOT yet promoted (the branch's [MOCK_HANG]
    // LLM is in its 3s window). Reading the status line placed the test here
    // deterministically (the persist precedes the status line, which precedes the
    // LLM call's 3s window).
    let mut mf = start_mid_flight_branch(&client, &pool, &conv_id, &base_url).await;

    // (a) A GET snapshot taken DURING the first round (provisional committed,
    //     NOT yet promoted) carries the provisional node in the head slot: an
    //     EMPTY assistant row with the provisional flag set, matching the status
    //     line's identity. The generation is still active (the snapshot is a true
    //     mid-generation reload — the 0125 window), not an idle conv.
    let (status, view) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    asserts::status(status, StatusCode::OK);
    assert!(
        view["active_generation_seq"].is_u64(),
        "the mid-flight snapshot reports an ACTIVE generation (the 0125 reload window), not idle: {view}"
    );
    let provisional = view["messages"]
        .as_array()
        .expect("the view carries the messages: {view}")
        .iter()
        .find(|m| m["id"].as_str() == Some(mf.node_id.as_str()))
        .unwrap_or_else(|| panic!("the mid-flight snapshot carries the provisional node: {view}"));
    assert_eq!(
        provisional["role"].as_str(),
        Some("assistant"),
        "the provisional node is the head slot (assistant) in the snapshot: {provisional}"
    );
    assert_eq!(
        provisional["provisional"], true,
        "the provisional node is FLAGGED in the mid-flight snapshot: {provisional}"
    );
    assert!(
        provisional["content"].as_array().is_some_and(|a| a.is_empty()),
        "the provisional node is EMPTY (no final content yet) in the snapshot: {provisional}"
    );
    // The snapshot's provisional node matches the status line's identity (the GET
    // and the status line agree on the head slot's identity: parent, variant, run).
    assert_eq!(
        provisional["parent_message_id"].as_str(),
        Some(mf.u_id.as_str()),
        "the provisional node hangs off the U (the branch point) in the snapshot: {provisional}"
    );
    assert_eq!(
        provisional["variant"].as_i64(),
        Some(mf.variant),
        "the provisional node is the head-slot variant in the snapshot: {provisional}"
    );
    assert_eq!(
        provisional["run_id"].as_str(),
        Some(mf.run_id.as_str()),
        "the provisional node carries the branch run's run_id in the snapshot: {provisional}"
    );

    // (b) The post-promotion `message` line for the head RE-COMMITS the SAME id
    //     (the quiet-branch id-match) with the FINAL (promoted) content and the
    //     provisional flag CLEARED. The relay happens only AFTER the promotion
    //     commit (relay-after-commit, plan 0125 Q1), so the line carries the
    //     NEWER form of the already-known id.
    let head_line = next_line(&mut mf.resp, &mut mf.buf).await.expect("the promoted head is relayed");
    assert_eq!(head_line["type"].as_str(), Some("message"), "the head is a relayed message line: {head_line}");
    assert_eq!(
        head_line["message"]["id"].as_str(),
        Some(mf.node_id.as_str()),
        "the WIRE CONTRACT: the promoted head's id == the provisional node's id (the same-id in-place update): {head_line} vs {node_id}",
        node_id = mf.node_id
    );
    assert_eq!(
        head_line["message"]["provisional"], false,
        "promotion CLEARS the provisional flag on the relayed head: {head_line}"
    );
    assert_eq!(head_line["message"]["role"].as_str(), Some("assistant"), "the promoted head is assistant: {head_line}");
    assert!(
        head_line["message"]["content"].as_array().is_some_and(|a| !a.is_empty()),
        "the relayed head carries the FINAL (non-empty) content, not the empty provisional: {head_line}"
    );

    // The final (type-less) line completes the branch, carrying the SAME head id
    // (== the provisional node's id).
    let final_line = next_line(&mut mf.resp, &mut mf.buf).await.expect("the final BranchResponse is relayed");
    assert!(final_line.get("type").is_none(), "the final line is type-less: {final_line}");
    assert_eq!(
        final_line["assistant_message_id"].as_str(),
        Some(mf.node_id.as_str()),
        "the final line carries the head id (== the provisional node's id): {final_line} vs {node_id}",
        node_id = mf.node_id
    );
    assert!(next_line(&mut mf.resp, &mut mf.buf).await.is_none(), "the stream ends after the final line");

    // DB consistency: the promoted head (the SAME id) is committed with the FINAL
    // content and the flag CLEARED — the relayed line matches the DB.
    let (status, view) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    asserts::status(status, StatusCode::OK);
    let head_node = view["messages"]
        .as_array()
        .expect("the view carries the messages: {view}")
        .iter()
        .find(|m| m["id"].as_str() == Some(mf.node_id.as_str()))
        .expect("the head node is in the view: {view}");
    assert_eq!(head_node["provisional"], false, "the head is promoted (provisional=false) in the DB: {head_node}");
    assert!(
        head_node["content"].as_array().is_some_and(|a| !a.is_empty()),
        "the head carries the FINAL content in the DB: {head_node}"
    );
}

/// A stop landing in the branch's mid-flight LLM window rolls the provisional
/// node back: the row is DELETED, the branch point's (the U's) stored bvcv
/// clamps to the max surviving child (the chat head A at variant 1), and the
/// net node count is unchanged — a provisional that never promoted leaves no
/// residue.
#[tokio::test]
async fn branch_provisional_node_rolls_back_on_stop() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = ConvGuard::new();
    guard.track(&conv_id);

    // A chat [MOCK_HANG] completes to a single A after its 3s LLM window. The
    // final line carries the head A id and the post-chat bvcv { U_id: 1 }.
    let chat_lines = post_run_stream(
        &client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": "[MOCK_HANG]",
            "model_id": "mock-chat-v1",
        }),
    )
    .await;
    let chat_final = chat_lines
        .iter()
        .find(|l| l.get("type").is_none())
        .expect("the chat completes with a final line: {chat_lines:?}");
    let head_id =
        chat_final["assistant_message_id"].as_str().expect("the chat final line carries the head A id: {chat_final}");
    let run_id = format!("r_{head_id}");
    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    let u_ids = tree.ids_by_role("user");
    let [u_id] = u_ids.as_slice() else { panic!("expected exactly one user node, got {u_ids:?}") };

    // Branch the run (re-runs the [MOCK_HANG] U, so the branch's LLM call hangs
    // 3s — the mid-flight window). The branch's provisional node is persisted
    // at run start and carried on the status/started line.
    let branch_body = serde_json::json!({
        "run_id": run_id,
        "branch_viewed_child_variant": chat_final["branch_viewed_child_variant"],
    });
    let mut branch = client
        .post(format!("{base_url}/conversations/{conv_id}/branch"))
        .header("content-type", "application/json")
        .body(branch_body.to_string())
        .send()
        .await
        .expect("the branch request succeeds");
    asserts::status(branch.status(), StatusCode::OK);
    let mut buf: Vec<u8> = Vec::new();

    // Line 0: the status/started line (seq 1) carries the provisional node.
    // Reading it places the test deterministically mid-flight (the [MOCK_HANG]
    // LLM window), with the provisional node ALREADY persisted at run start
    // (the persist precedes the spawn, which precedes the status line).
    let status_line = next_line(&mut branch, &mut buf).await.expect("the branch relays its status line");
    assert_eq!(status_line["type"], "status", "line 0 is the status line: {status_line}");
    assert_eq!(status_line["stage"], "started", "line 0 is the started stage: {status_line}");
    assert_eq!(status_line["seq"], 1, "the status line is seq 1: {status_line}");
    let node_id = status_line["node"]["id"]
        .as_str()
        .expect("the status line carries the provisional node's id: {status_line}")
        .to_string();
    assert_eq!(status_line["node"]["provisional"], true, "the provisional node is flagged: {status_line}");

    // The provisional node is in the DB (persisted at run start).
    let provisional_count: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ? AND provisional = 1", &node_id)
            .fetch_one(&pool)
            .await
            .expect("the provisional count query runs");
    assert_eq!(provisional_count, 1, "the provisional node is persisted mid-flight: {node_id}");

    // Stop the in-flight branch: the run task's Stopped arm rolls back the
    // provisional node (deletes it + clamps the branch point's bvcv) BEFORE
    // the terminal `stopped` line — so a post-terminal sync sees the rolled-back
    // tree (deterministic ordering).
    let (status, text) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/stop"), &serde_json::json!({})).await;
    asserts::status(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&text).expect("the stop response is JSON"),
        serde_json::json!({ "status": "stopped", "conversation_id": conv_id }),
        "the stop response confirms the stop: {text}"
    );

    // The terminal `stopped` line is emitted, then the stream ends (the channel
    // closes on task exit — the guard dropped, the registry entry removed).
    let stopped_line = next_line(&mut branch, &mut buf).await.expect("the stopped line is relayed");
    assert_eq!(stopped_line["type"], "stopped", "the terminal line is `stopped`: {stopped_line}");
    assert!(
        next_line(&mut branch, &mut buf).await.is_none(),
        "the stream ends after the stopped line (the channel closed on task exit)"
    );

    // The rollback DELETED the provisional node (it never promoted).
    let remaining: i64 = sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ?", &node_id)
        .fetch_one(&pool)
        .await
        .expect("the remaining-count query runs");
    assert_eq!(remaining, 0, "the provisional node is deleted after the rollback: {node_id}");

    // The branch point's (the U's) stored bvcv is CLAMPED to the max surviving
    // child: at run start it was re-pointed to the provisional's variant (2);
    // the rollback re-packs it to the max survivor (the chat head A at 1).
    let u_bvcv: i64 =
        sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?", u_id)
            .fetch_one(&pool)
            .await
            .expect("the U's bvcv query runs");
    assert_eq!(u_bvcv, 1, "the U's stored bvcv clamps to the max survivor (1) after the rollback: {u_bvcv}");

    // The net node count is UNCHANGED by the stopped branch (the rollback
    // deletes the provisional): U (v0) + the chat head A (v1) = 2 nodes.
    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("user").len(), 1, "U is committed");
    assert_eq!(
        tree.ids_by_role("assistant").len(),
        1,
        "only the chat head A is committed (the provisional was rolled back)"
    );
    assert_eq!(tree.ids_by_role("synthetic").len(), 0, "no synthetic row (a quiet branch)");
    assert_eq!(tree.ids_by_role("tool_use").len(), 0, "no tool node is committed");
    assert_eq!(tree.ids_by_role("tool_result").len(), 0, "no result node is committed");
}

/// Plan 0123 Inc 6 (X7): a stop landing in the branch's mid-flight LLM window,
/// while the user still views the SOURCE sibling (the non-max child viewed
/// before branching), re-packs the branch point's stored bvcv to the SOURCE —
/// NOT the max surviving sibling. The provisional node's `source_variant` (the
/// payload bvcv at the branch point at run start) is the re-pack target.
///
/// Setup: U → A_1 (v1) → (branch) → A_2 (v2). The branch point U then has two
/// children (A_1 v1, A_2 v2); the max survivor is A_2 (v2). The user navigates
/// to A_1 (the non-max sibling, client bvcv `{ U: 1 }`) and branches the run
/// `r_<A_1>` AGAIN — the branch persists a provisional node A_3 (v3) with
/// `source_variant = 1` (the payload bvcv[U] at run start — the user was
/// viewing A_1) and re-points the U's stored bvcv to 3. Stopping the branch
/// rolls back A_3 and re-packs the U's stored bvcv to `source_variant` (1) —
/// NOT the max survivor (2). Pre-fix this would land on 2 (the max-surviving
/// clamp), so the final assertion discriminates.
#[tokio::test]
async fn rollback_repacks_to_the_source_not_the_max_survivor() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = ConvGuard::new();
    guard.track(&conv_id);

    // 1. Chat [MOCK_HANG] → U (v0) + A_1 (v1). The final line carries the head
    //    A_1 id and the post-chat bvcv `{ U: 1 }`.
    let chat_lines = post_run_stream(
        &client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": "[MOCK_HANG]",
            "model_id": "mock-chat-v1",
        }),
    )
    .await;
    let chat_final = chat_lines
        .iter()
        .find(|l| l.get("type").is_none())
        .expect("the chat completes with a final line: {chat_lines:?}");
    let head_id = chat_final["assistant_message_id"].as_str().expect("the head A_1 id: {chat_final}").to_string();
    let run_id = format!("r_{head_id}");
    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    let u_ids = tree.ids_by_role("user");
    let [u_id] = u_ids.as_slice() else { panic!("expected exactly one user node, got {u_ids:?}") };

    // 2. Branch the run `r_<A_1>` (a FULL branch — it completes). The branch
    //    re-runs the [MOCK_HANG] U (hangs 3s; post_run_stream waits for
    //    completion) and creates A_2 (v2), a sibling of A_1. After this, the U
    //    has two children (A_1 v1, A_2 v2) and the stored bvcv[U] is re-pointed
    //    to the new head (2). The max survivor is now A_2 (v2).
    let branch1_body = serde_json::json!({
        "run_id": run_id,
        "branch_viewed_child_variant": chat_final["branch_viewed_child_variant"],
    });
    let branch1_lines =
        post_run_stream(&client, &format!("{base_url}/conversations/{conv_id}/branch"), &branch1_body).await;
    let branch1_final = branch1_lines
        .iter()
        .find(|l| l.get("type").is_none())
        .expect("the first branch completes with a final line: {branch1_lines:?}");
    let a2_id = branch1_final["assistant_message_id"].as_str().expect("the head A_2 id: {branch1_final}").to_string();
    assert_ne!(a2_id, head_id, "the first branch created a NEW head (A_2), distinct from A_1: {a2_id} vs {head_id}");

    // After the first branch the U's stored bvcv is re-pointed to its new head
    // (A_2, variant 2) — the max survivor.
    let u_bvcv_after_branch1: i64 =
        sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?", u_id)
            .fetch_one(&pool)
            .await
            .expect("the U's bvcv query runs");
    assert_eq!(
        u_bvcv_after_branch1, 2,
        "after the first branch the U's stored bvcv is 2 (A_2, the max survivor): {u_bvcv_after_branch1}"
    );

    // 3. The user navigates to A_1 (the non-max sibling) — client bvcv
    //    `{ U: 1 }` — and branches the run `r_<A_1>` AGAIN. This branch goes
    //    MID-FLIGHT (the [MOCK_HANG] window): it persists a provisional node
    //    A_3 (v3) with `source_variant = 1` (the payload bvcv[U] at run start —
    //    the user was viewing A_1) and re-points the U's stored bvcv to 3.
    let branch2_body = serde_json::json!({
        "run_id": run_id,
        "branch_viewed_child_variant": serde_json::json!({ u_id.clone(): 1 }),
    });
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
    let provisional_id =
        status_line["node"]["id"].as_str().expect("the provisional node's id: {status_line}").to_string();
    let provisional_variant =
        status_line["node"]["variant"].as_i64().expect("the provisional node's variant: {status_line}");
    assert_eq!(provisional_variant, 3, "the second branch's provisional node is the next variant (3): {status_line}");

    // The provisional node is persisted with `source_variant = 1` (the payload
    // bvcv[U] at run start — the user was viewing A_1, the non-max sibling).
    let source_variant: Option<i64> =
        sqlx::query_scalar!("SELECT source_variant FROM conversation_messages WHERE id = ?", &provisional_id)
            .fetch_one(&pool)
            .await
            .expect("the source_variant query runs");
    assert_eq!(
        source_variant,
        Some(1),
        "the provisional node's source_variant is 1 (the source sibling A_1, not the max survivor A_2): {source_variant:?}"
    );

    // Mid-flight, the U's stored bvcv is re-pointed to the provisional's
    // variant (3) at run start.
    let u_bvcv_mid: i64 =
        sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?", u_id)
            .fetch_one(&pool)
            .await
            .expect("the U's bvcv query runs");
    assert_eq!(
        u_bvcv_mid, 3,
        "mid-flight the U's stored bvcv is re-pointed to the provisional's variant (3): {u_bvcv_mid}"
    );

    // 4. Stop the in-flight branch: the rollback deletes A_3 and re-packs the
    //    U's stored bvcv to `source_variant` (1) — NOT the max survivor
    //    (A_2, v2).
    let (status, _text) =
        post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/stop"), &serde_json::json!({})).await;
    asserts::status(status, StatusCode::OK);
    let stopped_line = next_line(&mut branch2, &mut buf).await.expect("the stopped line is relayed");
    assert_eq!(stopped_line["type"], "stopped", "the terminal line is `stopped`: {stopped_line}");
    assert!(
        next_line(&mut branch2, &mut buf).await.is_none(),
        "the stream ends after the stopped line (the channel closed on task exit)"
    );

    // The rollback DELETED the provisional node.
    let remaining: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ?", &provisional_id)
            .fetch_one(&pool)
            .await
            .expect("the remaining-count query runs");
    assert_eq!(remaining, 0, "the provisional node is deleted after the rollback: {provisional_id}");

    // The U's stored bvcv is re-packed to the SOURCE (1, A_1) — NOT the max
    // survivor (2, A_2). This is the discriminating assertion: a max-surviving
    // clamp would land on 2.
    let u_bvcv_final: i64 =
        sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?", u_id)
            .fetch_one(&pool)
            .await
            .expect("the U's bvcv query runs");
    assert_eq!(
        u_bvcv_final, 1,
        "the U's stored bvcv re-packs to the source (1, A_1), not the max survivor (2, A_2): {u_bvcv_final}"
    );

    // The net node count: U (v0) + A_1 (v1) + A_2 (v2). The provisional (v3)
    // was rolled back and left no residue.
    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("user").len(), 1, "U is committed");
    assert_eq!(
        tree.ids_by_role("assistant").len(),
        2,
        "A_1 and A_2 are committed (the provisional A_3 was rolled back)"
    );
}
