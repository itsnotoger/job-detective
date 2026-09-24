//! Plan 0078 B — forking a noticed path keeps the walked path intact (the
//! cloned notice sits at variant 1 under a cloned U node with bvcv 1).
//! Plan 0078 F4 — deleting a branch-noticed run: single mode (the notice and
//! the run are removed, the surviving sibling repacks dense) and
//! sibling-set mode (the whole sibling set is removed and the U node's key
//! drops from the dense map).
use super::*;

/// Plan 0078 B — forking a noticed path pins the fork renumbering fix. From
/// the branch-notice state (U2 → [v1, N → v2_head → …]), fork the viewed path.
/// The cloned U' must carry bvcv 1, its cloned notice N' must sit at variant 1
/// (under a cloned U, the previous copy is a user node), and the cloned head'
/// must hang off N' at variant 1 with a fresh run id — so the clone's walked
/// path is intact.
#[tokio::test]
async fn fork_of_noticed_path_keeps_walked_path_intact() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    let base = setup_branch_base(&client, &base_url).await;
    cleanup.track(&base.conv_id);
    let state = establish_noticed_branch(&client, &base_url, base).await;

    // Fork the viewed path, truncated at the branch's final text node (on the
    // selected path: U2 → N → v2_head → … → final text). The dense pre-op bvcv
    // map is synced verbatim from the branch's response.
    let fork_point = state.branch["assistant_message_id"]
        .as_str()
        .expect("the branch carries an assistant_message_id (its final text node)")
        .to_string();
    let mut fork_body = json!({
        "forking_point_id": fork_point,
    });
    fork_body["branch_viewed_child_variant"] =
        state.branch["branch_viewed_child_variant"].clone();
    let (status, fork_text) = post_json_status(
        &client,
        &format!("{base_url}/conversations/{}/fork", state.conv_id),
        &fork_body,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "forking a noticed path must not fail: {fork_text}");
    let fork: Value = serde_json::from_str(&fork_text).expect("fork body is JSON");
    let fork_id = fork["id"]
        .as_str()
        .expect("the fork response carries a new conversation id")
        .to_string();
    assert_ne!(
        fork_id, state.conv_id,
        "the fork is a NEW conversation: {fork}"
    );
    cleanup.track(&fork_id);

    // The clone's walked path is the linearized root→forking-point prefix. Find
    // the cloned notice (the only synthetic in the fork) and assert its shape.
    let (status, conv) = get_parsed(&client, &format!("{base_url}/conversations/{fork_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {conv}");
    let messages = conv["messages"]
        .as_array()
        .expect("the forked conversation carries its messages");
    let synthetics: Vec<Value> = messages
        .iter()
        .filter(|m| m["role"] == json!("synthetic"))
        .cloned()
        .collect();
    assert_eq!(
        synthetics.len(),
        1,
        "the clone carries exactly one cloned notice: {conv}"
    );
    let n_clone = &synthetics[0];
    let n_clone_id = n_clone["id"].as_str().expect("the cloned notice carries an id").to_string();

    // The cloned notice sits at variant 1 (its only child in the linearized
    // clone), and its parent is a cloned U node.
    assert_eq!(
        n_clone["variant"],
        json!(1),
        "the cloned notice is at variant 1 (the forking.rs renumbering fix): {n_clone}"
    );
    let n_parent_id = n_clone["parent_message_id"]
        .as_str()
        .expect("the cloned notice has a parent (the cloned U node)")
        .to_string();
    let u_clone = messages
        .iter()
        .find(|m| m["id"] == json!(n_parent_id))
        .unwrap_or_else(|| panic!("the cloned notice's parent must be in the fork: {conv}"))
        .clone();
    assert_eq!(
        u_clone["role"],
        json!("user"),
        "the cloned notice hangs under a cloned U node: {u_clone}"
    );
    assert_eq!(
        u_clone["branch_viewed_child_variant"],
        json!(1),
        "the cloned U's bvcv is 1 (its viewed child is the cloned notice): {u_clone}"
    );

    // The cloned head hangs off the cloned notice at variant 1 with a fresh
    // run id ('r_' || the cloned head's own id).
    let head_clone: Vec<Value> = messages
        .iter()
        .filter(|m| m["parent_message_id"] == json!(n_clone_id))
        .cloned()
        .collect();
    assert_eq!(
        head_clone.len(),
        1,
        "the cloned notice has exactly one child (the cloned head): {conv}"
    );
    let head_clone = &head_clone[0];
    let head_clone_id = head_clone["id"].as_str().expect("the cloned head carries an id").to_string();
    assert_eq!(
        head_clone["variant"],
        json!(1),
        "the cloned head is variant 1 under the cloned notice: {head_clone}"
    );
    assert_eq!(
        head_clone["run_id"],
        json!(format!("r_{head_clone_id}")),
        "the cloned head's run_id is 'r_' || its own id: {head_clone}"
    );

    // The cloned notice is a member of the cloned run (the branch-flow shape
    // is preserved by the clone): its run_id is the cloned run's id
    // ('r_' || the cloned head's id) — not NULL.
    assert_eq!(
        n_clone["run_id"],
        json!(format!("r_{head_clone_id}")),
        "the cloned notice carries the cloned run's run_id (the branch-flow N is a run member): {n_clone}"
    );

    // The forked conversation is structurally clean: the clone is a
    // consistent linearization (no dangling variants, no childless U — the
    // cloned U' has the cloned notice as its child — no truncated run).
    let (status, val) = validate(&client, &base_url, &fork_id).await;
    assert_eq!(status, StatusCode::OK, "the forked conversation validates: {val}");
    assert_eq!(
        val["violations"],
        json!([]),
        "the forked conversation carries no structural violations: {val}"
    );

    delete_app(&client, &base_url, &state.app_id).await;
}

/// Plan 0078 F4 — deleting a branch-noticed run (single mode): the run's
/// topmost node is the staleness notice N (a run member after fix 1), so the
/// subtree delete removes N and the whole new run, repacks the surviving
/// sibling (v1) dense, and clamps U2's bvcv to the last survivor. Driven
/// through the public DELETE run endpoint with the dense pre-op map synced
/// verbatim from the branch's response.
#[tokio::test]
async fn delete_noticed_run_single_mode_removes_notice_and_repacks() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    let base = setup_branch_base(&client, &base_url).await;
    cleanup.track(&base.conv_id);
    let state = establish_noticed_branch(&client, &base_url, base).await;

    // Single-mode run delete of the branch-noticed run. The dense pre-op map
    // is synced verbatim from the branch's response ({u1: 1, u2: 2}).
    let mut delete_body = json!({ "delete_sibling_set": false });
    delete_body["branch_viewed_child_variant"] =
        state.branch["branch_viewed_child_variant"].clone();
    let (status, delete_text) = delete_json_status(
        &client,
        &format!(
            "{base_url}/conversations/{}/runs/r_{}",
            state.conv_id, state.v2_head_id
        ),
        &delete_body,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "deleting a branch-noticed run (single mode) must succeed: {delete_text}"
    );
    let delete_val: Value = serde_json::from_str(&delete_text).expect("delete body is JSON");
    assert_eq!(
        delete_val["status"],
        json!("deleted"),
        "the run is deleted: {delete_val}"
    );

    // Post-op dense map: U2's bvcv clamps from 2 (the deleted notice's
    // variant) to 1 (the only survivor, v1 at repacked variant 1); U1 is
    // untouched.
    let resp_bvcv = &delete_val["branch_viewed_child_variant"];
    assert_eq!(
        resp_bvcv[&state.u2_id],
        json!(1),
        "U2's bvcv clamps to v1 (the only surviving child): {delete_val}"
    );
    assert_eq!(
        resp_bvcv[&state.u1_id],
        json!(1),
        "U1's entry is untouched: {delete_val}"
    );
    assert_eq!(
        resp_bvcv.as_object().expect("the post-op bvcv map is an object").len(),
        2,
        "the post-op map carries exactly U1 + U2 (both still have children): {delete_val}"
    );

    // Persisted shape (through the public conversation GET): the notice and
    // the whole new run are gone; v1 survives repacked at variant 1 with its
    // run_id intact; U2's stored bvcv is 1.
    let (status, conv) =
        get_parsed(&client, &format!("{base_url}/conversations/{}", state.conv_id)).await;
    assert_eq!(status, StatusCode::OK, "body: {conv}");
    let messages = conv["messages"]
        .as_array()
        .expect("the conversation carries its messages");
    let has_row = |id: &str| messages.iter().any(|m| m["id"] == json!(id));
    assert!(
        !has_row(&state.notice_id),
        "the staleness notice is deleted (it is the run's topmost node): {conv}"
    );
    assert!(
        !has_row(&state.v2_head_id),
        "the new run head is deleted: {conv}"
    );
    let synthetics: Vec<Value> = messages
        .iter()
        .filter(|m| m["role"] == json!("synthetic"))
        .cloned()
        .collect();
    assert!(
        synthetics.is_empty(),
        "no synthetic nodes remain in the conversation: {synthetics:?}"
    );
    let head2_row = messages
        .iter()
        .find(|m| m["id"] == json!(state.head2_id))
        .unwrap_or_else(|| panic!("v1 (the surviving sibling run) must survive: {conv}"))
        .clone();
    assert_eq!(
        head2_row["variant"],
        json!(1),
        "v1 is repacked dense to variant 1: {head2_row}"
    );
    assert_eq!(
        head2_row["parent_message_id"],
        json!(state.u2_id),
        "v1 still hangs under U2: {head2_row}"
    );
    assert_eq!(
        head2_row["run_id"],
        json!(format!("r_{}", state.head2_id)),
        "v1's run_id is intact: {head2_row}"
    );
    let u2_row = messages
        .iter()
        .find(|m| m["id"] == json!(state.u2_id))
        .unwrap_or_else(|| panic!("U2 must survive: {conv}"))
        .clone();
    assert_eq!(
        u2_row["branch_viewed_child_variant"],
        json!(1),
        "U2's stored bvcv is clamped to 1: {u2_row}"
    );
    let mut expected_map = json!({});
    expected_map[state.u1_id.clone()] = json!(1);
    expected_map[state.u2_id.clone()] = json!(1);
    assert_eq!(
        conv["branch_viewed_child_variant"],
        expected_map,
        "the GET's derived dense map is U1 + U2, both at 1: {conv}"
    );

    delete_app(&client, &base_url, &state.app_id).await;
}

/// Plan 0078 F4 — deleting a branch-noticed run (sibling-set mode): the
/// whole sibling set under the U node is removed — the surviving run v1 AND
/// the noticed run (including its staleness notice N), so the U node becomes
/// a leaf and its key drops from the dense map.
#[tokio::test]
async fn delete_noticed_run_sibling_set_mode_removes_all_runs() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    let base = setup_branch_base(&client, &base_url).await;
    cleanup.track(&base.conv_id);
    let state = establish_noticed_branch(&client, &base_url, base).await;

    let mut delete_body = json!({ "delete_sibling_set": true });
    delete_body["branch_viewed_child_variant"] =
        state.branch["branch_viewed_child_variant"].clone();
    let (status, delete_text) = delete_json_status(
        &client,
        &format!(
            "{base_url}/conversations/{}/runs/r_{}",
            state.conv_id, state.v2_head_id
        ),
        &delete_body,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "deleting a branch-noticed run (sibling-set mode) must succeed: {delete_text}"
    );
    let delete_val: Value = serde_json::from_str(&delete_text).expect("delete body is JSON");
    assert_eq!(
        delete_val["status"],
        json!("deleted"),
        "the sibling set is deleted: {delete_val}"
    );

    // Post-op dense map: U2 became a leaf (every child deleted) → its key is
    // dropped; U1 is untouched.
    let resp_bvcv = &delete_val["branch_viewed_child_variant"];
    assert!(
        !resp_bvcv.get(&state.u2_id).is_some(),
        "U2 became a leaf, so its key is dropped: {delete_val}"
    );
    assert_eq!(
        resp_bvcv[&state.u1_id],
        json!(1),
        "U1's entry is untouched: {delete_val}"
    );
    assert_eq!(
        resp_bvcv.as_object().expect("the post-op bvcv map is an object").len(),
        1,
        "the post-op map carries only U1: {delete_val}"
    );

    // Persisted shape: the whole sibling set (v1 AND the noticed run,
    // including N) is gone; U2 itself survives as a leaf. (The U node now
    // has zero children — a childless_u the /validate endpoint would
    // report; that is the expected residual state of a sibling-set delete,
    // so this test asserts the shape, not a clean validation.)
    let (status, conv) =
        get_parsed(&client, &format!("{base_url}/conversations/{}", state.conv_id)).await;
    assert_eq!(status, StatusCode::OK, "body: {conv}");
    let messages = conv["messages"]
        .as_array()
        .expect("the conversation carries its messages");
    let has_row = |id: &str| messages.iter().any(|m| m["id"] == json!(id));
    assert!(
        !has_row(&state.notice_id),
        "the staleness notice is deleted: {conv}"
    );
    assert!(
        !has_row(&state.v2_head_id),
        "the noticed run head is deleted: {conv}"
    );
    assert!(
        !has_row(&state.head2_id),
        "the surviving sibling run v1 is deleted (sibling-set mode): {conv}"
    );
    let synthetics: Vec<Value> = messages
        .iter()
        .filter(|m| m["role"] == json!("synthetic"))
        .cloned()
        .collect();
    assert!(
        synthetics.is_empty(),
        "no synthetic nodes remain: {synthetics:?}"
    );
    let u2_row = messages
        .iter()
        .find(|m| m["id"] == json!(state.u2_id))
        .unwrap_or_else(|| panic!("U2 must survive (the anchor is not deleted): {conv}"))
        .clone();
    assert_eq!(
        u2_row["role"],
        json!("user"),
        "U2 survives as a leaf: {u2_row}"
    );
    let mut expected_map = json!({});
    expected_map[state.u1_id.clone()] = json!(1);
    assert_eq!(
        conv["branch_viewed_child_variant"],
        expected_map,
        "the GET's derived dense map carries only U1 (U2 is now a leaf): {conv}"
    );

    delete_app(&client, &base_url, &state.app_id).await;
}
