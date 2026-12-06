use super::*;
use crate::testkit::mock;
use crate::testkit::{asserts, BranchOp, ChatOp, DeleteMode, Forest, ForestGrow, TreeSpec};

#[tokio::test]
async fn fork_of_noticed_path_keeps_walked_path_intact() {
    let mut forest = Forest::fresh().await;
    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;

    let spec = TreeSpec::new("fork_of_noticed_path_keeps_walked_path_intact")
        .root_user(format!("{} show me this application", mock::app_refetch(&[&app_id])))
        .root_assy("mock: hi")
        .root_tools(["get_application"])
        .chat(ChatOp {
            target: "$root_assistant",
            message: "is it still the same?",
            user: "",
            assy: "",
            tools: vec!["get_application".into()],
        })
        .bump_app(app_id.clone(), json!({ "job_title": "Senior Backend Engineer" }))
        .branch(BranchOp { target: "$root_assistant_chat_0_assy", assy: "", tools: vec!["get_application".into()] })
        .fork("$root_assistant_chat_0_assy_branch_0", "forked_noticed");
    let mut forest = forest.grow(spec).await;
    let conv_id = forest.first_conv_id();

    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    assert_turn1_read_marker(turn1, &app_id);

    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    asserts::field(turn2, "/new_messages/0/role", &json!("user"));

    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(2));

    let branch =
        forest.op_response("$root_assistant_chat_0_assy_branch_0").expect("the branch op response is recorded");
    asserts::field(branch, "/new_messages/0/role", &json!("synthetic"));

    let fork =
        forest.op_response("$root_assistant_chat_0_assy_branch_0_fork_0").expect("the fork op response is recorded");
    let fork_id = fork["id"].as_str().expect("the fork response carries a new conversation id").to_string();
    assert_ne!(fork_id, conv_id, "the fork is a NEW conversation: {fork}");

    let (status, conv) = get_parsed(&forest.client, &format!("{}/conversations/{fork_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    let messages = conv["messages"].as_array().expect("the forked conversation carries its messages");
    let synthetics: Vec<Value> = messages.iter().filter(|m| m["role"] == json!("synthetic")).cloned().collect();
    assert_eq!(synthetics.len(), 1, "the clone carries exactly one cloned notice: {conv}");
    let n_clone = &synthetics[0];
    let n_clone_id = n_clone["id"].as_str().expect("the cloned notice carries an id").to_string();

    assert_eq!(
        n_clone["variant"],
        json!(1),
        "the cloned notice is at variant 1 (the forking.rs renumbering fix): {n_clone}"
    );
    let n_parent_id =
        n_clone["parent_message_id"].as_str().expect("the cloned notice has a parent (the cloned U node)").to_string();
    let u_clone = messages
        .iter()
        .find(|m| m["id"] == json!(n_parent_id))
        .unwrap_or_else(|| panic!("the cloned notice's parent must be in the fork: {conv}"))
        .clone();
    assert_eq!(u_clone["role"], json!("user"), "the cloned notice hangs under a cloned U node: {u_clone}");
    assert_eq!(
        u_clone["branch_viewed_child_variant"],
        json!(1),
        "the cloned U's bvcv is 1 (its viewed child is the cloned notice): {u_clone}"
    );

    let head_clone: Vec<Value> =
        messages.iter().filter(|m| m["parent_message_id"] == json!(n_clone_id)).cloned().collect();
    assert_eq!(head_clone.len(), 1, "the cloned notice has exactly one child (the cloned head): {conv}");
    let head_clone = &head_clone[0];
    let head_clone_id = head_clone["id"].as_str().expect("the cloned head carries an id").to_string();
    assert_eq!(head_clone["variant"], json!(1), "the cloned head is variant 1 under the cloned notice: {head_clone}");
    assert_eq!(
        head_clone["run_id"],
        json!(format!("r_{head_clone_id}")),
        "the cloned head's run_id is 'r_' || its own id: {head_clone}"
    );

    assert_eq!(
        n_clone["run_id"],
        json!(format!("r_{head_clone_id}")),
        "the cloned notice carries the cloned run's run_id (the branch-flow N is a run member): {n_clone}"
    );

    let (status, val) = forest.validate("forked_noticed").await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&val, "/violations", &json!([]));

    delete_app(&forest.client, &forest.base_url, &app_id).await;
}

#[tokio::test]
async fn delete_noticed_run_single_mode_removes_notice_and_repacks() {
    let mut forest = Forest::fresh().await;
    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;

    let spec = TreeSpec::new("delete_noticed_run_single_mode_removes_notice_and_repacks")
        .root_user(format!("{} show me this application", mock::app_refetch(&[&app_id])))
        .root_assy("mock: hi")
        .root_tools(["get_application"])
        .chat(ChatOp {
            target: "$root_assistant",
            message: "is it still the same?",
            user: "",
            assy: "",
            tools: vec!["get_application".into()],
        })
        .bump_app(app_id.clone(), json!({ "job_title": "Senior Backend Engineer" }))
        .branch(BranchOp { target: "$root_assistant_chat_0_assy", assy: "", tools: vec!["get_application".into()] })
        .delete("$root_assistant_chat_0_assy_branch_0", DeleteMode::Single);
    let forest = forest.grow(spec).await;
    let conv_id = forest.first_conv_id();

    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    let u1_id = turn1["user_message_id"].as_str().expect("turn 1 carries a user_message_id (the U node)").to_string();
    assert_turn1_read_marker(turn1, &app_id);

    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    asserts::field(turn2, "/new_messages/0/role", &json!("user"));
    let u2_id = turn2["user_message_id"].as_str().expect("turn 2 carries a user_message_id (the U node)").to_string();
    let head2_id = turn2["assistant_message_id"]
        .as_str()
        .expect("turn 2 carries an assistant_message_id (the single-text run2 head)")
        .to_string();

    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(2));

    let branch =
        forest.op_response("$root_assistant_chat_0_assy_branch_0").expect("the branch op response is recorded");
    let new_messages = &branch["new_messages"];
    let arr = new_messages.as_array().expect("branch new_messages is an array");
    let notice = arr.first().expect("a stale branch's new_messages is non-empty");
    asserts::field(branch, "/new_messages/0/role", &json!("synthetic"));
    let notice_id = notice["id"].as_str().expect("the notice node carries an id").to_string();
    let v2_head = arr.get(1).expect("the notice is followed by the new run head");
    let v2_head_id = v2_head["id"].as_str().expect("the new run head carries an id").to_string();

    let delete_val = forest
        .op_response("$root_assistant_chat_0_assy_branch_0_delete_0")
        .expect("the delete op response is recorded");
    asserts::field(delete_val, "/status", &json!("deleted"));

    let resp_bvcv = &delete_val["branch_viewed_child_variant"];
    assert_eq!(resp_bvcv[&u2_id], json!(1), "U2's bvcv clamps to v1 (the only surviving child): {delete_val}");
    assert_eq!(resp_bvcv[&u1_id], json!(1), "U1's entry is untouched: {delete_val}");
    assert_eq!(
        resp_bvcv.as_object().expect("the post-op bvcv map is an object").len(),
        2,
        "the post-op map carries exactly U1 + U2 (both still have children): {delete_val}"
    );

    let (status, conv) = get_parsed(&forest.client, &format!("{}/conversations/{conv_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    let messages = conv["messages"].as_array().expect("the conversation carries its messages");
    let has_row = |id: &str| messages.iter().any(|m| m["id"] == json!(id));
    assert!(!has_row(&notice_id), "the staleness notice is deleted (it is the run's topmost node): {conv}");
    assert!(!has_row(&v2_head_id), "the new run head is deleted: {conv}");
    let synthetics: Vec<Value> = messages.iter().filter(|m| m["role"] == json!("synthetic")).cloned().collect();
    assert!(synthetics.is_empty(), "no synthetic nodes remain in the conversation: {synthetics:?}");
    let head2_row = messages
        .iter()
        .find(|m| m["id"] == json!(head2_id))
        .unwrap_or_else(|| panic!("v1 (the surviving sibling run) must survive: {conv}"))
        .clone();
    assert_eq!(head2_row["variant"], json!(1), "v1 is repacked dense to variant 1: {head2_row}");
    assert_eq!(head2_row["parent_message_id"], json!(u2_id), "v1 still hangs under U2: {head2_row}");
    assert_eq!(head2_row["run_id"], json!(format!("r_{head2_id}")), "v1's run_id is intact: {head2_row}");
    let u2_row =
        messages.iter().find(|m| m["id"] == json!(u2_id)).unwrap_or_else(|| panic!("U2 must survive: {conv}")).clone();
    assert_eq!(u2_row["branch_viewed_child_variant"], json!(1), "U2's stored bvcv is clamped to 1: {u2_row}");
    let mut expected_map = json!({});
    expected_map[u1_id.clone()] = json!(1);
    expected_map[u2_id.clone()] = json!(1);
    asserts::field(&conv, "/branch_viewed_child_variant", &expected_map);

    delete_app(&forest.client, &forest.base_url, &app_id).await;
}

#[tokio::test]
async fn delete_noticed_run_sibling_set_mode_removes_all_runs() {
    let mut forest = Forest::fresh().await;
    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;

    let spec = TreeSpec::new("delete_noticed_run_sibling_set_mode_removes_all_runs")
        .root_user(format!("{} show me this application", mock::app_refetch(&[&app_id])))
        .root_assy("mock: hi")
        .root_tools(["get_application"])
        .chat(ChatOp {
            target: "$root_assistant",
            message: "is it still the same?",
            user: "",
            assy: "",
            tools: vec!["get_application".into()],
        })
        .bump_app(app_id.clone(), json!({ "job_title": "Senior Backend Engineer" }))
        .branch(BranchOp { target: "$root_assistant_chat_0_assy", assy: "", tools: vec!["get_application".into()] })
        .delete("$root_assistant_chat_0_assy_branch_0", DeleteMode::SiblingSet);
    let forest = forest.grow(spec).await;
    let conv_id = forest.first_conv_id();

    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    let u1_id = turn1["user_message_id"].as_str().expect("turn 1 carries a user_message_id (the U node)").to_string();
    assert_turn1_read_marker(turn1, &app_id);

    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    asserts::field(turn2, "/new_messages/0/role", &json!("user"));
    let u2_id = turn2["user_message_id"].as_str().expect("turn 2 carries a user_message_id (the U node)").to_string();
    let head2_id = turn2["assistant_message_id"]
        .as_str()
        .expect("turn 2 carries an assistant_message_id (the single-text run2 head)")
        .to_string();

    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(2));

    let branch =
        forest.op_response("$root_assistant_chat_0_assy_branch_0").expect("the branch op response is recorded");
    let new_messages = &branch["new_messages"];
    let arr = new_messages.as_array().expect("branch new_messages is an array");
    let notice = arr.first().expect("a stale branch's new_messages is non-empty");
    asserts::field(branch, "/new_messages/0/role", &json!("synthetic"));
    let notice_id = notice["id"].as_str().expect("the notice node carries an id").to_string();
    let v2_head = arr.get(1).expect("the notice is followed by the new run head");
    let v2_head_id = v2_head["id"].as_str().expect("the new run head carries an id").to_string();

    let delete_val = forest
        .op_response("$root_assistant_chat_0_assy_branch_0_delete_0")
        .expect("the delete op response is recorded");
    asserts::field(delete_val, "/status", &json!("deleted"));

    let resp_bvcv = &delete_val["branch_viewed_child_variant"];
    assert!(resp_bvcv.get(&u2_id).is_none(), "U2 became a leaf, so its key is dropped: {delete_val}");
    assert_eq!(resp_bvcv[&u1_id], json!(1), "U1's entry is untouched: {delete_val}");
    assert_eq!(
        resp_bvcv.as_object().expect("the post-op bvcv map is an object").len(),
        1,
        "the post-op map carries only U1: {delete_val}"
    );

    let (status, conv) = get_parsed(&forest.client, &format!("{}/conversations/{conv_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    let messages = conv["messages"].as_array().expect("the conversation carries its messages");
    let has_row = |id: &str| messages.iter().any(|m| m["id"] == json!(id));
    assert!(!has_row(&notice_id), "the staleness notice is deleted: {conv}");
    assert!(!has_row(&v2_head_id), "the noticed run head is deleted: {conv}");
    assert!(!has_row(&head2_id), "the surviving sibling run v1 is deleted (sibling-set mode): {conv}");
    let synthetics: Vec<Value> = messages.iter().filter(|m| m["role"] == json!("synthetic")).cloned().collect();
    assert!(synthetics.is_empty(), "no synthetic nodes remain: {synthetics:?}");
    let u2_row = messages
        .iter()
        .find(|m| m["id"] == json!(u2_id))
        .unwrap_or_else(|| panic!("U2 must survive (the anchor is not deleted): {conv}"))
        .clone();
    assert_eq!(u2_row["role"], json!("user"), "U2 survives as a leaf: {u2_row}");
    let mut expected_map = json!({});
    expected_map[u1_id.clone()] = json!(1);
    asserts::field(&conv, "/branch_viewed_child_variant", &expected_map);

    delete_app(&forest.client, &forest.base_url, &app_id).await;
}

/// The fork's per-node `run_id` is re-derived from the source node's stored
/// `run_id`, not from tree position / role. A run-boundary node (source
/// `run_id` NULL — the root U) clones with `run_id` NULL; a run member (source
/// `run_id` SET, `'r_' || <source head id>`) clones with the RECOMPUTED cloned
/// run's `run_id` (`'r_' || <cloned head id>`).
///
/// Part (a) — the chat-flow kind notice is a MEMBER of the user run (source
/// `run_id` = `'r_' || <U id>`), so the clone must carry the RECOMPUTED
/// user-run id (`'r_' || <cloned U id>`) — not NULL, and not the assistant
/// run's id (which a positional re-derivation — "the next node is the head" —
/// would produce).
///
/// Part (b) — the branch-flow case: the branch-flow notice is a run member
/// (`run_id` SET in the source), so the cloned notice must carry the
/// RECOMPUTED cloned run's id (`'r_' || <cloned head id>`) — the member →
/// recomputed pin for a notice inside a run.
///
/// Part (c) — the head-not-in-prefix edge: forking AT the branch-flow notice
/// (its head truncated out of the clone prefix). The notice's `run_id` is SET
/// in the source, but its head is not in the clone, so the source-head-id →
/// cloned-head-id map has no entry and the cloned notice maps to `run_id` NULL
/// (a boundary marker with no following run) — not a recomputed id, not a
/// panic. This edge is unreachable via the frontend (a synthetic notice
/// renders with no Fork affordance); it is a defensive safety net against a
/// hand-crafted fork request.
#[tokio::test]
async fn fork_preserves_run_id_shape_insight_and_branch_flow() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    {
        let forest = Forest::fresh()
            .await
            .grow(
                TreeSpec::new("Fork Insight Run-Id Shape")
                    .root_user("hi")
                    .root_assy("mock: hi")
                    .root_kind("insight")
                    .fork("$root_assistant", "forked_insight")
                    .expect_status(StatusCode::OK),
            )
            .await;

        let root = forest.op_response("root_chat").expect("the root chat recorded its response");
        let conv_id = root["conversation_id"].as_str().expect("the creation carries a conversation_id").to_string();
        let u0_id =
            root["user_message_id"].as_str().expect("the creation carries a user_message_id (the root U)").to_string();
        let fork = forest.op_response("$root_assistant_fork_0").expect("the fork op recorded its response");
        let fork_id = fork["id"].as_str().expect("the fork response carries a new conversation id").to_string();

        let (status, source) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
        asserts::status(status, StatusCode::OK);
        let source_messages = source["messages"].as_array().expect("the source carries its messages");
        let notice = source_messages
            .iter()
            .find(|m| m["role"] == json!("synthetic"))
            .unwrap_or_else(|| panic!("the insight conversation carries the kind notice: {source}"))
            .clone();
        assert_eq!(
            notice["run_id"],
            json!(format!("r_{u0_id}")),
            "the source kind notice is a run member of the user run (run_id 'r_' || the root U's id): {notice}"
        );
        assert_eq!(notice["parent_message_id"], json!(u0_id), "the kind notice hangs off the root U: {notice}");

        let (status, conv) = get_parsed(&client, &format!("{base_url}/conversations/{fork_id}")).await;
        asserts::status(status, StatusCode::OK);
        let messages = conv["messages"].as_array().expect("the forked conversation carries its messages");
        let synthetics: Vec<Value> = messages.iter().filter(|m| m["role"] == json!("synthetic")).cloned().collect();
        assert_eq!(synthetics.len(), 1, "the clone carries exactly one cloned kind notice: {conv}");
        let n_clone = &synthetics[0];
        let n_parent_id =
            n_clone["parent_message_id"].as_str().expect("the cloned notice has a parent (the cloned U)").to_string();
        let u_clone = messages
            .iter()
            .find(|m| m["id"] == json!(n_parent_id))
            .unwrap_or_else(|| panic!("the cloned notice's parent must be in the fork: {conv}"))
            .clone();
        assert_eq!(u_clone["role"], json!("user"), "the cloned notice hangs under a cloned U node: {u_clone}");
        assert_eq!(
            n_clone["run_id"],
            json!(format!("r_{n_parent_id}")),
            "the cloned kind notice is a run member of the cloned user run (run_id 'r_' || the cloned U's id): {n_clone}"
        );
        assert_eq!(
            u_clone["run_id"],
            json!(Value::Null),
            "the cloned U (the user run's head) is a run-boundary node (run_id NULL): {u_clone}"
        );
    }

    {
        let base = setup_branch_base(&client, &base_url).await;
        cleanup.track(&base.conv_id);
        let state = establish_noticed_branch(&client, &base_url, base).await;

        let fork_point = state.branch["assistant_message_id"]
            .as_str()
            .expect("the branch carries an assistant_message_id (its final text node)")
            .to_string();
        let mut fork_body = json!({ "forking_point_id": fork_point });
        fork_body["branch_viewed_child_variant"] = state.branch["branch_viewed_child_variant"].clone();
        let (status, fork_text) =
            post_json_status(&client, &format!("{base_url}/conversations/{}/fork", state.conv_id), &fork_body).await;
        asserts::status(status, StatusCode::OK);
        let fork: Value = serde_json::from_str(&fork_text).expect("fork body is JSON");
        let fork_id = fork["id"].as_str().expect("the fork response carries a new conversation id").to_string();
        cleanup.track(&fork_id);

        let (status, conv) = get_parsed(&client, &format!("{base_url}/conversations/{fork_id}")).await;
        asserts::status(status, StatusCode::OK);
        let messages = conv["messages"].as_array().expect("the forked conversation carries its messages");
        let synthetics: Vec<Value> = messages.iter().filter(|m| m["role"] == json!("synthetic")).cloned().collect();
        assert_eq!(synthetics.len(), 1, "the clone carries exactly one cloned branch-flow notice: {conv}");
        let n_clone = &synthetics[0];
        let n_clone_id = n_clone["id"].as_str().expect("the cloned notice carries an id").to_string();
        let head_clone: Vec<Value> =
            messages.iter().filter(|m| m["parent_message_id"] == json!(n_clone_id)).cloned().collect();
        assert_eq!(head_clone.len(), 1, "the cloned notice has exactly one child (the cloned head): {conv}");
        let head_clone_id = head_clone[0]["id"].as_str().expect("the cloned head carries an id").to_string();
        assert_eq!(
            n_clone["run_id"],
            json!(format!("r_{head_clone_id}")),
            "the cloned branch-flow notice carries the cloned run's run_id ('r_' || the cloned head's id): {n_clone}"
        );

        // The cloned branch-flow notice N hangs directly under the U (so a
        // POSITIONAL prev-role check would call it a branching point), but its
        // `run_id` is the assistant run's — not the user run's — so the
        // run_id-based discriminator (handlers/forking.rs builds the fork
        // map; tree.rs the GET map) correctly EXCLUDES it. The fork response's
        // dense bvcv map must therefore (a) NOT key N and (b) AGREE with the
        // post-fork GET's map (both built from the run_id-based
        // discriminator).
        let fork_bvcv = &fork["branch_viewed_child_variant"];
        assert!(
            fork_bvcv.get(n_clone_id.as_str()).is_none(),
            "the fork response's dense bvcv map must NOT key the cloned branch-flow notice N (a run member, not a branching point): {fork_bvcv}"
        );
        let get_bvcv = &conv["branch_viewed_child_variant"];
        asserts::field(&fork, "/branch_viewed_child_variant", get_bvcv);

        delete_app(&client, &base_url, &state.app_id).await;
    }

    // Part (c): the head-not-in-prefix edge — forking AT the branch-flow notice
    // (its head truncated out of the clone prefix). The notice's `run_id` is SET
    // in the source (`'r_' || <head id>`), but the head is not in the clone, so
    // the source-head-id → cloned-head-id map has no entry and the cloned
    // notice maps to `run_id` NULL (a boundary marker with no following run) —
    // not a recomputed id, and not a panic.
    //
    // This edge is UNREACHABLE via the frontend: a synthetic notice renders with
    // no Fork affordance (a chat-flow notice is a standalone chrome-less card,
    // `appendNotice`; a branch-flow notice is a chrome-less in-card member whose
    // chrome lives only on the run's terminal leaf). It is a defensive safety
    // net against a hand-crafted fork request, not a user flow.
    {
        let base = setup_branch_base(&client, &base_url).await;
        cleanup.track(&base.conv_id);
        let state = establish_noticed_branch(&client, &base_url, base).await;

        let mut fork_body = json!({ "forking_point_id": state.notice_id });
        fork_body["branch_viewed_child_variant"] = state.branch["branch_viewed_child_variant"].clone();
        let (status, fork_text) =
            post_json_status(&client, &format!("{base_url}/conversations/{}/fork", state.conv_id), &fork_body).await;
        asserts::status(status, StatusCode::OK);
        let fork: Value = serde_json::from_str(&fork_text).expect("fork body is JSON");
        let fork_id = fork["id"].as_str().expect("the fork response carries a new conversation id").to_string();
        cleanup.track(&fork_id);

        let (status, conv) = get_parsed(&client, &format!("{base_url}/conversations/{fork_id}")).await;
        asserts::status(status, StatusCode::OK);
        let messages = conv["messages"].as_array().expect("the forked conversation carries its messages");
        let synthetics: Vec<Value> = messages.iter().filter(|m| m["role"] == json!("synthetic")).cloned().collect();
        assert_eq!(synthetics.len(), 1, "the clone carries exactly one cloned branch-flow notice: {conv}");
        let n_clone = &synthetics[0];
        let n_clone_id = n_clone["id"].as_str().expect("the cloned notice carries an id").to_string();
        assert_eq!(
            n_clone["run_id"],
            json!(Value::Null),
            "the cloned branch-flow notice (head truncated out of the prefix) maps to run_id NULL: {n_clone}"
        );
        let n_children: Vec<Value> =
            messages.iter().filter(|m| m["parent_message_id"] == json!(n_clone_id)).cloned().collect();
        assert_eq!(
            n_children.len(),
            0,
            "the cloned branch-flow notice is a leaf (its head was truncated out of the prefix): {conv}"
        );
        let n_parent_id =
            n_clone["parent_message_id"].as_str().expect("the cloned notice has a parent (the cloned U)").to_string();
        let u_clone = messages
            .iter()
            .find(|m| m["id"] == json!(n_parent_id))
            .unwrap_or_else(|| panic!("the cloned notice's parent must be in the fork: {conv}"))
            .clone();
        assert_eq!(u_clone["role"], json!("user"), "the cloned notice hangs under a cloned U node: {u_clone}");
        assert_eq!(
            u_clone["run_id"],
            json!(Value::Null),
            "the cloned U is a run-boundary node (run_id NULL): {u_clone}"
        );

        delete_app(&client, &base_url, &state.app_id).await;
    }
}
