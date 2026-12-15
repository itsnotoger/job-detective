use crate::testkit::asserts;
use crate::testkit::mock;
use crate::testkit::{BranchOp, ChatOp, Forest, ForestGrow, TreeSpec};

use super::*;

#[tokio::test]
async fn branch_parent_resolves_to_user_message_with_notice() {
    let mut forest = Forest::fresh().await;

    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;

    let spec = TreeSpec::new("branch_parent_with_notice")
        .root_user(format!("{} show me this application", mock::app_refetch(&[&app_id])))
        .root_assy("mock: hi")
        .root_tools(["get_application"])
        .bump_app(app_id.clone(), json!({ "job_title": "Senior Backend Engineer" }))
        .chat(ChatOp {
            target: "$root_assistant",
            message: "is it still the same?",
            user: "",
            assy: "",
            tools: vec!["get_application".into()],
        })
        .branch(BranchOp { target: "$root_assistant_chat_0_assy", assy: "", tools: vec![] })
        .delete_app(app_id.clone());
    let forest = forest.grow(spec).await;
    let conv_id = forest.first_conv_id();

    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    let a1_id = turn1["assistant_message_id"].as_str().expect("turn 1 carries an assistant_message_id").to_string();

    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2.as_array().expect("turn 2 new_messages is an array");

    let u2_id = turn2["user_message_id"].as_str().expect("turn 2 carries a user_message_id (the U node)").to_string();
    asserts::field(turn2, "/new_messages/0/id", &json!(u2_id));
    asserts::field(turn2, "/new_messages/0/role", &json!("user"));

    let notice = arr2.get(1).expect("turn 2 new_messages has at least 2 nodes (U node + notice)");
    asserts::field(turn2, "/new_messages/1/role", &json!("synthetic"));
    let notice_id = notice["id"].as_str().expect("the notice node carries an id").to_string();
    let notice_text = text_block_text(notice, "turn 2 notice node");
    assert!(
        notice_text.contains(&format!("@@jd-app {app_id} notice observed:1 notified:2")),
        "the notice stamps observed 1 -> notified 2: {notice_text}"
    );

    let head = arr2.get(2).expect("turn 2 new_messages has at least 3 nodes (notice + U + head)");
    assert_ne!(head["role"], json!("user"), "the run head is not a U node: {head}");
    assert_ne!(head["role"], json!("synthetic"), "the run head is not the synthetic notice: {head}");
    let head_id = head["id"].as_str().expect("the run head carries an id").to_string();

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
    assert_eq!(u_row["parent_message_id"], json!(a1_id), "the U node hangs off the turn-1 assistant leaf: {u_row}");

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

    let branch =
        forest.op_response("$root_assistant_chat_0_assy_branch_0").expect("the branch op response is recorded");

    let parent = &branch["parent_message_id"];
    assert!(parent.is_string(), "a branched run's parent_message_id must be present (a U node id), not null: {branch}");
    asserts::field(branch, "/parent_message_id", &json!(u2_id));
    assert_ne!(parent, &json!(notice_id), "the branch-parent must NOT be the synthetic notice: {branch}");
    asserts::field(branch, "/conversation_id", &json!(conv_id));
    assert_ne!(
        branch["run_id"],
        json!(format!("r_{head_id}")),
        "the branch produces a NEW run id (a sibling), not the branched one: {branch}"
    );

    let del = forest.op_response("app_del_0").expect("the app-delete op response is recorded");
    asserts::field(del, "/status", &json!("deleted"));
    asserts::field(del, "/links_removed", &json!(0));
}

#[tokio::test]
async fn update_guard_blocks_blind_write() {
    let mut forest = Forest::fresh().await;

    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;
    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(1));

    let spec = TreeSpec::new("update_guard_blocks")
        .root_user(format!("{} keep this application fresh", mock::app_update(&app_id)))
        .root_assy("mock: hi")
        .root_tools(["get_application", "update_application"])
        .bump_app(app_id.clone(), json!({ "job_title": "Senior Backend Engineer" }))
        .chat(ChatOp {
            target: "$root_assistant",
            message: "now bump its score",
            user: "",
            assy: "",
            tools: vec!["get_application".into(), "update_application".into()],
        });
    let forest = forest.grow(spec).await;

    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    let new_messages1 = &turn1["new_messages"];
    let tool_use1 = node_by_role(new_messages1, "tool_use", "turn 1");
    let tu1_block = tool_use1["content"]
        .as_array()
        .expect("turn 1 tool_use node has a content array")
        .first()
        .expect("turn 1 tool_use node has a first content block");
    assert_eq!(
        tu1_block["name"],
        json!("get_application"),
        "the mock fetches first when it has never observed the app: {tu1_block}"
    );
    assert_eq!(tu1_block["input"], json!({ "id": app_id }), "the fetch targets the created application: {tu1_block}");
    let tool_result1 = node_by_role(new_messages1, "tool_result", "turn 1");
    let tr1_block = block_of_type(&tool_result1, "tool_result", "turn 1 tool_result node");
    let tr1_content = tr1_block["content"].as_str().expect("the tool_result carries its content string").to_string();
    assert!(
        tr1_content.contains(&format!("@@jd-app {app_id} read observed:1")),
        "the fetch stamps the read marker at revision 1: {tr1_content}"
    );
    let last1 = new_messages1
        .as_array()
        .expect("turn 1 new_messages is an array")
        .last()
        .expect("turn 1 new_messages is non-empty");
    assert_eq!(last1["role"], json!("assistant"), "turn 1 must end with the assistant text node: {last1}");

    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2.as_array().expect("turn 2 new_messages is an array");

    asserts::field(turn2, "/new_messages/0/role", &json!("user"));
    let notice = arr2.get(1).expect("turn 2 new_messages has a notice as its second node");
    asserts::field(turn2, "/new_messages/1/role", &json!("synthetic"));
    let notice_text = text_block_text(notice, "turn 2 notice node");
    assert!(
        notice_text.contains(&format!("@@jd-app {app_id} notice observed:1 notified:2")),
        "the notice stamps observed 1 -> notified 2: {notice_text}"
    );

    let tool_use2 = node_by_role(new_messages2, "tool_use", "turn 2");
    let tu2_block = tool_use2["content"]
        .as_array()
        .expect("turn 2 tool_use node has a content array")
        .first()
        .expect("turn 2 tool_use node has a first content block");
    assert_eq!(
        tu2_block["name"],
        json!("update_application"),
        "the stale model writes without re-fetching: {tu2_block}"
    );
    assert_eq!(
        tu2_block["input"],
        json!({ "id": app_id, "fields": { "verdict_score": 8 } }),
        "the blind write targets the stale application: {tu2_block}"
    );
    let tu2_id = tu2_block["id"].as_str().expect("the ToolUse block carries an id").to_string();

    let tool_result2 = node_by_role(new_messages2, "tool_result", "turn 2");
    let tr2_block = block_of_type(&tool_result2, "tool_result", "turn 2 tool_result node");
    assert_eq!(
        tr2_block["tool_use_id"],
        json!(tu2_id),
        "the failed tool_result references the blind write's ToolUse: {tr2_block}"
    );
    assert_eq!(tr2_block["is_error"], json!(true), "the blocked write surfaces as a failed tool_result: {tr2_block}");
    let tr2_content =
        tr2_block["content"].as_str().expect("the failed tool_result carries its content string").to_string();
    assert!(
        tr2_content.contains("changed since you last saw it"),
        "the guard's error names the staleness: {tr2_content}"
    );
    assert!(
        tr2_content.contains("you observed revision 1, live is 2"),
        "the guard's error carries both revisions: {tr2_content}"
    );

    let last = arr2.last().expect("turn 2 new_messages is non-empty");
    assert_eq!(last["role"], json!("assistant"), "turn 2 must end with the assistant text node: {last}");

    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(2));
    assert_eq!(row["verdict_score"], Value::Null, "the blocked write must not change the verdict score: {row}");

    let del = delete_app(&forest.client, &forest.base_url, &app_id).await;
    asserts::field(&del, "/links_removed", &json!(0));
}

#[tokio::test]
async fn update_guard_passes_after_refetch() {
    let mut forest = Forest::fresh().await;

    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;
    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(1));

    let spec = TreeSpec::new("update_guard_passes")
        .root_user(format!(
            "{} {} keep this application fresh",
            mock::app_refetch(&[&app_id]),
            mock::app_update(&app_id)
        ))
        .root_assy("mock: hi")
        .root_tools(["get_application", "update_application"])
        .bump_app(app_id.clone(), json!({ "job_title": "Senior Backend Engineer" }))
        .chat(ChatOp {
            target: "$root_assistant",
            message: "update the score to match the new title",
            user: "",
            assy: "",
            tools: vec!["get_application".into(), "update_application".into()],
        });
    let forest = forest.grow(spec).await;

    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    let new_messages1 = &turn1["new_messages"];
    let tool_use1 = node_by_role(new_messages1, "tool_use", "turn 1");
    let tu1_block = tool_use1["content"]
        .as_array()
        .expect("turn 1 tool_use node has a content array")
        .first()
        .expect("turn 1 tool_use node has a first content block");
    assert_eq!(
        tu1_block["name"],
        json!("get_application"),
        "the mock fetches first when it has never observed the app: {tu1_block}"
    );
    assert_eq!(tu1_block["input"], json!({ "id": app_id }), "the fetch targets the created application: {tu1_block}");
    let tool_result1 = node_by_role(new_messages1, "tool_result", "turn 1");
    let tr1_block = block_of_type(&tool_result1, "tool_result", "turn 1 tool_result node");
    let tr1_content = tr1_block["content"].as_str().expect("the tool_result carries its content string").to_string();
    assert!(
        tr1_content.contains(&format!("@@jd-app {app_id} read observed:1")),
        "the fetch stamps the read marker at revision 1: {tr1_content}"
    );
    let last1 = new_messages1
        .as_array()
        .expect("turn 1 new_messages is an array")
        .last()
        .expect("turn 1 new_messages is non-empty");
    assert_eq!(last1["role"], json!("assistant"), "turn 1 must end with the assistant text node: {last1}");
    assert_eq!(
        text_block_text(last1, "turn 1 final node"),
        "app data is up to date",
        "turn 1 is fresh — the REFETCH gate reports up-to-date data and the mock does not write: {last1}"
    );

    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2.as_array().expect("turn 2 new_messages is an array");

    asserts::field(turn2, "/new_messages/0/role", &json!("user"));
    let notice = arr2.get(1).expect("turn 2 new_messages has a notice as its second node");
    asserts::field(turn2, "/new_messages/1/role", &json!("synthetic"));
    let notice_text = text_block_text(notice, "turn 2 notice node");
    assert!(
        notice_text.contains(&format!("@@jd-app {app_id} notice observed:1 notified:2")),
        "the notice stamps observed 1 -> notified 2: {notice_text}"
    );

    let tu_nodes: Vec<Value> = arr2.iter().filter(|n| n["role"] == json!("tool_use")).cloned().collect();
    assert_eq!(tu_nodes.len(), 2, "turn 2 carries exactly two tool calls (re-fetch + write): {tu_nodes:?}");
    let fetch_tu = tu_nodes[0]["content"]
        .as_array()
        .expect("the re-fetch tool_use node has a content array")
        .first()
        .expect("the re-fetch tool_use node has a first content block")
        .clone();
    assert_eq!(fetch_tu["name"], json!("get_application"), "the run head is the re-fetch: {fetch_tu}");
    assert_eq!(fetch_tu["input"], json!({ "id": app_id }), "the re-fetch targets the same application: {fetch_tu}");
    let write_tu = tu_nodes[1]["content"]
        .as_array()
        .expect("the write tool_use node has a content array")
        .first()
        .expect("the write tool_use node has a first content block")
        .clone();
    assert_eq!(write_tu["name"], json!("update_application"), "the second tool call is the write: {write_tu}");
    assert_eq!(
        write_tu["input"],
        json!({ "id": app_id, "fields": { "verdict_score": 8 } }),
        "the write targets the application with the intended field: {write_tu}"
    );

    let tr_nodes: Vec<Value> = arr2.iter().filter(|n| n["role"] == json!("tool_result")).cloned().collect();
    assert_eq!(tr_nodes.len(), 2, "turn 2 carries exactly two tool results (re-fetch + write): {tr_nodes:?}");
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
    let refetch_tr = refetch_tr
        .unwrap_or_else(|| panic!("turn 2 must carry the re-fetch tool_result stamping read observed:2: {tr_nodes:?}"));
    let refetch_content =
        refetch_tr["content"].as_str().expect("the re-fetch tool_result carries its content string").to_string();
    assert!(
        refetch_content.contains("\"job_title\":\"Senior Backend Engineer\""),
        "the re-fetch result carries the updated row the PUT wrote: {refetch_content}"
    );

    let write_tr = write_tr
        .unwrap_or_else(|| panic!("turn 2 must carry the write tool_result stamping write observed:3: {tr_nodes:?}"));
    assert_eq!(write_tr["is_error"], json!(false), "the guard let the post-refetch write through: {write_tr}");
    let write_content =
        write_tr["content"].as_str().expect("the write tool_result carries its content string").to_string();
    assert!(
        write_content.starts_with(&format!("@@jd-app {app_id} write observed:3\n")),
        "the write stamps the marker at the new revision: {write_content}"
    );
    assert!(
        write_content.contains("\"verdict_score\":8.0"),
        "the write result carries the written field: {write_content}"
    );

    let last = arr2.last().expect("turn 2 new_messages is non-empty");
    assert_eq!(last["role"], json!("assistant"), "turn 2 must end with the assistant text node: {last}");

    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(3));
    asserts::field(&row, "/verdict_score", &json!(8.0));

    let del = delete_app(&forest.client, &forest.base_url, &app_id).await;
    asserts::field(&del, "/links_removed", &json!(1));
}
