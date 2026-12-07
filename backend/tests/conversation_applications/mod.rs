//! Pins the application tools' conversation-linking behavior against the public API.
//!
//! Tests 4, 6, and 7 interleave raw `POST /` chat turns with the public
//! link/unlink endpoints: `TreeSpec` has no mid-grow HTTP seam, so those
//! turns are raw HTTP (the body a frontend user sends).

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};

use crate::testkit::{
    asserts, check_backend, delete_app, delete_json_status, get_backend_url, get_db_pool, get_json_status,
    linked_app_ids, mock, post_json_status, seed_app, AppSeed, BranchOp, Forest, ForestGrow, TreeSpec,
};

async fn get_parsed(client: &Client, url: &str) -> (StatusCode, Value) {
    let (status, text) = get_json_status(client, url).await;
    let value: Value = serde_json::from_str(&text)
        .unwrap_or_else(|_| json!({ "_raw_body": text, "_error": "response body is not valid JSON" }));
    (status, value)
}

async fn conversation_value(client: &Client, base_url: &str, conv_id: &str) -> Value {
    let (status, val) = get_parsed(client, &format!("{base_url}/conversations/{conv_id}")).await;
    asserts::status(status, StatusCode::OK);
    val
}

fn messages_of(conv: &Value) -> &Vec<Value> {
    conv.get("messages").and_then(Value::as_array).expect("the conversation carries a messages array")
}

fn root_user_id(conv: &Value) -> String {
    messages_of(conv)
        .iter()
        .find(|m| m["parent_message_id"].is_null())
        .expect("exactly one root user node (parent_message_id null)")
        .get("id")
        .and_then(Value::as_str)
        .expect("the root user node carries an id")
        .to_string()
}

fn leaf_message_id(conv: &Value) -> String {
    let messages = messages_of(conv);
    let referenced: std::collections::HashSet<&str> =
        messages.iter().filter_map(|m| m.get("parent_message_id").and_then(Value::as_str)).collect();
    let leaves: Vec<&Value> = messages
        .iter()
        .filter(|m| {
            let id = m.get("id").and_then(Value::as_str).expect("message carries an id");
            !referenced.contains(id)
        })
        .collect();
    assert_eq!(leaves.len(), 1, "a linear conversation path has exactly one leaf; got {} leaves: {conv}", leaves.len());
    leaves[0].get("id").and_then(Value::as_str).expect("the leaf carries an id").to_string()
}

fn text_of_message(message: &Value) -> String {
    message
        .get("content")
        .and_then(Value::as_array)
        .expect("message content is a block array")
        .iter()
        .find(|b| b.get("type").and_then(Value::as_str) == Some("text"))
        .expect("the message carries a text block")
        .get("text")
        .and_then(Value::as_str)
        .expect("the text block carries text")
        .to_string()
}

fn tool_use_names(conv: &Value) -> Vec<String> {
    messages_of(conv)
        .iter()
        .flat_map(|m| m.get("content").and_then(Value::as_array).expect("message content is a block array").iter())
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))
        .map(|b| b.get("name").and_then(Value::as_str).expect("a tool_use block carries a name").to_string())
        .collect()
}

fn write_marker_app_id_in_message(message: &Value) -> Option<String> {
    let blocks = message.get("content")?.as_array()?;
    for block in blocks {
        if block.get("type").and_then(Value::as_str) != Some("tool_result") {
            continue;
        }
        let content = block.get("content").and_then(Value::as_str)?;
        let first_line = content.lines().next()?;
        let mut tokens = first_line.split_whitespace();
        if tokens.next() != Some("@@jd-app") {
            continue;
        }
        let app_id = tokens.next()?;
        let kind = tokens.next()?;
        if kind == "write" {
            return Some(app_id.to_string());
        }
    }
    None
}

fn write_marker_app_ids(conv: &Value) -> Vec<String> {
    messages_of(conv).iter().filter_map(write_marker_app_id_in_message).collect()
}

#[tokio::test]
async fn create_application_tool_links_the_conversation() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let mut forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Create Application Tool Links The Conversation")
                .root_user(mock::app_create())
                .root_assy("mock app create: run ended")
                .root_tools(["create_application"]),
        )
        .await;
    let conv_id = forest.first_conv_id();

    let conv = conversation_value(&client, &base_url, &conv_id).await;
    let created = write_marker_app_ids(&conv);
    assert_eq!(
        created.len(),
        1,
        "the run carries exactly one write marker (the created app), got {created:?} — conversation: {conv}"
    );
    let app_id = created[0].clone();

    let linked = forest.linked_apps("Create Application Tool Links The Conversation").await;
    assert_eq!(
        linked,
        vec![app_id.clone()],
        "the create_application arm must link exactly the created app; linked: {linked:?}, created: {app_id}"
    );

    forest.delete_app(&app_id).await;
    let _ = forest;
}

#[tokio::test]
async fn update_application_tool_links_the_conversation() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let app_id = seed_app(&client, &base_url, AppSeed::new("Touch Co")).await;

    let mut forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Update Application Tool Links The Conversation")
                .root_user(mock::app_touch(&app_id))
                .root_assy("mock app touch: run ended")
                .root_tools(["get_application", "update_application"]),
        )
        .await;
    let conv_id = forest.first_conv_id();

    let conv = conversation_value(&client, &base_url, &conv_id).await;
    let names = tool_use_names(&conv);
    assert!(
        names.contains(&"update_application".to_string()),
        "the run must have executed update_application (the update arm); tool_use sequence: {names:?}"
    );

    let linked = forest.linked_apps("Update Application Tool Links The Conversation").await;
    assert_eq!(
        linked,
        vec![app_id.clone()],
        "the update_application arm must link exactly the touched app; linked: {linked:?}, app: {app_id}"
    );

    forest.delete_app(&app_id).await;
    let _ = forest;
}

/// `take_ownership` auto-links the conversation and stamps a `write` marker
/// that the staleness guard counts as observed, so the follow-up
/// `update_application` passes without a re-fetch (no second `get`).
#[tokio::test]
async fn take_ownership_links_and_writes_without_refetch() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let app_id = seed_app(&client, &base_url, AppSeed::new("Take Co")).await;

    let mut forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Take Ownership Links And Writes Without Refetch")
                .root_user(mock::app_take(&app_id))
                .root_assy("mock app take: run ended")
                .root_tools(["get_application", "update_application"]),
        )
        .await;
    let conv_id = forest.first_conv_id();

    let conv = conversation_value(&client, &base_url, &conv_id).await;
    let names = tool_use_names(&conv);
    assert_eq!(
        names,
        vec!["get_application".to_string(), "update_application".to_string()],
        "the take must unlock the update with NO re-fetch (exactly one get, then the update); tool_use sequence: {names:?}"
    );

    let linked = forest.linked_apps("Take Ownership Links And Writes Without Refetch").await;
    assert_eq!(
        linked,
        vec![app_id.clone()],
        "the take_ownership arm must link exactly the claimed app; linked: {linked:?}, app: {app_id}"
    );

    forest.delete_app(&app_id).await;
    let _ = forest;
}

#[tokio::test]
async fn query_linked_only_returns_exactly_the_linked_apps() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let mut forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Query Linked Only Returns Exactly The Linked Apps")
                .root_user(mock::app_query_linked())
                .root_assy(format!("mock llm response for user message: {}", mock::app_query_linked())),
        )
        .await;
    let conv_id = forest.first_conv_id();

    let linked_one = seed_app(&client, &base_url, AppSeed::new("Linked One")).await;
    let linked_two = seed_app(&client, &base_url, AppSeed::new("Linked Two")).await;
    let unlinked = seed_app(&client, &base_url, AppSeed::new("Unlinked")).await;

    for app_id in [&linked_one, &linked_two] {
        let (status, _) =
            post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/applications/{app_id}"), &json!({}))
                .await;
        asserts::status(status, StatusCode::OK);
    }

    let conv = conversation_value(&client, &base_url, &conv_id).await;
    let user_id = root_user_id(&conv);
    let parent_id = leaf_message_id(&conv);
    let mut bvcv = serde_json::Map::new();
    bvcv.insert(user_id, json!(1));
    let (status, _) = post_json_status(
        &client,
        &format!("{base_url}/"),
        &json!({
            "conversation_id": conv_id,
            "message": "show the applications linked to this conversation",
            "model_id": "mock-chat-v1",
            "parent_id": parent_id,
            "tools": ["query_applications"],
            "branch_viewed_child_variant": bvcv,
        }),
    )
    .await;
    asserts::status(status, StatusCode::OK);

    let conv2 = conversation_value(&client, &base_url, &conv_id).await;
    let leaf_id = leaf_message_id(&conv2);
    let leaf = messages_of(&conv2)
        .iter()
        .find(|m| m["id"].as_str() == Some(leaf_id.as_str()))
        .expect("the leaf message exists");
    assert_eq!(
        leaf["role"].as_str(),
        Some("assistant"),
        "the query turn ends in an assistant text message; got {leaf}"
    );
    let text_out = text_of_message(leaf);
    assert!(
        text_out.starts_with("mock app query result: "),
        "the terminal text must echo the query result; got: {text_out}"
    );
    let json_start = text_out
        .find("{\"truncated\":")
        .unwrap_or_else(|| panic!("the echoed result carries the compact object; text: {text_out}"));
    let result: Value = serde_json::from_str(&text_out[json_start..])
        .unwrap_or_else(|_| panic!("the echoed result object parses as JSON; text: {text_out}"));
    let returned: Vec<String> = result
        .get("apps")
        .and_then(Value::as_array)
        .expect("the result object carries an apps array")
        .iter()
        .map(|app| app["id"].as_str().expect("each app row carries an id").to_string())
        .collect();
    let mut actual = returned;
    let mut expected = vec![linked_one.clone(), linked_two.clone()];
    actual.sort();
    expected.sort();
    assert_eq!(
        actual, expected,
        "linked_only must return exactly the linked apps (the unlinked {unlinked} is absent); returned: {actual:?}"
    );

    forest.delete_app(&linked_one).await;
    forest.delete_app(&linked_two).await;
    forest.delete_app(&unlinked).await;
    let _ = forest;
}

#[tokio::test]
async fn fork_links_derived_from_the_cloned_path() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let mut forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Fork Links Derived From The Cloned Path")
                .root_user(mock::app_create())
                .root_assy(format!("mock llm response for user message: {}", mock::app_create()))
                .branch(BranchOp { target: "$root_assistant", assy: "", tools: vec!["create_application".to_string()] })
                // Back to the root run: the branch response views the NEW
                // run, and the switch target must be a direct child of the
                // branch point (the new run's head) on the viewed path.
                .switch_sibling("$root_assistant_branch_0_tool_use_1", 1)
                .branch(BranchOp { target: "$root_assistant", assy: "", tools: vec!["create_application".to_string()] })
                .switch_sibling("$root_assistant_branch_1_tool_use_1", 2)
                .fork("$root_assistant_branch_0", "Forked"),
        )
        .await;
    let conv_id = forest.first_conv_id();

    let labels =
        forest.branches.get(&conv_id).expect("the grown conversation has a branch context").label_to_id.clone();
    let left_result_id =
        labels.get("$root_assistant_branch_0_tool_result_1").expect("the left run's tool_result is registered");
    let right_result_id =
        labels.get("$root_assistant_branch_1_tool_result_1").expect("the right run's tool_result is registered");

    let conv = conversation_value(&client, &base_url, &conv_id).await;
    let by_id: std::collections::HashMap<&str, &Value> =
        messages_of(&conv).iter().map(|m| (m["id"].as_str().expect("message carries an id"), m)).collect();
    let left_app = write_marker_app_id_in_message(by_id[left_result_id.as_str()])
        .expect("the left run's tool_result carries the created app's write marker");
    let right_app = write_marker_app_id_in_message(by_id[right_result_id.as_str()])
        .expect("the right run's tool_result carries the created app's write marker");
    assert_ne!(
        left_app, right_app,
        "sibling runs never see each other's tool results, so each creates a distinct app; both gave: {left_app}"
    );

    let mut actual_parent = forest.linked_apps("Fork Links Derived From The Cloned Path").await;
    let mut expected_parent = vec![left_app.clone(), right_app.clone()];
    actual_parent.sort();
    expected_parent.sort();
    assert_eq!(
        actual_parent, expected_parent,
        "the parent conversation links both branch runs' apps; linked: {actual_parent:?}"
    );

    let linked_fork = forest.linked_apps("Forked").await;
    assert_eq!(
        linked_fork,
        vec![left_app.clone()],
        "the fork links only the apps the cloned path touched (the sibling run's {right_app} is not copied); linked: {linked_fork:?}"
    );

    forest.delete_app(&left_app).await;
    forest.delete_app(&right_app).await;
    let _ = forest;
}

#[tokio::test]
async fn soft_unlink_then_retake_relinks() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let app_id = seed_app(&client, &base_url, AppSeed::new("Retake Co")).await;

    let mut forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Soft Unlink Then Retake Relinks")
                .root_user(mock::app_retake(&app_id))
                .root_assy("mock app retake: run ended")
                .root_tools(["get_application"]),
        )
        .await;
    let conv_id = forest.first_conv_id();

    let linked = forest.linked_apps("Soft Unlink Then Retake Relinks").await;
    assert_eq!(
        linked,
        vec![app_id.clone()],
        "the take_ownership arm must link the claimed app; linked: {linked:?}, app: {app_id}"
    );

    let (status, _) =
        delete_json_status(&client, &format!("{base_url}/conversations/{conv_id}/applications/{app_id}"), &json!({}))
            .await;
    asserts::status(status, StatusCode::OK);

    let linked = forest.linked_apps("Soft Unlink Then Retake Relinks").await;
    assert!(linked.is_empty(), "the unlink must empty the linked set; still linked: {linked:?}");

    let conv = conversation_value(&client, &base_url, &conv_id).await;
    let user_id = root_user_id(&conv);
    let parent_id = leaf_message_id(&conv);
    let mut bvcv = serde_json::Map::new();
    bvcv.insert(user_id, json!(1));
    let (status, _) = post_json_status(
        &client,
        &format!("{base_url}/"),
        &json!({
            "conversation_id": conv_id,
            "message": "re-check the application",
            "model_id": "mock-chat-v1",
            "parent_id": parent_id,
            "tools": ["get_application"],
            "branch_viewed_child_variant": bvcv,
        }),
    )
    .await;
    asserts::status(status, StatusCode::OK);

    let linked = forest.linked_apps("Soft Unlink Then Retake Relinks").await;
    assert_eq!(linked, vec![app_id.clone()], "the retake must re-link the same app; linked: {linked:?}, app: {app_id}");

    forest.delete_app(&app_id).await;
    let _ = forest;
}

#[tokio::test]
async fn link_at_birth_field_is_dead() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let app_id = seed_app(&client, &base_url, AppSeed::new("Birth Co")).await;

    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/"),
        &json!({
            "message": "hi",
            "model_id": "mock-chat-v1",
            "tools": [],
            "application_id": app_id,
        }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let final_line =
        text.lines().rfind(|line| !line.trim().is_empty()).expect("the NDJSON run response has a final line");
    let created: Value = serde_json::from_str(final_line)
        .unwrap_or_else(|_| panic!("the final NDJSON line is the full ChatResponse JSON; line: {final_line}"));
    let conv_id = created["conversation_id"].as_str().expect("chat response carries the conversation id").to_string();

    let linked = linked_app_ids(&client, &base_url, &conv_id).await;
    assert!(
        linked.is_empty(),
        "link-at-birth must be gone — no link may be created from the dead field; linked: {linked:?}, app: {app_id}"
    );

    delete_app(&client, &base_url, &app_id).await;
    let pool = get_db_pool().await;
    sqlx::query!("DELETE FROM conversation_messages WHERE conversation_id = ?", &conv_id)
        .execute(&pool)
        .await
        .expect("clean up the raw conversation's messages");
    sqlx::query!("DELETE FROM conversations WHERE id = ?", &conv_id)
        .execute(&pool)
        .await
        .expect("clean up the raw conversation");
}
