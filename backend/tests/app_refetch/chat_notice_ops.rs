//! Plan 0043 Inc 7c — branch-parent transparency: a branch resolves its
//! branch-parent THROUGH a chat-flow notice to the U node above it, even
//! though the notice is the head's direct parent. Plan 0078 Inc 4 — the
//! `update_application` write guard: it blocks a blind write issued off a
//! stale observation, and passes it after a re-fetch advanced the read
//! marker.
use super::*;

/// Branch-parent transparency (0043 Inc 7c / 0081 follow-up): when a synthetic
/// staleness notice sits in a conversation's run span, a branch operation on
/// the run still resolves its branch-parent to the actual **user (U) message**
/// — the synthetic node is transparent to the branch-parent location logic.
///
/// What this pins, end-to-end through the public API:
/// - Placement (chat.rs): the new U node hangs off the prior assistant leaf
///   (`parent_id`), the notice hangs off the U node (variant 1, run_id NULL —
///   a separate run-boundary node), and the run head hangs off the notice
///   (0081 follow-up shape A_leaf → U → N → head). So the notice sits BELOW
///   the U node, between the U node and the head, and IS the head's direct
///   parent.
/// - Branch-parent location (branching.rs step 4, ~73-129): the handler
///   resolves the branch point as the head's nearest user ancestor within
///   distance 1. A head's direct parent is either a U node (role='user') or a
///   synthetic staleness notice (the 0078 B branch-flow shape U → N → head);
///   in the latter case the notice's parent MUST be a U node, else 500. In
///   THIS test the chat-flow notice sits between the U node and the head
///   (U → N → head), so the head's direct parent IS the notice and the
///   branch-parent resolves THROUGH the notice to the U node above it. This
///   test locks that invariant: after a turn that inserted the notice,
///   branching the resulting run returns `parent_message_id == <U node id>`
///   (NOT the notice id), even though the notice is the head's direct parent.
///
/// The branch is driven with NO tools: that keeps the new run a single text
/// node (the mock's default echo) so the test isolates branch-parent
/// resolution from the mock's tool-fetching logic.
#[tokio::test]
async fn branch_parent_resolves_to_user_message_with_notice() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    // (1) Create the application through the public POST (revision 1).
    let (status, create_text) = post_json_status(
        &client,
        &format!("{base_url}/applications"),
        &json!({ "company": "Acme", "job_title": "Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {create_text}");
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let app_id = created["id"]
        .as_str()
        .expect("the create response carries an id")
        .to_string();

    // (2) Chat turn 1 (a new conversation): the marker message drives the
    //     mock to fetch the application, stamping the read marker at
    //     revision 1. No `conversation_id`, no `parent_id` — creation path.
    let (status, turn1_text) = post_json_status(
        &client,
        &format!("{base_url}/"),
        &json!({
            "message": format!("[MOCK_APP_REFETCH: {app_id}] show me this application"),
            "tools": ["get_application"],
            "model_id": "test-model",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {turn1_text}");
    let turn1: Value = serde_json::from_str(&turn1_text).expect("turn 1 body is JSON");
    let conv_id = turn1["conversation_id"]
        .as_str()
        .expect("turn 1 carries a conversation_id")
        .to_string();
    cleanup.track(&conv_id);
    let a1_id = turn1["assistant_message_id"]
        .as_str()
        .expect("turn 1 carries an assistant_message_id")
        .to_string();

    // (3) Bump the application to revision 2 — now stale relative to the
    //     turn-1 read marker at revision 1.
    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({ "job_title": "Senior Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {put_text}");
    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(
        row["revision"],
        json!(2),
        "the PUT must bump the revision to 2: {row}"
    );

    // (4) Chat turn 2 (continue from the turn-1 assistant leaf): the staleness
    //     scan fires, so the turn inserts the new U node under the turn-1 leaf,
    //     with the synthetic notice hanging off the U node (the 0081 follow-up
    //     shape A_leaf → U → N → head). The dense pre-op bvcv map is synced
    //     verbatim from turn 1's response — the backend never derives it (an
    //     incomplete map is 400).
    let mut turn2_body = json!({
        "conversation_id": conv_id,
        "message": "is it still the same?",
        "parent_id": a1_id,
        "tools": ["get_application"],
        "model_id": "test-model",
    });
    turn2_body["branch_viewed_child_variant"] = turn1["branch_viewed_child_variant"].clone();

    let (status, turn2_text) =
        post_json_status(&client, &format!("{base_url}/"), &turn2_body).await;
    assert_eq!(status, StatusCode::OK, "body: {turn2_text}");
    let turn2: Value = serde_json::from_str(&turn2_text).expect("turn 2 body is JSON");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2
        .as_array()
        .expect("turn 2 new_messages is an array");

    // (a) The U node OPENS turn 2 — it hangs off the turn-1 assistant leaf
    //     and is the run's parent (the 0081 follow-up shape A_leaf → U → N →
    //     head).
    let u2_id = turn2["user_message_id"]
        .as_str()
        .expect("turn 2 carries a user_message_id (the U node)")
        .to_string();
    let u_node = arr2
        .first()
        .expect("turn 2 new_messages is non-empty");
    assert_eq!(
        u_node["id"],
        json!(u2_id),
        "the U node is the first new node (it hangs off the assistant leaf): {u_node}"
    );
    assert_eq!(
        u_node["role"],
        json!("user"),
        "the U node has role user: {u_node}"
    );

    // (b) The synthetic notice is the SECOND node — the U node's child, above
    //     the run head.
    let notice = arr2
        .get(1)
        .expect("turn 2 new_messages has at least 2 nodes (U node + notice)");
    assert_eq!(
        notice["role"],
        json!("synthetic"),
        "the notice is the second new node (the U node's child): {notice}"
    );
    assert_eq!(
        notice["content_type"],
        json!("text"),
        "the notice node is a text node: {notice}"
    );
    let notice_id = notice["id"]
        .as_str()
        .expect("the notice node carries an id")
        .to_string();
    let notice_text = text_block_text(notice, "turn 2 notice node");
    assert!(
        notice_text.contains(&format!("@@jd-app {app_id} notice observed:1 notified:2")),
        "the notice stamps observed 1 -> notified 2: {notice_text}"
    );

    // (c) The run head is the third node — the first non-U, non-synthetic
    //     node (the head of the run under the U node).
    let head = arr2
        .get(2)
        .expect("turn 2 new_messages has at least 3 nodes (notice + U + head)");
    assert_ne!(
        head["role"],
        json!("user"),
        "the run head is not a U node: {head}"
    );
    assert_ne!(
        head["role"],
        json!("synthetic"),
        "the run head is not the synthetic notice: {head}"
    );
    let head_id = head["id"]
        .as_str()
        .expect("the run head carries an id")
        .to_string();

    // (5) Confirm the synthetic is GENUINELY between the U node and the head:
    //     read the persisted tree through the public conversation GET and
    //     verify the parent links — the U node hangs off the turn-1 assistant
    //     leaf, the notice hangs off the U node (so the notice sits between the
    //     U node and the head, i.e. on the run's descent path), and the run
    //     head hangs off the notice (NOT the U node).
    let (status, conv) =
        get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {conv}");
    let messages = conv["messages"]
        .as_array()
        .expect("the conversation carries its messages");
    let row = |id: &str| -> Value {
        messages
            .iter()
            .find(|m| m["id"] == json!(id))
            .unwrap_or_else(|| panic!("node {id} must be in the conversation tree: {conv}"))
            .clone()
    };

    let u_row = row(&u2_id);
    assert_eq!(
        u_row["parent_message_id"],
        json!(a1_id),
        "the U node hangs off the turn-1 assistant leaf: {u_row}"
    );

    let notice_row = row(&notice_id);
    assert_eq!(
        notice_row["parent_message_id"],
        json!(u2_id),
        "the notice hangs off the U node — the notice is on the run's descent path: {notice_row}"
    );
    assert_eq!(
        notice_row["variant"],
        json!(1),
        "the notice persists variant 1 (the U node's child, above the head): {notice_row}"
    );
    assert_eq!(
        notice_row["run_id"],
        Value::Null,
        "the notice persists run_id NULL (chat flow: a separate run-boundary node): {notice_row}"
    );

    let head_row = row(&head_id);
    assert_eq!(
        head_row["parent_message_id"],
        json!(notice_id),
        "the run head hangs off the notice (0081 follow-up shape U → N → head): {head_row}"
    );
    assert_eq!(
        head_row["run_id"],
        json!(format!("r_{head_id}")),
        "the run head's run_id is 'r_' || its own id: {head_row}"
    );

    // (6) Branch the run under the U node. The branch-parent must resolve to
    //     the U node — NOT the synthetic notice — even though the notice is
    //     the head's direct parent (the run's descent path U → N → head). The
    //     dense pre-op bvcv map is synced verbatim from turn 2's response
    //     (the post-turn-2 view, exactly what a frontend would hold). No tools
    //     are offered: the new run is a single text node, isolating
    //     branch-parent resolution from the mock's tool-fetching logic.
    let mut branch_body = json!({
        "run_id": format!("r_{head_id}"),
    });
    branch_body["branch_viewed_child_variant"] = turn2["branch_viewed_child_variant"].clone();

    let (status, branch_text) = post_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/branch"),
        &branch_body,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {branch_text}");
    let branch: Value = serde_json::from_str(&branch_text).expect("branch body is JSON");

    // The branch-parent is the run's U node (the head's nearest user ancestor
    // — reached through the synthetic notice), NOT the notice itself, and it
    // is present (a branched run always has a U parent).
    let parent = &branch["parent_message_id"];
    assert!(
        parent.is_string(),
        "a branched run's parent_message_id must be present (a U node id), not null: {branch}"
    );
    assert_eq!(
        parent,
        &json!(u2_id),
        "the branch-parent must be the U node (the head's parent): {branch}"
    );
    assert_ne!(
        parent,
        &json!(notice_id),
        "the branch-parent must NOT be the synthetic notice: {branch}"
    );
    // The new run is a sibling under the same U node — its head is a new
    // variant, and the response's own new_messages head hangs off the U node.
    assert_eq!(
        branch["conversation_id"],
        json!(conv_id),
        "the branch stays in the same conversation: {branch}"
    );
    assert_ne!(
        branch["run_id"],
        json!(format!("r_{head_id}")),
        "the branch produces a NEW run id (a sibling), not the branched one: {branch}"
    );

    // Cleanup: the chat requests never set `application_id`, so the
    // conversation is not job-linked — the DELETE removes only the
    // application row (links_removed 0).
    let (status, del_text) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {del_text}");
    let del_val: Value = serde_json::from_str(&del_text).expect("DELETE body is JSON");
    assert_eq!(
        del_val["status"],
        json!("deleted"),
        "the app is deleted: {del_val}"
    );
    assert_eq!(
        del_val["links_removed"],
        json!(0),
        "the conversation was created without an application_id, so no job link exists: {del_val}"
    );
}

/// Plan 0078 Inc 4 — the `update_application` write guard BLOCKS a blind
/// write. The model fetched the application at revision 1 (the read marker
/// lands on the path), an external `PUT` bumps the live revision to 2, and
/// the next turn's model — the mock, driven by `[MOCK_APP_UPDATE:]` WITHOUT
/// a `[MOCK_APP_REFETCH:]` marker — issues `update_application` straight off
/// the stale observation. The guard must reject it with a FAILED tool_result
/// (`is_error: true`) whose content names both revisions ("you observed
/// revision 1, live is 2"), and the row must be unchanged.
#[tokio::test]
async fn update_guard_blocks_blind_write() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    // (1) Create the application through the public POST (revision 1).
    let (status, create_text) = post_json_status(
        &client,
        &format!("{base_url}/applications"),
        &json!({ "company": "Acme", "job_title": "Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {create_text}");
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let app_id = created["id"]
        .as_str()
        .expect("the create response carries an id")
        .to_string();
    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(
        row["revision"],
        json!(1),
        "a created row must start at revision 1: {row}"
    );

    // (2) Chat turn 1 (a new conversation): `[MOCK_APP_UPDATE:]` alone — the
    //     mock has never observed the app, so it fetches first (the guard's
    //     own re-fetch-first contract), stamping the read marker at revision
    //     1, then ends the turn (fresh, no notice → the plain echo). Both
    //     tools are offered so the mock MAY write — it simply hasn't been
    //     told the data changed yet.
    let (status, turn1_text) = post_json_status(
        &client,
        &format!("{base_url}/"),
        &json!({
            "message": format!("[MOCK_APP_UPDATE: {app_id}] keep this application fresh"),
            "tools": ["get_application", "update_application"],
            "model_id": "test-model",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {turn1_text}");
    let turn1: Value = serde_json::from_str(&turn1_text).expect("turn 1 body is JSON");
    let conv_id = turn1["conversation_id"]
        .as_str()
        .expect("turn 1 carries a conversation_id")
        .to_string();
    cleanup.track(&conv_id);
    let a1_id = turn1["assistant_message_id"]
        .as_str()
        .expect("turn 1 carries an assistant_message_id")
        .to_string();

    let new_messages1 = &turn1["new_messages"];
    // The mock emitted the get_application fetch for exactly this app.
    let tool_use1 = node_by_content_type(new_messages1, "tool_use", "turn 1");
    let tu1_block = tool_use1["content"]
        .as_array()
        .expect("turn 1 tool_use node has a content array")
        .first()
        .expect("turn 1 tool_use node has a first content block")
        .clone();
    assert_eq!(
        tu1_block["name"],
        json!("get_application"),
        "the mock fetches first when it has never observed the app: {tu1_block}"
    );
    assert_eq!(
        tu1_block["input"],
        json!({ "id": app_id }),
        "the fetch targets the created application: {tu1_block}"
    );
    // The fetch stamps the read marker at revision 1 (the observation the
    // guard will later compare against).
    let tool_result1 = node_by_content_type(new_messages1, "tool_result", "turn 1");
    let tr1_block = block_of_type(&tool_result1, "tool_result", "turn 1 tool_result node");
    let tr1_content = tr1_block["content"]
        .as_str()
        .expect("the tool_result carries its content string")
        .to_string();
    assert!(
        tr1_content.contains(&format!("@@jd-app {app_id} read observed:1")),
        "the fetch stamps the read marker at revision 1: {tr1_content}"
    );
    // The turn still completes with the model's final text.
    let last1 = new_messages1
        .as_array()
        .expect("turn 1 new_messages is an array")
        .last()
        .expect("turn 1 new_messages is non-empty")
        .clone();
    assert_eq!(
        last1["role"],
        json!("assistant"),
        "turn 1 must end with the assistant text node: {last1}"
    );

    // (3) Bump the application's revision through the public PUT → revision 2.
    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({ "job_title": "Senior Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {put_text}");
    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(
        row["revision"],
        json!(2),
        "the PUT must bump the revision to 2: {row}"
    );

    // (4) Chat turn 2: the staleness scan sees observed 1 < live 2 and
    //     inserts the synthetic notice — but WITHOUT a `[MOCK_APP_REFETCH:]`
    //     marker the mock does NOT re-fetch: it writes BLIND, straight off
    //     the stale observation. The guard must reject the write. The dense
    //     pre-op bvcv map is synced verbatim from turn 1's response.
    let mut turn2_body = json!({
        "conversation_id": conv_id,
        "message": "now bump its score",
        "parent_id": a1_id,
        "tools": ["get_application", "update_application"],
        "model_id": "test-model",
    });
    turn2_body["branch_viewed_child_variant"] = turn1["branch_viewed_child_variant"].clone();

    let (status, turn2_text) = post_json_status(&client, &format!("{base_url}/"), &turn2_body).await;
    assert_eq!(status, StatusCode::OK, "body: {turn2_text}");
    let turn2: Value = serde_json::from_str(&turn2_text).expect("turn 2 body is JSON");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2
        .as_array()
        .expect("turn 2 new_messages is an array");

    // (a) The turn OPENS with the user node, and the synthetic notice is the
    //     SECOND node (the U node's child, above the head — the 0081 follow-up
    //     shape A_leaf → U → N → head).
    let u_node = arr2
        .first()
        .expect("turn 2 new_messages is non-empty")
        .clone();
    assert_eq!(
        u_node["role"],
        json!("user"),
        "turn 2 must open with the user node: {u_node}"
    );
    let notice = arr2
        .get(1)
        .expect("turn 2 new_messages has a notice as its second node")
        .clone();
    assert_eq!(
        notice["role"],
        json!("synthetic"),
        "the notice is the second new node (the U node's child): {notice}"
    );
    let notice_text = text_block_text(&notice, "turn 2 notice node");
    assert!(
        notice_text.contains(&format!("@@jd-app {app_id} notice observed:1 notified:2")),
        "the notice stamps observed 1 -> notified 2: {notice_text}"
    );

    // (b) The mock issued the BLIND write (no re-fetch in this turn).
    let tool_use2 = node_by_content_type(new_messages2, "tool_use", "turn 2");
    let tu2_block = tool_use2["content"]
        .as_array()
        .expect("turn 2 tool_use node has a content array")
        .first()
        .expect("turn 2 tool_use node has a first content block")
        .clone();
    assert_eq!(
        tu2_block["name"],
        json!("update_application"),
        "the stale model writes without re-fetching: {tu2_block}"
    );
    assert_eq!(
        tu2_block["input"],
        json!({ "id": app_id, "fields": { "score": 12 } }),
        "the blind write targets the stale application: {tu2_block}"
    );
    let tu2_id = tu2_block["id"]
        .as_str()
        .expect("the ToolUse block carries an id")
        .to_string();

    // (c) The guard rejected it: a FAILED tool_result (`is_error: true`)
    //     whose content carries the raw error detail with BOTH revisions.
    let tool_result2 = node_by_content_type(new_messages2, "tool_result", "turn 2");
    let tr2_block = block_of_type(&tool_result2, "tool_result", "turn 2 tool_result node");
    assert_eq!(
        tr2_block["tool_use_id"],
        json!(tu2_id),
        "the failed tool_result references the blind write's ToolUse: {tr2_block}"
    );
    assert_eq!(
        tr2_block["is_error"],
        json!(true),
        "the blocked write surfaces as a failed tool_result: {tr2_block}"
    );
    let tr2_content = tr2_block["content"]
        .as_str()
        .expect("the failed tool_result carries its content string")
        .to_string();
    assert!(
        tr2_content.contains("changed since you last saw it"),
        "the guard's error names the staleness: {tr2_content}"
    );
    assert!(
        tr2_content.contains("you observed revision 1, live is 2"),
        "the guard's error carries both revisions: {tr2_content}"
    );

    // (d) The run still completes (the model sees the failure and ends).
    let last = arr2
        .last()
        .expect("turn 2 new_messages is non-empty")
        .clone();
    assert_eq!(
        last["role"],
        json!("assistant"),
        "turn 2 must end with the assistant text node: {last}"
    );
    assert_eq!(
        last["content_type"],
        json!("text"),
        "the turn's final node is a text node: {last}"
    );

    // (e) The row is UNCHANGED: the blocked write never landed.
    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(
        row["revision"],
        json!(2),
        "the blocked write must not bump the revision: {row}"
    );
    assert_eq!(
        row["score"],
        Value::Null,
        "the blocked write must not change the score: {row}"
    );

    // Cleanup: the chat requests never set `application_id`, so the
    // conversation is not job-linked — the DELETE removes only the
    // application row (links_removed 0).
    let (status, del_text) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {del_text}");
    let del_val: Value = serde_json::from_str(&del_text).expect("DELETE body is JSON");
    assert_eq!(del_val["status"], json!("deleted"));
    assert_eq!(
        del_val["links_removed"],
        json!(0),
        "the conversation was created without an application_id, so no job link exists: {del_val}"
    );
}

/// Plan 0078 Inc 4 — the `update_application` write guard PASSES after a
/// re-fetch. Same setup as `update_guard_blocks_blind_write` (fetch at
/// revision 1, external `PUT` to revision 2), but the mock is driven by
/// BOTH `[MOCK_APP_REFETCH:]` and `[MOCK_APP_UPDATE:]`: the notice makes it
/// re-fetch FIRST (the read marker advances to 2, with the updated row),
/// and only then does it write. The guard sees observed 2 == live 2 and
/// lets the write through — the revision bumps to 3 and the tool_result
/// stamps `@@jd-app <id> write observed:3`.
#[tokio::test]
async fn update_guard_passes_after_refetch() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    // (1) Create the application through the public POST (revision 1).
    let (status, create_text) = post_json_status(
        &client,
        &format!("{base_url}/applications"),
        &json!({ "company": "Acme", "job_title": "Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {create_text}");
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let app_id = created["id"]
        .as_str()
        .expect("the create response carries an id")
        .to_string();
    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(
        row["revision"],
        json!(1),
        "a created row must start at revision 1: {row}"
    );

    // (2) Chat turn 1 (a new conversation): both markers — the mock fetches
    //     first (never observed), stamping the read marker at revision 1,
    //     then ends with the REFETCH gate's fresh reply (noted, up to date).
    let (status, turn1_text) = post_json_status(
        &client,
        &format!("{base_url}/"),
        &json!({
            "message": format!("[MOCK_APP_REFETCH: {app_id}] [MOCK_APP_UPDATE: {app_id}] keep this application fresh"),
            "tools": ["get_application", "update_application"],
            "model_id": "test-model",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {turn1_text}");
    let turn1: Value = serde_json::from_str(&turn1_text).expect("turn 1 body is JSON");
    let conv_id = turn1["conversation_id"]
        .as_str()
        .expect("turn 1 carries a conversation_id")
        .to_string();
    cleanup.track(&conv_id);
    let a1_id = turn1["assistant_message_id"]
        .as_str()
        .expect("turn 1 carries an assistant_message_id")
        .to_string();

    let new_messages1 = &turn1["new_messages"];
    // The mock emitted the get_application fetch for exactly this app.
    let tool_use1 = node_by_content_type(new_messages1, "tool_use", "turn 1");
    let tu1_block = tool_use1["content"]
        .as_array()
        .expect("turn 1 tool_use node has a content array")
        .first()
        .expect("turn 1 tool_use node has a first content block")
        .clone();
    assert_eq!(
        tu1_block["name"],
        json!("get_application"),
        "the mock fetches first when it has never observed the app: {tu1_block}"
    );
    assert_eq!(
        tu1_block["input"],
        json!({ "id": app_id }),
        "the fetch targets the created application: {tu1_block}"
    );
    // The fetch stamps the read marker at revision 1.
    let tool_result1 = node_by_content_type(new_messages1, "tool_result", "turn 1");
    let tr1_block = block_of_type(&tool_result1, "tool_result", "turn 1 tool_result node");
    let tr1_content = tr1_block["content"]
        .as_str()
        .expect("the tool_result carries its content string")
        .to_string();
    assert!(
        tr1_content.contains(&format!("@@jd-app {app_id} read observed:1")),
        "the fetch stamps the read marker at revision 1: {tr1_content}"
    );
    // The turn ends with the REFETCH gate's fresh reply (the app is observed
    // and no notice exists yet) — no write on turn 1.
    let last1 = new_messages1
        .as_array()
        .expect("turn 1 new_messages is an array")
        .last()
        .expect("turn 1 new_messages is non-empty")
        .clone();
    assert_eq!(
        last1["role"],
        json!("assistant"),
        "turn 1 must end with the assistant text node: {last1}"
    );
    assert_eq!(
        text_block_text(&last1, "turn 1 final node"),
        "app data is up to date",
        "turn 1 is fresh — the REFETCH gate reports up-to-date data and the mock does not write: {last1}"
    );

    // (3) Bump the application's revision through the public PUT → revision 2.
    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({ "job_title": "Senior Backend Engineer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {put_text}");
    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(
        row["revision"],
        json!(2),
        "the PUT must bump the revision to 2: {row}"
    );

    // (4) Chat turn 2: the notice fires (observed 1 < live 2). The mock
    //     RE-FETCHES FIRST (advancing the read marker to 2), and only then
    //     writes — the guard sees observed 2 == live 2 and lets it through.
    //     The dense pre-op bvcv map is synced verbatim from turn 1's response.
    let mut turn2_body = json!({
        "conversation_id": conv_id,
        "message": "update the score to match the new title",
        "parent_id": a1_id,
        "tools": ["get_application", "update_application"],
        "model_id": "test-model",
    });
    turn2_body["branch_viewed_child_variant"] = turn1["branch_viewed_child_variant"].clone();

    let (status, turn2_text) = post_json_status(&client, &format!("{base_url}/"), &turn2_body).await;
    assert_eq!(status, StatusCode::OK, "body: {turn2_text}");
    let turn2: Value = serde_json::from_str(&turn2_text).expect("turn 2 body is JSON");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2
        .as_array()
        .expect("turn 2 new_messages is an array");

    // (a) The turn OPENS with the user node, and the synthetic notice is the
    //     SECOND node (the U node's child, above the head — the 0081 follow-up
    //     shape A_leaf → U → N → head).
    let u_node = arr2
        .first()
        .expect("turn 2 new_messages is non-empty")
        .clone();
    assert_eq!(
        u_node["role"],
        json!("user"),
        "turn 2 must open with the user node: {u_node}"
    );
    let notice = arr2
        .get(1)
        .expect("turn 2 new_messages has a notice as its second node")
        .clone();
    assert_eq!(
        notice["role"],
        json!("synthetic"),
        "the notice is the second new node (the U node's child): {notice}"
    );
    let notice_text = text_block_text(&notice, "turn 2 notice node");
    assert!(
        notice_text.contains(&format!("@@jd-app {app_id} notice observed:1 notified:2")),
        "the notice stamps observed 1 -> notified 2: {notice_text}"
    );

    // (b) The run carries exactly two tool calls, in chain order: the
    //     RE-FETCH first (the run head), then the WRITE.
    let tu_nodes: Vec<Value> = arr2
        .iter()
        .filter(|n| n["content_type"] == json!("tool_use"))
        .cloned()
        .collect();
    assert_eq!(
        tu_nodes.len(),
        2,
        "turn 2 carries exactly two tool calls (re-fetch + write): {tu_nodes:?}"
    );
    let fetch_tu = tu_nodes[0]["content"]
        .as_array()
        .expect("the re-fetch tool_use node has a content array")
        .first()
        .expect("the re-fetch tool_use node has a first content block")
        .clone();
    assert_eq!(
        fetch_tu["name"],
        json!("get_application"),
        "the run head is the re-fetch: {fetch_tu}"
    );
    assert_eq!(
        fetch_tu["input"],
        json!({ "id": app_id }),
        "the re-fetch targets the same application: {fetch_tu}"
    );
    let write_tu = tu_nodes[1]["content"]
        .as_array()
        .expect("the write tool_use node has a content array")
        .first()
        .expect("the write tool_use node has a first content block")
        .clone();
    assert_eq!(
        write_tu["name"],
        json!("update_application"),
        "the second tool call is the write: {write_tu}"
    );
    assert_eq!(
        write_tu["input"],
        json!({ "id": app_id, "fields": { "score": 12 } }),
        "the write targets the application with the intended field: {write_tu}"
    );

    // (c) The re-fetch tool_result stamps the read marker at revision 2 and
    //     carries the UPDATED row (the model saw the PUT's data).
    let tr_nodes: Vec<Value> = arr2
        .iter()
        .filter(|n| n["content_type"] == json!("tool_result"))
        .cloned()
        .collect();
    assert_eq!(
        tr_nodes.len(),
        2,
        "turn 2 carries exactly two tool results (re-fetch + write): {tr_nodes:?}"
    );
    let mut refetch_tr: Option<Value> = None;
    let mut write_tr: Option<Value> = None;
    for node in &tr_nodes {
        let block = block_of_type(node, "tool_result", "turn 2 tool_result node");
        let content = block["content"].as_str().unwrap_or_default();
        if content.contains(&format!("@@jd-app {app_id} read observed:2")) {
            refetch_tr = Some(block.clone());
        }
        if content.contains(&format!("@@jd-app {app_id} write observed:3")) {
            write_tr = Some(block.clone());
        }
    }
    let refetch_tr = refetch_tr.unwrap_or_else(|| {
        panic!("turn 2 must carry the re-fetch tool_result stamping read observed:2: {tr_nodes:?}")
    });
    let refetch_content = refetch_tr["content"]
        .as_str()
        .expect("the re-fetch tool_result carries its content string")
        .to_string();
    assert!(
        refetch_content.contains("\"job_title\":\"Senior Backend Engineer\""),
        "the re-fetch result carries the updated row the PUT wrote: {refetch_content}"
    );

    // (d) The write PASSED the guard: a successful tool_result (is_error
    //     false) stamping the write marker at the NEW revision, carrying
    //     the written field.
    let write_tr = write_tr
        .unwrap_or_else(|| panic!("turn 2 must carry the write tool_result stamping write observed:3: {tr_nodes:?}"));
    assert_eq!(
        write_tr["is_error"],
        json!(false),
        "the guard let the post-refetch write through: {write_tr}"
    );
    let write_content = write_tr["content"]
        .as_str()
        .expect("the write tool_result carries its content string")
        .to_string();
    assert!(
        write_content.starts_with(&format!("@@jd-app {app_id} write observed:3\n")),
        "the write stamps the marker at the new revision: {write_content}"
    );
    assert!(
        write_content.contains("\"score\":12"),
        "the write result carries the written field: {write_content}"
    );

    // (e) The turn still completes with the model's final text.
    let last = arr2
        .last()
        .expect("turn 2 new_messages is non-empty")
        .clone();
    assert_eq!(
        last["role"],
        json!("assistant"),
        "turn 2 must end with the assistant text node: {last}"
    );
    assert_eq!(
        last["content_type"],
        json!("text"),
        "the turn's final node is a text node: {last}"
    );

    // (f) The row reflects the write: revision bumped to 3, score set.
    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(
        row["revision"],
        json!(3),
        "the guard-passing write must bump the revision to 3: {row}"
    );
    assert_eq!(
        row["score"],
        json!(12),
        "the guard-passing write must set the score: {row}"
    );

    // Cleanup: the guard-passing `update_application` auto-linked the
    // conversation to the app (plan 0045 — touch = member), so the
    // DELETE removes the application row AND its one m2m link.
    let (status, del_text) = delete_json_status(
        &client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {del_text}");
    let del_val: Value = serde_json::from_str(&del_text).expect("DELETE body is JSON");
    assert_eq!(del_val["status"], json!("deleted"));
    assert_eq!(
        del_val["links_removed"],
        json!(1),
        "the successful update_application write auto-linked the conversation (plan 0045 touch = member): {del_val}"
    );
}
