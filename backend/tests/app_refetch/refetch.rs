use crate::testkit::asserts;
use crate::testkit::mock;
use crate::testkit::{ChatOp, Forest, ForestGrow, TreeSpec};

use super::*;

#[tokio::test]
async fn round_trip_get_update_notice_refetch() {
    let mut forest = Forest::fresh().await;

    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;
    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(1));

    let spec = TreeSpec::new("round_trip")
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
        });
    let forest = forest.grow(spec).await;
    let conv_id = forest.first_conv_id();

    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    let new_messages = &turn1["new_messages"];
    new_messages.as_array().expect("turn 1 new_messages is an array");
    asserts::field(turn1, "/new_messages/0/role", &json!("user"));

    let tool_use = node_by_role(new_messages, "tool_use", "turn 1");
    let tu_block = tool_use["content"]
        .as_array()
        .expect("turn 1 tool_use node has a content array")
        .first()
        .expect("turn 1 tool_use node has a first content block");
    assert_eq!(
        tu_block["type"],
        json!("tool_use"),
        "the tool_use node's first block is the ToolUse (no reasoning gate in the marker message): {tu_block}"
    );
    assert_eq!(tu_block["name"], json!("get_application"), "the mock fetched through get_application: {tu_block}");
    assert_eq!(tu_block["input"], json!({ "id": app_id }), "the fetch targets the created application: {tu_block}");
    let tu_id = tu_block["id"].as_str().expect("the ToolUse block carries an id").to_string();

    let tool_result = node_by_role(new_messages, "tool_result", "turn 1");
    let tr_block = block_of_type(&tool_result, "tool_result", "turn 1 tool_result node");
    assert_eq!(tr_block["tool_use_id"], json!(tu_id), "the tool_result references the turn's ToolUse: {tr_block}");
    let tr_content = tr_block["content"].as_str().expect("the tool_result carries its content string");
    assert!(
        tr_content.contains(&format!("@@jd-app {app_id} read observed:1")),
        "the fetch stamps the read marker at revision 1: {tr_content}"
    );

    forest.op_response("app_bump_0").expect("the mid-tree bump op response is recorded");
    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(2));

    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2.as_array().expect("turn 2 new_messages is an array");

    let u_node = arr2.first().expect("turn 2 new_messages is non-empty");
    asserts::field(turn2, "/new_messages/0/role", &json!("user"));
    let u2_id = u_node["id"].as_str().expect("the user node carries an id").to_string();
    asserts::field(turn2, "/user_message_id", &json!(u2_id));
    let notice = arr2.get(1).expect("turn 2 new_messages has a notice as its second node");
    asserts::field(turn2, "/new_messages/1/role", &json!("synthetic"));
    let notice_id = notice["id"].as_str().expect("the notice node carries an id").to_string();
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
    assert_eq!(tu2_block["type"], json!("tool_use"), "the re-fetch ToolUse is the node's first block: {tu2_block}");
    assert_eq!(tu2_block["name"], json!("get_application"), "the re-fetch goes through get_application: {tu2_block}");
    assert_eq!(tu2_block["input"], json!({ "id": app_id }), "the re-fetch targets the same application: {tu2_block}");

    let tool_result2 = node_by_role(new_messages2, "tool_result", "turn 2");
    let tr2_block = block_of_type(&tool_result2, "tool_result", "turn 2 tool_result node");
    let tr2_content =
        tr2_block["content"].as_str().expect("the re-fetch tool_result carries its content string").to_string();
    assert!(
        tr2_content.contains(&format!("@@jd-app {app_id} read observed:2")),
        "the re-fetch stamps the read marker at revision 2: {tr2_content}"
    );
    assert!(
        tr2_content.contains("\"job_title\":\"Senior Backend Engineer\""),
        "the re-fetch result carries the updated row the PUT wrote: {tr2_content}"
    );

    let last = arr2.last().expect("turn 2 new_messages is non-empty");
    assert_eq!(last["role"], json!("assistant"), "turn 2 must end with the assistant text node: {last}");

    let (status, conv) = get_parsed(&forest.client, &format!("{}/conversations/{conv_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    let messages = conv["messages"].as_array().expect("the conversation carries its messages");
    let notice_row = messages
        .iter()
        .find(|m| m["id"] == json!(notice_id))
        .unwrap_or_else(|| panic!("the persisted notice node {notice_id} must be in the conversation tree: {conv}"))
        .clone();
    assert_eq!(
        notice_row["variant"],
        json!(1),
        "the notice node persists variant 1 (the U node's child, above the head): {notice_row}"
    );
    assert_eq!(
        notice_row["run_id"],
        Value::Null,
        "the notice node persists run_id NULL (it belongs to no run): {notice_row}"
    );
    assert_eq!(
        notice_row["parent_message_id"],
        json!(u2_id),
        "the notice hangs off the U node (not the assistant leaf): {notice_row}"
    );

    let del = delete_app(&forest.client, &forest.base_url, &app_id).await;
    asserts::field(&del, "/links_removed", &json!(0));
}

#[tokio::test]
async fn not_stale_no_notice_no_refetch() {
    let mut forest = Forest::fresh().await;

    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;

    let spec = TreeSpec::new("not_stale")
        .root_user(format!("{} show me this application", mock::app_refetch(&[&app_id])))
        .root_assy("mock: hi")
        .root_tools(["get_application"])
        .chat(ChatOp {
            target: "$root_assistant",
            message: "is it still the same?",
            user: "",
            assy: "",
            tools: vec!["get_application".into()],
        });
    let forest = forest.grow(spec).await;

    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    assert_turn1_read_marker(turn1, &app_id);

    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(1));

    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2.as_array().expect("turn 2 new_messages is an array");

    asserts::field(turn2, "/new_messages/0/role", &json!("user"));

    assert!(
        arr2.iter().all(|n| n["role"] != json!("tool_use")),
        "turn 2 must not re-fetch (fetch set empty — notified=0, read=1): {new_messages2}"
    );

    let last = arr2.last().expect("turn 2 new_messages is non-empty");
    assert_eq!(last["role"], json!("assistant"), "turn 2 must end with the assistant text node: {last}");
    assert_eq!(
        text_block_text(last, "turn 2 final node"),
        "app data is up to date",
        "the empty-fetch-set turn ends with the terminal text: {last}"
    );
}

#[tokio::test]
async fn multi_app_multi_notice_multi_refetch() {
    let mut forest = Forest::fresh().await;

    let app_a = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;
    let app_b = forest.seed_app(AppSeed::new("Globex").job_title("Frontend Engineer")).await;

    let spec = TreeSpec::new("multi_app")
        .root_user(format!("{} show me these applications", mock::app_refetch(&[&app_a, &app_b])))
        .root_assy("mock: hi")
        .root_tools(["get_application"])
        .bump_app(app_a.clone(), json!({ "job_title": "Senior Backend Engineer" }))
        .bump_app(app_b.clone(), json!({ "job_title": "Senior Frontend Engineer" }))
        .chat(ChatOp {
            target: "$root_assistant",
            message: "is anything different?",
            user: "",
            assy: "",
            tools: vec!["get_application".into()],
        });
    let forest = forest.grow(spec).await;

    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    let new_messages1 = &turn1["new_messages"];
    let tool_use1 = node_by_role(new_messages1, "tool_use", "turn 1");
    let tu1_blocks = tool_use1["content"].as_array().expect("turn 1 tool_use node has a content array");
    assert_eq!(
        tu1_blocks.len(),
        2,
        "the turn-1 fetch targets both apps: one tool_use node with two ToolUse blocks: {tool_use1}"
    );
    assert_eq!(
        tu1_blocks[0]["input"],
        json!({ "id": app_a }),
        "the first turn-1 fetch targets app A: {}",
        tu1_blocks[0]
    );
    assert_eq!(
        tu1_blocks[1]["input"],
        json!({ "id": app_b }),
        "the second turn-1 fetch targets app B: {}",
        tu1_blocks[1]
    );

    let (status, row_a) = get_parsed(&forest.client, &format!("{}/applications/{app_a}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row_a, "/revision", &json!(2));
    let (status, row_b) = get_parsed(&forest.client, &format!("{}/applications/{app_b}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row_b, "/revision", &json!(2));

    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2.as_array().expect("turn 2 new_messages is an array");

    asserts::field(turn2, "/new_messages/0/role", &json!("user"));
    let notice = arr2.get(1).expect("turn 2 new_messages has a notice as its second node");
    asserts::field(turn2, "/new_messages/1/role", &json!("synthetic"));
    let notice_text = text_block_text(notice, "turn 2 notice node");
    assert!(
        notice_text.contains(&format!("@@jd-app {app_a} notice observed:1 notified:2")),
        "the notice stamps app A (observed 1 -> notified 2): {notice_text}"
    );
    assert!(
        notice_text.contains(&format!("@@jd-app {app_b} notice observed:1 notified:2")),
        "the notice stamps app B (observed 1 -> notified 2): {notice_text}"
    );

    let tool_use2 = node_by_role(new_messages2, "tool_use", "turn 2");
    let tu2_blocks = tool_use2["content"].as_array().expect("turn 2 tool_use node has a content array");
    assert_eq!(
        tu2_blocks.len(),
        2,
        "the re-fetch targets both apps: one tool_use node with two ToolUse blocks: {tool_use2}"
    );
    let tu2_0 = &tu2_blocks[0];
    let tu2_1 = &tu2_blocks[1];
    assert_eq!(tu2_0["type"], json!("tool_use"), "the first re-fetch block is a ToolUse: {tu2_0}");
    assert_eq!(tu2_0["name"], json!("get_application"), "the first re-fetch goes through get_application: {tu2_0}");
    assert_eq!(tu2_0["input"], json!({ "id": app_a }), "the first re-fetch targets app A: {tu2_0}");
    assert_eq!(tu2_1["type"], json!("tool_use"), "the second re-fetch block is a ToolUse: {tu2_1}");
    assert_eq!(tu2_1["name"], json!("get_application"), "the second re-fetch goes through get_application: {tu2_1}");
    assert_eq!(tu2_1["input"], json!({ "id": app_b }), "the second re-fetch targets app B: {tu2_1}");

    let tool_result2 = node_by_role(new_messages2, "tool_result", "turn 2");
    let tr2_blocks = tool_result2["content"].as_array().expect("turn 2 tool_result node has a content array");
    assert_eq!(
        tr2_blocks.len(),
        2,
        "the re-fetch results carry both apps: one tool_result node with two ToolResult blocks: {tool_result2}"
    );
    let tr2_0_content =
        tr2_blocks[0]["content"].as_str().expect("the first re-fetch tool_result carries its content string");
    let tr2_1_content =
        tr2_blocks[1]["content"].as_str().expect("the second re-fetch tool_result carries its content string");
    assert!(
        tr2_0_content.contains(&format!("@@jd-app {app_a} read observed:2")),
        "the first re-fetch stamps app A's read marker at revision 2: {tr2_0_content}"
    );
    assert!(
        tr2_1_content.contains(&format!("@@jd-app {app_b} read observed:2")),
        "the second re-fetch stamps app B's read marker at revision 2: {tr2_1_content}"
    );
}

#[tokio::test]
async fn quiet_after_refetch_third_turn_no_notice() {
    let mut forest = Forest::fresh().await;

    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;

    let spec = TreeSpec::new("quiet_third")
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
        .chat(ChatOp {
            target: "$root_assistant_chat_0_assy",
            message: "any changes?",
            user: "",
            assy: "",
            tools: vec!["get_application".into()],
        });
    let forest = forest.grow(spec).await;

    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    let new_messages2 = &turn2["new_messages"];
    let tool_result2 = node_by_role(new_messages2, "tool_result", "turn 2");
    let tr2_block = block_of_type(&tool_result2, "tool_result", "turn 2 tool_result node");
    let tr2_content = tr2_block["content"].as_str().expect("the turn-2 tool_result carries its content string");
    assert!(
        tr2_content.contains(&format!("@@jd-app {app_id} read observed:2")),
        "the turn-2 re-fetch stamps the read marker at revision 2: {tr2_content}"
    );

    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(2));

    let turn3 =
        forest.op_response("$root_assistant_chat_0_assy_chat_0").expect("the turn-3 chat op response is recorded");
    let new_messages3 = &turn3["new_messages"];
    let arr3 = new_messages3.as_array().expect("turn 3 new_messages is an array");

    asserts::field(turn3, "/new_messages/0/role", &json!("user"));

    assert!(
        arr3.iter().all(|n| n["role"] != json!("tool_use")),
        "turn 3 must not re-fetch (fetch set empty — notified=2, read=2): {new_messages3}"
    );

    let last = arr3.last().expect("turn 3 new_messages is non-empty");
    assert_eq!(last["role"], json!("assistant"), "turn 3 must end with the assistant text node: {last}");
    assert_eq!(
        text_block_text(last, "turn 3 final node"),
        "app data is up to date",
        "the empty-fetch-set turn ends with the terminal text: {last}"
    );
}

#[tokio::test]
async fn removed_id_notice_no_refetch() {
    let mut forest = Forest::fresh().await;

    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;

    let spec = TreeSpec::new("removed_id")
        .root_user(format!("{} show me this application", mock::app_refetch(&[&app_id])))
        .root_assy("mock: hi")
        .root_tools(["get_application"])
        .delete_app(app_id.clone())
        .chat(ChatOp {
            target: "$root_assistant",
            message: "is it still there?",
            user: "",
            assy: "",
            tools: vec!["get_application".into()],
        });
    let forest = forest.grow(spec).await;

    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    assert_turn1_read_marker(turn1, &app_id);

    let _ = forest.op_response("app_del_0").expect("the app-delete op response is recorded");

    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2.as_array().expect("turn 2 new_messages is an array");

    asserts::field(turn2, "/new_messages/0/role", &json!("user"));
    let notice = arr2.get(1).expect("turn 2 new_messages has a notice as its second node");
    asserts::field(turn2, "/new_messages/1/role", &json!("synthetic"));
    let notice_text = text_block_text(notice, "turn 2 notice node");
    assert!(
        notice_text.contains(&format!("@@jd-app {app_id} removed observed:1")),
        "the notice stamps the removed marker (observed 1): {notice_text}"
    );
    assert!(
        !notice_text.contains(&format!("@@jd-app {app_id} notice")),
        "the removed marker is not a `notice ... notified:` line: {notice_text}"
    );

    assert!(
        arr2.iter().all(|n| n["role"] != json!("tool_use")),
        "the removed app is not re-fetched (removed marker has no notified field): {new_messages2}"
    );

    let last = arr2.last().expect("turn 2 new_messages is non-empty");
    assert_eq!(last["role"], json!("assistant"), "turn 2 must end with the assistant text node: {last}");
    assert_eq!(
        text_block_text(last, "turn 2 final node"),
        "app data is up to date",
        "the removed app is never re-fetched, so the turn ends with the terminal text: {last}"
    );
}
