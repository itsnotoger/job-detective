// A run_id-NULL chat-flow staleness notice stays a flaggable notice_leaf: the issue-2
// exclusion is keyed on run_id = 'r_' || parent.id (conversations.rs), which a NULL
// run_id never matches. The non-flagging user-run N side is pinned in
// test_scenarios/validate_paused_user_run.rs.
use super::*;
use crate::testkit::mock;
use crate::testkit::{asserts, ChatOp, DeleteMode, Forest, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_validate_staleness_notice_leaf_after_run_delete() {
    let mut forest = Forest::fresh().await;
    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;

    let spec = TreeSpec::new("test_validate_staleness_notice_leaf_after_run_delete")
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
        .delete("$root_assistant_chat_0_assy", DeleteMode::Single);
    let mut forest = forest.grow(spec).await;
    let conv_id = forest.first_conv_id();

    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    assert_turn1_read_marker(turn1, &app_id);

    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(2));

    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2.as_array().expect("turn 2 new_messages is an array");
    let notice = arr2.get(1).expect("turn 2 new_messages has a notice as its second node");
    asserts::field(turn2, "/new_messages/1/role", &json!("synthetic"));
    let notice_id = notice["id"].as_str().expect("the notice node carries an id").to_string();
    assert_eq!(
        notice["run_id"],
        Value::Null,
        "the chat-flow staleness notice is run_id NULL (not a run member): {notice}"
    );

    // The re-fetch run's head is the tool_use C node, identified role-agnostic by the
    // run_id = 'r_' || own id criterion (not the terminal assistant text A2).
    let head = arr2
        .iter()
        .find(|n| {
            let id = n["id"].as_str().unwrap_or("");
            n["run_id"] == json!(format!("r_{id}"))
        })
        .expect("turn 2 carries a run head (a node whose run_id names its own id)");
    let head_id = head["id"].as_str().expect("the run head carries an id").to_string();
    assert_ne!(head_id, notice_id, "the run head is not the run_id-NULL notice: {head}");

    let delete_val =
        forest.op_response("$root_assistant_chat_0_assy_delete_0").expect("the delete op response is recorded");
    asserts::field(delete_val, "/status", &json!("deleted"));

    let (status, conv) = get_parsed(&forest.client, &format!("{}/conversations/{conv_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    let messages = conv["messages"].as_array().expect("the conversation carries its messages");
    let notice_row = messages
        .iter()
        .find(|m| m["id"] == json!(notice_id))
        .unwrap_or_else(|| panic!("the run_id-NULL staleness notice {notice_id} must survive the run delete: {conv}"))
        .clone();
    assert_eq!(
        notice_row["run_id"],
        Value::Null,
        "the stranded notice is run_id NULL (the staleness shape, not the first-class user-run N): {notice_row}"
    );
    let n_children: Vec<Value> =
        messages.iter().filter(|m| m["parent_message_id"] == json!(notice_id)).cloned().collect();
    assert!(n_children.is_empty(), "the notice is a LEAF after the run delete (no children): {n_children:?}");

    // No misplaced_notice: N's parent is a U, and that flag keys on run_id IS NULL with
    // parent.role = 'assistant'. The only violation is the notice_leaf, on the active path.
    let (status, val) = forest.validate("test_validate_staleness_notice_leaf_after_run_delete").await;
    asserts::status(status, StatusCode::OK);
    let arr = val["violations"].as_array().expect("violations is an array");
    arr.iter()
        .find(|v| {
            v["type"] == "notice_leaf"
                && v["node_id"] == json!(notice_id)
                && v["level"] == "error"
                && v["on_active_path"] == true
        })
        .unwrap_or_else(|| {
            panic!(
                "no notice_leaf violation (level=error, on_active_path=true) for the stranded leaf notice {notice_id} in {val}"
            )
        });
    assert_eq!(arr.len(), 1, "the only violation is the notice_leaf: {val}");

    delete_app(&forest.client, &forest.base_url, &app_id).await;
}
