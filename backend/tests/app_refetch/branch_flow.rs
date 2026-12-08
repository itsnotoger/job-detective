use super::*;
use crate::testkit::asserts;
use crate::testkit::mock;
use crate::testkit::{BranchOp, ChatOp, Forest, ForestGrow, TreeSpec};

/// Stale branch: the re-scan fires the notice UNDER the U node and the new
/// run head hangs off the notice (U → [v1, N → v2_head]). v1's path stays
/// byte-identical, preserving LLM prefix caching.
#[tokio::test]
async fn branch_notice_under_user_node() {
    let mut forest = Forest::fresh().await;
    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;

    let spec = TreeSpec::new("branch_notice_under_user_node")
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
        .branch(BranchOp { target: "$root_assistant_chat_0_assy", assy: "", tools: vec!["get_application".into()] });
    let forest = forest.grow(spec).await;
    let conv_id = forest.first_conv_id();

    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    let _u1_id = turn1["user_message_id"].as_str().expect("turn 1 carries a user_message_id (the U node)").to_string();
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

    asserts::field(branch, "/parent_message_id", &json!(u2_id));
    asserts::field(branch, "/variant", &json!(2));
    asserts::field(branch, "/conversation_id", &json!(conv_id));
    assert_ne!(
        branch["run_id"],
        json!(format!("r_{head2_id}")),
        "the branch produces a NEW run id (a sibling), not the branched one: {branch}"
    );
    asserts::field(branch, "/new_messages/0/id", &json!(notice_id));

    let notice_text = text_block_text(notice, "branch notice node");
    assert!(notice_text.contains("[System notice]"), "the notice carries the [System notice] preamble: {notice_text}");
    assert!(
        notice_text.contains(&format!("@@jd-app {app_id} notice observed:1 notified:2")),
        "the notice stamps observed 1 -> notified 2: {notice_text}"
    );

    let tool_use = node_by_role(new_messages, "tool_use", "branch");
    let tu_block = block_of_type(&tool_use, "tool_use", "branch tool_use node");
    assert_eq!(tu_block["name"], json!("get_application"), "the re-fetch goes through get_application: {tu_block}");
    assert_eq!(tu_block["input"], json!({ "id": app_id }), "the re-fetch targets the same application: {tu_block}");

    let (status, conv) = get_parsed(&forest.client, &format!("{}/conversations/{conv_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    let messages = conv["messages"].as_array().expect("the conversation carries its messages");
    let row = |id: &str| -> Value {
        messages
            .iter()
            .find(|m| m["id"] == json!(id))
            .unwrap_or_else(|| panic!("node {id} must be in the conversation tree: {conv}"))
            .clone()
    };

    let u_row = row(&u2_id);
    assert_eq!(u_row["role"], json!("user"), "the branch parent is the U node: {u_row}");
    assert_eq!(
        u_row["branch_viewed_child_variant"],
        json!(2),
        "U2's bvcv is repointed to the notice's variant (2): {u_row}"
    );

    let n_row = row(&notice_id);
    assert_eq!(n_row["role"], json!("synthetic"), "the notice is synthetic: {n_row}");
    assert_eq!(
        n_row["parent_message_id"],
        json!(u2_id),
        "the notice hangs UNDER the U node (the 0078 B shape): {n_row}"
    );
    assert_eq!(n_row["variant"], json!(2), "the notice sits at variant 2 (one past v1's variant 1): {n_row}");
    assert_eq!(
        n_row["run_id"],
        json!(format!("r_{v2_head_id}")),
        "the branch-flow notice is a member of the new run: its run_id is the run's id ('r_' || the new head's id): {n_row}"
    );
    assert_eq!(
        n_row["branch_viewed_child_variant"],
        json!(0),
        "the notice is a non-U node (bvcv 0, never keyed): {n_row}"
    );

    let head2_row = row(&head2_id);
    assert_eq!(
        head2_row["parent_message_id"],
        json!(u2_id),
        "v1 (the original run head) is untouched under U2: {head2_row}"
    );
    assert_eq!(head2_row["variant"], json!(1), "v1 keeps variant 1: {head2_row}");
    assert_eq!(head2_row["run_id"], json!(format!("r_{head2_id}")), "v1's run_id is unchanged: {head2_row}");

    let v2_row = row(&v2_head_id);
    assert_eq!(
        v2_row["parent_message_id"],
        json!(notice_id),
        "the new run head hangs off the notice (U → N → head): {v2_row}"
    );
    assert_eq!(v2_row["variant"], json!(1), "the new run head is variant 1 under the notice: {v2_row}");
    assert_eq!(
        v2_row["run_id"],
        json!(format!("r_{v2_head_id}")),
        "the new run head's run_id is 'r_' || its own id: {v2_row}"
    );

    let v2_internal = messages
        .iter()
        .find(|m| m["parent_message_id"] == json!(v2_head_id))
        .unwrap_or_else(|| panic!("the new run head must have a run-internal child: {conv}"))
        .clone();
    assert_eq!(
        v2_internal["run_id"],
        json!(format!("r_{v2_head_id}")),
        "the run-internal member carries the new run's run_id: {v2_internal}"
    );

    delete_app(&forest.client, &forest.base_url, &app_id).await;
}

#[tokio::test]
async fn branch_quiet_head_directly_under_user_node() {
    let mut forest = Forest::fresh().await;
    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;

    let spec = TreeSpec::new("branch_quiet_head_directly_under_user_node")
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
        .branch(BranchOp { target: "$root_assistant_chat_0_assy", assy: "", tools: vec!["get_application".into()] })
        .delete_app(app_id.clone());
    let forest = forest.grow(spec).await;
    let conv_id = forest.first_conv_id();

    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    let _u1_id = turn1["user_message_id"].as_str().expect("turn 1 carries a user_message_id (the U node)").to_string();
    assert_turn1_read_marker(turn1, &app_id);

    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    asserts::field(turn2, "/new_messages/0/role", &json!("user"));
    let u2_id = turn2["user_message_id"].as_str().expect("turn 2 carries a user_message_id (the U node)").to_string();
    let head2_id = turn2["assistant_message_id"]
        .as_str()
        .expect("turn 2 carries an assistant_message_id (the single-text run2 head)")
        .to_string();

    let branch =
        forest.op_response("$root_assistant_chat_0_assy_branch_0").expect("the branch op response is recorded");
    let new_messages = &branch["new_messages"];
    let arr = new_messages.as_array().expect("branch new_messages is an array");
    let first = arr.first().expect("a quiet branch's new_messages is non-empty");
    assert_ne!(first["role"], json!("synthetic"), "a quiet branch must NOT open with a synthetic notice: {first}");
    asserts::field(branch, "/parent_message_id", &json!(u2_id));
    asserts::field(branch, "/variant", &json!(2));
    let v2_head_id = first["id"].as_str().expect("the new run head carries an id").to_string();
    asserts::field(branch, "/run_id", &json!(format!("r_{v2_head_id}")));

    assert_eq!(arr.len(), 1, "the quiet run (no re-fetch) is a single text node: {new_messages}");
    asserts::field(branch, "/new_messages/0/role", &json!("assistant"));

    let (status, conv) = get_parsed(&forest.client, &format!("{}/conversations/{conv_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    let messages = conv["messages"].as_array().expect("the conversation carries its messages");
    let row = |id: &str| -> Value {
        messages
            .iter()
            .find(|m| m["id"] == json!(id))
            .unwrap_or_else(|| panic!("node {id} must be in the conversation tree: {conv}"))
            .clone()
    };

    let any_synthetic = messages.iter().any(|m| m["role"] == json!("synthetic"));
    assert!(!any_synthetic, "a quiet branch must not persist a synthetic notice: {conv}");

    let u_row = row(&u2_id);
    assert_eq!(
        u_row["branch_viewed_child_variant"],
        json!(2),
        "U2's bvcv is repointed to the new head's variant (2): {u_row}"
    );

    let v2_row = row(&v2_head_id);
    assert_eq!(
        v2_row["parent_message_id"],
        json!(u2_id),
        "the new run head hangs directly under U2 (no notice): {v2_row}"
    );
    assert_eq!(v2_row["variant"], json!(2), "the new run head is variant 2 directly under U: {v2_row}");
    assert_eq!(
        v2_row["run_id"],
        json!(format!("r_{v2_head_id}")),
        "the new run head's run_id is 'r_' || its own id: {v2_row}"
    );
    let head2_row = row(&head2_id);
    assert_eq!(head2_row["variant"], json!(1), "v1 keeps variant 1: {head2_row}");
}

/// Repeated branch from a noticed head: the branch point resolves through N
/// back to U — a sibling under N would give N two children, and the path
/// walker rejects a non-branch-point with >1 child. The re-scan covers
/// root→U inclusive, so N1 (below U) is excluded and the app is still stale:
/// N2 fires under U at variant 3 with the same observed:1 notified:2 marker.
#[tokio::test]
async fn branch_from_noticed_head_resolves_through_notice() {
    let mut forest = Forest::fresh().await;
    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;

    let spec = TreeSpec::new("branch_from_noticed_head_resolves_through_notice")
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
        .branch(BranchOp {
            target: "$root_assistant_chat_0_assy_branch_0",
            assy: "",
            tools: vec!["get_application".into()],
        });
    let forest = forest.grow(spec).await;
    let conv_id = forest.first_conv_id();

    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    let _u1_id = turn1["user_message_id"].as_str().expect("turn 1 carries a user_message_id (the U node)").to_string();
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
    let branch2 = forest
        .op_response("$root_assistant_chat_0_assy_branch_0_branch_0")
        .expect("the second branch op response is recorded");

    asserts::field(branch2, "/parent_message_id", &json!(u2_id));
    asserts::field(branch2, "/variant", &json!(3));
    let new_messages2 = &branch2["new_messages"];
    let arr2 = new_messages2.as_array().expect("branch 2 new_messages is an array");
    let n2 = arr2.first().expect("the second branch opens with its notice");
    asserts::field(branch2, "/new_messages/0/role", &json!("synthetic"));
    let n2_id = n2["id"].as_str().expect("N2 carries an id").to_string();
    let v3_head = arr2.get(1).expect("N2 is followed by the new run head");
    let v3_head_id = v3_head["id"].as_str().expect("v3 head carries an id").to_string();

    let n2_text = text_block_text(n2, "N2 node");
    assert!(
        n2_text.contains(&format!("@@jd-app {app_id} notice observed:1 notified:2")),
        "N2 re-notifies the same stale observation: {n2_text}"
    );

    let (status, conv) = get_parsed(&forest.client, &format!("{}/conversations/{conv_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    let messages = conv["messages"].as_array().expect("the conversation carries its messages");
    let row = |id: &str| -> Value {
        messages
            .iter()
            .find(|m| m["id"] == json!(id))
            .unwrap_or_else(|| panic!("node {id} must be in the conversation tree: {conv}"))
            .clone()
    };

    let u_row = row(&u2_id);
    assert_eq!(u_row["branch_viewed_child_variant"], json!(3), "U2's bvcv is repointed to N2's variant (3): {u_row}");

    let n2_row = row(&n2_id);
    assert_eq!(
        n2_row["parent_message_id"],
        json!(u2_id),
        "N2 hangs under U2 (NOT under N1 — that would give N1 two children): {n2_row}"
    );
    assert_eq!(n2_row["variant"], json!(3), "N2 sits at variant 3: {n2_row}");
    assert_eq!(n2_row["role"], json!("synthetic"), "N2 is synthetic: {n2_row}");

    let v3_row = row(&v3_head_id);
    assert_eq!(v3_row["parent_message_id"], json!(n2_id), "the new head hangs under N2: {v3_row}");
    assert_eq!(v3_row["variant"], json!(1), "the new head is variant 1 under N2: {v3_row}");
    assert_eq!(
        v3_row["run_id"],
        json!(format!("r_{v3_head_id}")),
        "the new head's run_id is 'r_' || its own id: {v3_row}"
    );

    let n1_row = row(&notice_id);
    assert_eq!(n1_row["variant"], json!(2), "N1 keeps variant 2: {n1_row}");
    assert_eq!(n1_row["parent_message_id"], json!(u2_id), "N1 is still under U2: {n1_row}");
    let head2_row = row(&head2_id);
    assert_eq!(head2_row["variant"], json!(1), "v1 keeps variant 1: {head2_row}");

    delete_app(&forest.client, &forest.base_url, &app_id).await;
}
