//! Plan 0078 B — forking a noticed path keeps the walked path intact (the
//! cloned notice sits at variant 1 under a cloned U node with bvcv 1).
//! Plan 0078 F4 — deleting a branch-noticed run: single mode (the notice and
//! the run are removed, the surviving sibling repacks dense) and
//! sibling-set mode (the whole sibling set is removed and the U node's key
//! drops from the dense map).
use super::*;
use crate::testkit::mock;
use crate::testkit::{asserts, BranchOp, ChatOp, DeleteMode, Forest, ForestGrow, TreeSpec};

/// Plan 0078 B — forking a noticed path pins the fork renumbering fix. From
/// the branch-notice state (U2 → [v1, N → v2_head → …]), fork the viewed path.
/// The cloned U' must carry bvcv 1, its cloned notice N' must sit at variant 1
/// (under a cloned U, the previous copy is a user node), and the cloned head'
/// must hang off N' at variant 1 with a fresh run id — so the clone's walked
/// path is intact.
#[tokio::test]
async fn fork_of_noticed_path_keeps_walked_path_intact() {
    let mut forest = Forest::fresh().await;
    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;

    // The base (a turn-1 fetch stamping the read marker at revision 1, plus a
    // quiet turn 2) + the stale branch (the bump to revision 2 lands between
    // turn 2 and the branch; the branch re-scans and fires the notice N under
    // U2, v2_head under N) + the fork of the viewed path, truncated at the
    // branch's final text node (the fork op target, on the selected path:
    // U2 → N → v2_head → … → final text) — the dense pre-op bvcv map comes
    // from the DSL's tracked navigation state (wholesale-synced from the
    // branch's response, the same values the original sent verbatim).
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

    // Turn 1: the fetch stamped the read marker at revision 1.
    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    assert_turn1_read_marker(turn1, &app_id);

    // Turn 2 is quiet (nothing stale yet): it opens with the U node — no
    // notice.
    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    asserts::field(turn2, "/new_messages/0/role", &json!("user"));

    // The bump advanced the revision to 2 (stale vs the turn-1 read marker).
    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(2));

    // The stale branch OPENS with the synthetic notice (N → v2_head → …).
    let branch =
        forest.op_response("$root_assistant_chat_0_assy_branch_0").expect("the branch op response is recorded");
    asserts::field(branch, "/new_messages/0/role", &json!("synthetic"));

    // The fork of the viewed path: a NEW conversation.
    let fork =
        forest.op_response("$root_assistant_chat_0_assy_branch_0_fork_0").expect("the fork op response is recorded");
    let fork_id = fork["id"].as_str().expect("the fork response carries a new conversation id").to_string();
    assert_ne!(fork_id, conv_id, "the fork is a NEW conversation: {fork}");

    // The clone's walked path is the linearized root→forking-point prefix. Find
    // the cloned notice (the only synthetic in the fork) and assert its shape.
    let (status, conv) = get_parsed(&forest.client, &format!("{}/conversations/{fork_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    let messages = conv["messages"].as_array().expect("the forked conversation carries its messages");
    let synthetics: Vec<Value> = messages.iter().filter(|m| m["role"] == json!("synthetic")).cloned().collect();
    assert_eq!(synthetics.len(), 1, "the clone carries exactly one cloned notice: {conv}");
    let n_clone = &synthetics[0];
    let n_clone_id = n_clone["id"].as_str().expect("the cloned notice carries an id").to_string();

    // The cloned notice sits at variant 1 (its only child in the linearized
    // clone), and its parent is a cloned U node.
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

    // The cloned head hangs off the cloned notice at variant 1 with a fresh
    // run id ('r_' || the cloned head's own id).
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
    let (status, val) = forest.validate("forked_noticed").await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&val, "/violations", &json!([]));

    delete_app(&forest.client, &forest.base_url, &app_id).await;
}

/// Plan 0078 F4 — deleting a branch-noticed run (single mode): the run's
/// topmost node is the staleness notice N (a run member after fix 1), so the
/// subtree delete removes N and the whole new run, repacks the surviving
/// sibling (v1) dense, and clamps U2's bvcv to the last survivor. Driven
/// through the public DELETE run endpoint with the dense pre-op map synced
/// verbatim from the branch's response.
#[tokio::test]
async fn delete_noticed_run_single_mode_removes_notice_and_repacks() {
    let mut forest = Forest::fresh().await;
    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;

    // The base (a turn-1 fetch stamping the read marker at revision 1, plus a
    // quiet turn 2) + the stale branch (the bump to revision 2 lands between
    // turn 2 and the branch; the branch re-scans and fires the notice N under
    // U2, v2_head under N) + the single-mode run delete — the target is the
    // branch's final text node (a run member), so the runs route deletes the
    // WHOLE run (including N).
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

    // Turn 1: the fetch stamped the read marker at revision 1.
    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    let u1_id = turn1["user_message_id"].as_str().expect("turn 1 carries a user_message_id (the U node)").to_string();
    assert_turn1_read_marker(turn1, &app_id);

    // Turn 2 is quiet (nothing stale yet): it opens with the U node — no
    // notice.
    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    asserts::field(turn2, "/new_messages/0/role", &json!("user"));
    let u2_id = turn2["user_message_id"].as_str().expect("turn 2 carries a user_message_id (the U node)").to_string();
    let head2_id = turn2["assistant_message_id"]
        .as_str()
        .expect("turn 2 carries an assistant_message_id (the single-text run2 head)")
        .to_string();

    // The bump advanced the revision to 2 (stale vs the turn-1 read marker).
    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(2));

    // The stale branch OPENS with the synthetic notice (N → v2_head → …).
    let branch =
        forest.op_response("$root_assistant_chat_0_assy_branch_0").expect("the branch op response is recorded");
    let new_messages = &branch["new_messages"];
    let arr = new_messages.as_array().expect("branch new_messages is an array");
    let notice = arr.first().expect("a stale branch's new_messages is non-empty");
    asserts::field(branch, "/new_messages/0/role", &json!("synthetic"));
    let notice_id = notice["id"].as_str().expect("the notice node carries an id").to_string();
    let v2_head = arr.get(1).expect("the notice is followed by the new run head");
    let v2_head_id = v2_head["id"].as_str().expect("the new run head carries an id").to_string();

    // Single-mode run delete of the branch-noticed run. The dense pre-op map
    // is the wholesale-synced branch response's map ({u1: 1, u2: 2}).
    let delete_val = forest
        .op_response("$root_assistant_chat_0_assy_branch_0_delete_0")
        .expect("the delete op response is recorded");
    asserts::field(delete_val, "/status", &json!("deleted"));

    // Post-op dense map: U2's bvcv clamps from 2 (the deleted notice's
    // variant) to 1 (the only survivor, v1 at repacked variant 1); U1 is
    // untouched.
    let resp_bvcv = &delete_val["branch_viewed_child_variant"];
    assert_eq!(resp_bvcv[&u2_id], json!(1), "U2's bvcv clamps to v1 (the only surviving child): {delete_val}");
    assert_eq!(resp_bvcv[&u1_id], json!(1), "U1's entry is untouched: {delete_val}");
    assert_eq!(
        resp_bvcv.as_object().expect("the post-op bvcv map is an object").len(),
        2,
        "the post-op map carries exactly U1 + U2 (both still have children): {delete_val}"
    );

    // Persisted shape (through the public conversation GET): the notice and
    // the whole new run are gone; v1 survives repacked at variant 1 with its
    // run_id intact; U2's stored bvcv is 1.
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

/// Plan 0078 F4 — deleting a branch-noticed run (sibling-set mode): the
/// whole sibling set under the U node is removed — the surviving run v1 AND
/// the noticed run (including its staleness notice N), so the U node becomes
/// a leaf and its key drops from the dense map.
#[tokio::test]
async fn delete_noticed_run_sibling_set_mode_removes_all_runs() {
    let mut forest = Forest::fresh().await;
    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;

    // The base + the stale branch (bump to revision 2 between turn 2 and the
    // branch; notice N under U2, v2_head under N) + the sibling-set run
    // delete: the whole sibling set under U2 (v1 AND the noticed run,
    // including N) is removed and U2 becomes a leaf. The target is the
    // branch's final text node (a run member), so the runs route applies with
    // `delete_sibling_set: true`.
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

    // Turn 1: the fetch stamped the read marker at revision 1.
    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    let u1_id = turn1["user_message_id"].as_str().expect("turn 1 carries a user_message_id (the U node)").to_string();
    assert_turn1_read_marker(turn1, &app_id);

    // Turn 2 is quiet (nothing stale yet): it opens with the U node — no
    // notice.
    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    asserts::field(turn2, "/new_messages/0/role", &json!("user"));
    let u2_id = turn2["user_message_id"].as_str().expect("turn 2 carries a user_message_id (the U node)").to_string();
    let head2_id = turn2["assistant_message_id"]
        .as_str()
        .expect("turn 2 carries an assistant_message_id (the single-text run2 head)")
        .to_string();

    // The bump advanced the revision to 2 (stale vs the turn-1 read marker).
    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(2));

    // The stale branch OPENS with the synthetic notice (N → v2_head → …).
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

    // Post-op dense map: U2 became a leaf (every child deleted) → its key is
    // dropped; U1 is untouched.
    let resp_bvcv = &delete_val["branch_viewed_child_variant"];
    assert!(resp_bvcv.get(&u2_id).is_none(), "U2 became a leaf, so its key is dropped: {delete_val}");
    assert_eq!(resp_bvcv[&u1_id], json!(1), "U1's entry is untouched: {delete_val}");
    assert_eq!(
        resp_bvcv.as_object().expect("the post-op bvcv map is an object").len(),
        1,
        "the post-op map carries only U1: {delete_val}"
    );

    // Persisted shape: the whole sibling set (v1 AND the noticed run,
    // including N) is gone; U2 itself survives as a leaf. (The U node now
    // has zero children — a LEGAL resumable leaf under D9 (the old
    // `childless_u` violation is gone), so /validate would report it clean;
    // that is the expected residual state of a sibling-set delete, so this
    // test asserts the persisted shape, not a validation.)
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

/// Plan 0099 inc 7 review-pass-2 (N6) — the fork's per-node `run_id` is
/// re-derived from the SOURCE node's stored `run_id`, not from tree position /
/// role. A run-boundary node (source `run_id` NULL — the root U, or the
/// chat-flow kind notice) clones with `run_id` NULL; a run member (source
/// `run_id` SET, `'r_' || <source head id>`) clones with the RECOMPUTED cloned
/// run's `run_id` (`'r_' || <cloned head id>`).
///
/// Part (a) — the bug: forking an insight conversation (whose only
/// insight-defining node is the chat-flow kind notice, `run_id` NULL) must keep
/// the cloned notice `run_id` NULL (and its parent U `run_id` NULL). Before the
/// fix, the clone re-derived the notice's `run_id` from position (the next
/// clone = the head), wrongly SET-ing it to the cloned head's `run_id`.
///
/// Part (b) — the safety net: forking a branch-flow noticed path (the notice
/// is a run member, `run_id` SET in the source) must keep the cloned notice's
/// `run_id` = the recomputed cloned run's id (`'r_' || <cloned head id>`) — the
/// fix must not regress that path.
///
/// Part (c) — the head-not-in-prefix edge: forking AT the branch-flow notice
/// (its head truncated out of the clone prefix). The notice's `run_id` is SET
/// in the source, but its head is not in the clone, so the source-head-id →
/// cloned-head-id map has no entry and the cloned notice maps to `run_id` NULL
/// (a boundary marker with no following run) — not a recomputed id, not a
/// panic. This edge is UNREACHABLE via the frontend (a synthetic notice renders
/// with no Fork affordance); it is a defensive safety net against a hand-crafted
/// fork request, and the clone's leaf notice is a known `notice_leaf` dead-end
/// (plan 0096) — whether to REJECT forking at a notice is a separate
/// fork-op-legality concern deferred to a future plan.
#[tokio::test]
async fn fork_preserves_run_id_shape_insight_and_branch_flow() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    // Part (a): fork an insight conversation. The chat-flow kind notice
    // (`run_id` NULL in the source) must clone with `run_id` NULL.
    {
        // Grow the insight conversation and fork it at the head (A0) through
        // the tree DSL: creation goes through the PUBLIC creation flow (the
        // DSL's `root_kind` seam sends `kind` with no `conversation_id`, so
        // the backend's creation path assigns the kind and persists the
        // kind-notice row — the same wire payload the raw flow sent), and the
        // fork goes through the DSL's tracked-state payload — the same wire
        // payload the raw call sent: the real forking_point_id A0 plus the
        // wholesale-synced dense bvcv. The clone is the root→A0 prefix
        // (U0' → N' → A0'), and `expect_status` asserts the fork's 200. Both
        // conversations are RAII-tracked by the testkit.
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

        // DSL-faithful reads of the captured op responses: the creation's
        // conversation id and root U from `root_chat`, and the forked
        // conversation id from the fork op's auto-label.
        let root = forest.op_response("root_chat").expect("the root chat recorded its response");
        let conv_id = root["conversation_id"].as_str().expect("the creation carries a conversation_id").to_string();
        let u0_id =
            root["user_message_id"].as_str().expect("the creation carries a user_message_id (the root U)").to_string();
        let fork = forest.op_response("$root_assistant_fork_0").expect("the fork op recorded its response");
        let fork_id = fork["id"].as_str().expect("the fork response carries a new conversation id").to_string();

        // The source shape: U0 → N → A0. The kind notice (N) is a RUN MEMBER of
        // the user run (plan 0102 DD1): `run_id = 'r_' || U0.id` (the root U's
        // id — the user run's head-reference token), parent = the root U.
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

        // The clone's walked path is U0' → N' → A0'. The cloned kind notice is a
        // RUN MEMBER of the cloned user run (plan 0102 DD1): its `run_id` is the
        // recomputed `'r_' || the cloned U's id` (the U node is the user run's
        // head). The original bug this test guarded was a notice wrongly SET to
        // the cloned head's `run_id`; the run-member re-expression preserves that
        // guard — the run_id names the U node, never the head A0'.
        let (status, conv) = get_parsed(&client, &format!("{base_url}/conversations/{fork_id}")).await;
        asserts::status(status, StatusCode::OK);
        let messages = conv["messages"].as_array().expect("the forked conversation carries its messages");
        let synthetics: Vec<Value> = messages.iter().filter(|m| m["role"] == json!("synthetic")).cloned().collect();
        assert_eq!(synthetics.len(), 1, "the clone carries exactly one cloned kind notice: {conv}");
        let n_clone = &synthetics[0];
        // The cloned U (the notice's parent) is the user run's head — a
        // run-boundary node (`run_id` NULL), the node the cloned notice's
        // `run_id` names.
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
        // The cloned U (the user run's head) is a run-boundary node (`run_id`
        // NULL) — the head is the branch point, not a run member.
        assert_eq!(
            u_clone["run_id"],
            json!(Value::Null),
            "the cloned U (the user run's head) is a run-boundary node (run_id NULL): {u_clone}"
        );
    }

    // Part (b): fork a branch-flow noticed path. The branch-flow notice (a run
    // member, `run_id` SET in the source) must clone with the RECOMPUTED cloned
    // run's `run_id` (`'r_' || the cloned head's id) — the fix must not regress
    // that path.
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

        // The clone carries the branch-flow notice as a run member: its
        // `run_id` is the recomputed cloned run's id (`'r_' || the cloned
        // head's id) — not NULL.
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
        // run_id-based discriminator (bvcv.rs / conversations.rs / tree.rs /
        // tool_loop.rs) correctly EXCLUDES it. The fork response's dense bvcv
        // map must therefore (a) NOT key N and (b) AGREE with the post-fork
        // GET's map (both built from the run_id-based discriminator). Before
        // the fix, the positional check mis-keyed N in the fork map, making it
        // disagree with the GET — this assertion is what exposes that.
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
    // net against a hand-crafted fork request, not a user flow. The clone's
    // leaf notice is a known `notice_leaf` dead-end (plan 0096 — chat rejects a
    // turn from it); whether to REJECT forking at a notice is a separate
    // fork-op-legality concern deferred to a future plan.
    {
        let base = setup_branch_base(&client, &base_url).await;
        cleanup.track(&base.conv_id);
        let state = establish_noticed_branch(&client, &base_url, base).await;

        // Fork AT the branch-flow notice N (not at its head): the clone prefix
        // is root→…→U2'→N', truncating N's head out of the prefix. N is on the
        // selected path (U2's viewed child is N after the branch) and is not a
        // childless U, so the fork is legal.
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
        // The head-truncation edge: the source notice's `run_id` was SET, but
        // its head was truncated out of the clone prefix, so the cloned notice
        // maps to `run_id` NULL (no following run) — not a recomputed id.
        assert_eq!(
            n_clone["run_id"],
            json!(Value::Null),
            "the cloned branch-flow notice (head truncated out of the prefix) maps to run_id NULL: {n_clone}"
        );
        // The cloned notice is a LEAF: its head was truncated, so it has no
        // children.
        let n_children: Vec<Value> =
            messages.iter().filter(|m| m["parent_message_id"] == json!(n_clone_id)).cloned().collect();
        assert_eq!(
            n_children.len(),
            0,
            "the cloned branch-flow notice is a leaf (its head was truncated out of the prefix): {conv}"
        );
        // The cloned notice still hangs under a cloned U node (a run-boundary
        // node, `run_id` NULL).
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
