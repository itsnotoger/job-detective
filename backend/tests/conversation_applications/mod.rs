//! Conversation ↔ application membership (plan 0045): the backend half of
//! the plan, pinned against the public API. Membership is no longer
//! established at conversation birth — it is written by the application
//! tools themselves:
//! - §B — the three auto-link arms (`create_application`,
//!   `update_application`, `get_application` with `take_ownership`);
//! - §C — `query_applications` in `linked_only` mode restricts its result
//!   set to the conversation's members;
//! - §D — a fork's links are DERIVED FROM THE CLONED PATH (the apps whose
//!   write markers the clone carries), not copied from the whole
//!   conversation;
//! - §E — link-at-birth is gone: `POST /` no longer accepts an
//!   `application_id` (the field is dead — ignored, never linked).
//!
//! - **`create_application` links the conversation** (test 1): a
//!   mock-gated turn that calls `create_application` leaves exactly the
//!   created app in the conversation's linked set.
//! - **`update_application` links the conversation** (test 2): a plain
//!   `get_application` followed by `update_application` on an existing app
//!   links it, and the run's tool_use sequence proves the update arm ran.
//! - **`take_ownership` links and writes without a refetch** (test 3): the
//!   take's `write` marker satisfies the staleness guard, so the follow-up
//!   `update_application` passes with NO second `get`.
//! - **`linked_only` returns exactly the linked apps** (test 4): with 2 of
//!   3 apps linked, the mock-driven `linked_only` query returns exactly the
//!   linked two — the unlinked app is absent.
//! - **a fork links the apps the cloned path touched** (test 5): two
//!   sibling branch runs each create a different app (sibling runs never
//!   see each other's tool results); forking while viewing one run links
//!   exactly that run's app — the sibling's app is not copied.
//! - **a soft unlink is reversed by the next touch** (test 6): `DELETE
//!   /conversations/:id/applications/:app` empties the linked set (and
//!   destroys nothing); the next `take_ownership` turn re-links the same
//!   app.
//! - **link-at-birth is gone** (test 7): `POST /` with an `application_id`
//!   field in the body still succeeds — the field is dead, not rejected —
//!   and creates no link.
//!
//! Tests 4, 6, and 7 interleave raw `POST /` chat turns with the public
//! link/unlink endpoints: `TreeSpec` is a declarative turn spec with no
//! mid-grow HTTP seam (the links must exist BEFORE the query turn, and the
//! unlink before the retake turn), and a raw chat POST is exactly what a
//! frontend user sends — the same body the testkit itself builds
//! (`conversation_id`, `message`, `model_id`, `parent_id`, dense `tools`
//! and `branch_viewed_child_variant`).
//!
//! Every test leaves no rows behind: conversations are grown via [`Forest`]
//! (RAII cleanup, forks included), test 7's raw-`POST /` conversation is
//! deleted through the testkit DB seam (the public API has no
//! conversation-delete endpoint), and applications created through the
//! public endpoint are deleted by the tests' own `DELETE /applications/:id`
//! (which cascades the link rows).

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};

use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_db_pool, get_json_status,
    post_json_status, BranchOp, Forest, ForestGrow, TreeSpec,
};

/// `POST /applications` with a minimal body (only `company` is required);
/// returns the new application's id. Mirrors what a frontend user would do —
/// the app row is then the test's responsibility to delete (the [`Forest`]
/// only cleans up the rows it grew).
async fn create_app(client: &Client, base_url: &str, company: &str) -> String {
    let (status, text) = post_json_status(
        client,
        &format!("{base_url}/applications"),
        &json!({ "company": company }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "app create must succeed: {text}");
    let val: Value = serde_json::from_str(&text).expect("app create body is JSON");
    val["id"]
        .as_str()
        .expect("app create returns an id")
        .to_string()
}

/// `DELETE /applications/:id` — the test's own cleanup for an app created
/// through the public endpoint (cascades the link rows).
async fn delete_app(client: &Client, base_url: &str, app_id: &str) {
    let (status, text) = delete_json_status(
        client,
        &format!("{base_url}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "app delete must succeed: {text}");
}

/// GET a URL and parse the body; returns `(status, parsed)`. A non-JSON body
/// is wrapped in a diagnostic object (never a parse panic) so a caller
/// asserting on `status` sees the real reason.
async fn get_parsed(client: &Client, url: &str) -> (StatusCode, Value) {
    let (status, text) = get_json_status(client, url).await;
    let value: Value = serde_json::from_str(&text).unwrap_or_else(
        |_| json!({ "_raw_body": text, "_error": "response body is not valid JSON" }),
    );
    (status, value)
}

/// `GET /conversations/:id/applications` → the linked application ids, in
/// response order (asserts 200).
async fn linked_app_ids(client: &Client, base_url: &str, conv_id: &str) -> Vec<String> {
    let (status, val) = get_parsed(
        client,
        &format!("{base_url}/conversations/{conv_id}/applications"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the linked list must succeed: {val}"
    );
    val.as_array()
        .expect("the linked list is an array")
        .iter()
        .map(|row| {
            row["id"]
                .as_str()
                .expect("each linked row carries an id")
                .to_string()
        })
        .collect()
}

/// `GET /conversations/:id` → the parsed conversation (asserts 200).
async fn conversation_value(client: &Client, base_url: &str, conv_id: &str) -> Value {
    let (status, val) = get_parsed(client, &format!("{base_url}/conversations/{conv_id}")).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the conversation fetch must succeed: {val}"
    );
    val
}

/// The conversation's message array (the GET's decoded block-array rows).
fn messages_of(conv: &Value) -> &Vec<Value> {
    conv.get("messages")
        .and_then(Value::as_array)
        .expect("the conversation carries a messages array")
}

/// The root user node id (the one message with `parent_message_id` null).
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

/// The leaf message id — the one message no other message parents to.
/// Order-independent on purpose: `created_at` has second granularity, so the
/// array's last row is not a reliable leaf.
fn leaf_message_id(conv: &Value) -> String {
    let messages = messages_of(conv);
    let referenced: std::collections::HashSet<&str> = messages
        .iter()
        .filter_map(|m| m.get("parent_message_id").and_then(Value::as_str))
        .collect();
    let leaves: Vec<&Value> = messages
        .iter()
        .filter(|m| {
            let id = m
                .get("id")
                .and_then(Value::as_str)
                .expect("message carries an id");
            !referenced.contains(id)
        })
        .collect();
    assert_eq!(
        leaves.len(),
        1,
        "a linear conversation path has exactly one leaf; got {} leaves: {conv}",
        leaves.len()
    );
    leaves[0]
        .get("id")
        .and_then(Value::as_str)
        .expect("the leaf carries an id")
        .to_string()
}

/// The text of the first `text` block in the message (the final assistant
/// reply carries exactly one).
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

/// The names of every `tool_use` block in the conversation, in message order
/// (the run's tool sequence).
fn tool_use_names(conv: &Value) -> Vec<String> {
    messages_of(conv)
        .iter()
        .flat_map(|m| {
            m.get("content")
                .and_then(Value::as_array)
                .expect("message content is a block array")
                .iter()
        })
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))
        .map(|b| {
            b.get("name")
                .and_then(Value::as_str)
                .expect("a tool_use block carries a name")
                .to_string()
        })
        .collect()
}

/// The application id whose WRITE staleness marker heads a `tool_result`
/// block in the message's decoded content (the write arms — create,
/// take_ownership get, update — stamp `@@jd-app {id} write observed:{rev}`
/// as the result's first line); `None` when the message carries no such
/// marker.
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

/// Every application id whose write marker heads a tool_result in the
/// conversation, in message order.
fn write_marker_app_ids(conv: &Value) -> Vec<String> {
    messages_of(conv)
        .iter()
        .filter_map(write_marker_app_id_in_message)
        .collect()
}

/// §B arm 1: `create_application` auto-links the conversation to the app it
/// created — the linked set holds exactly the app whose write marker the
/// run's tool_result carries.
#[tokio::test]
async fn create_application_tool_links_the_conversation() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Create Application Tool Links The Conversation")
                .root_user("[MOCK_APP_CREATE:]")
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

    let linked = linked_app_ids(&client, &base_url, &conv_id).await;
    assert_eq!(
        linked,
        vec![app_id.clone()],
        "the create_application arm must link exactly the created app; linked: {linked:?}, created: {app_id}"
    );

    delete_app(&client, &base_url, &app_id).await;
    let _ = forest; // alive until here for RAII cleanup.
}

/// §B arm 3: `update_application` auto-links the conversation to the app it
/// wrote. The mock drives a plain `get` (read marker) then an `update`; the
/// linked set holds exactly the touched app, and the tool_use sequence
/// proves the update arm actually executed (the staleness guard passed on
/// the read marker).
#[tokio::test]
async fn update_application_tool_links_the_conversation() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let app_id = create_app(&client, &base_url, "Touch Co").await;

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Update Application Tool Links The Conversation")
                .root_user(format!("[MOCK_APP_TOUCH: {app_id}]"))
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

    let linked = linked_app_ids(&client, &base_url, &conv_id).await;
    assert_eq!(
        linked,
        vec![app_id.clone()],
        "the update_application arm must link exactly the touched app; linked: {linked:?}, app: {app_id}"
    );

    delete_app(&client, &base_url, &app_id).await;
    let _ = forest;
}

/// §B arm 2: `get_application` with `take_ownership` auto-links the
/// conversation and stamps a `write` marker — which counts as observed by
/// the staleness guard, so the follow-up `update_application` passes
/// WITHOUT a re-fetch (the run's tool_use sequence is exactly
/// get → update, no second get).
#[tokio::test]
async fn take_ownership_links_and_writes_without_refetch() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let app_id = create_app(&client, &base_url, "Take Co").await;

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Take Ownership Links And Writes Without Refetch")
                .root_user(format!("[MOCK_APP_TAKE: {app_id}]"))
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

    let linked = linked_app_ids(&client, &base_url, &conv_id).await;
    assert_eq!(
        linked,
        vec![app_id.clone()],
        "the take_ownership arm must link exactly the claimed app; linked: {linked:?}, app: {app_id}"
    );

    delete_app(&client, &base_url, &app_id).await;
    let _ = forest;
}

/// §C: `query_applications` in `linked_only` mode restricts the result set
/// to the conversation's members. With 2 of 3 apps linked, the mock-driven
/// query returns exactly the linked two — the unlinked app is absent.
///
/// The links are established with the public link endpoint BETWEEN the root
/// turn and the query turn, and the query turn is a raw `POST /` — see the
/// module doc for why the spec DSL can't interleave them.
#[tokio::test]
async fn query_linked_only_returns_exactly_the_linked_apps() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // A root-only conversation: no tools offered, so the mock gate is inert
    // (plain echo) — the query turn comes from the raw POST below.
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Query Linked Only Returns Exactly The Linked Apps")
                .root_user("[MOCK_APP_QUERY_LINKED:]")
                .root_assy("mock llm response for user message: [MOCK_APP_QUERY_LINKED:]"),
        )
        .await;
    let conv_id = forest.first_conv_id();

    let linked_one = create_app(&client, &base_url, "Linked One").await;
    let linked_two = create_app(&client, &base_url, "Linked Two").await;
    let unlinked = create_app(&client, &base_url, "Unlinked").await;

    // Link exactly two of the three (the public endpoint a frontend uses).
    for app_id in [&linked_one, &linked_two] {
        let (status, text) = post_json_status(
            &client,
            &format!("{base_url}/conversations/{conv_id}/applications/{app_id}"),
            &json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the link must succeed: {text}");
    }

    // The query turn: a raw `POST /` on the root path with the query tool
    // enabled — the body shape the testkit itself sends.
    let conv = conversation_value(&client, &base_url, &conv_id).await;
    let user_id = root_user_id(&conv);
    let parent_id = leaf_message_id(&conv);
    let mut bvcv = serde_json::Map::new();
    bvcv.insert(user_id, json!(1));
    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/"),
        &json!({
            "conversation_id": conv_id,
            "message": "show the applications linked to this conversation",
            "model_id": "test-model",
            "parent_id": parent_id,
            "tools": ["query_applications"],
            "branch_viewed_child_variant": bvcv,
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the query turn must succeed: {text}"
    );

    // The mock's terminal text echoes the tool result verbatim after the
    // prefix: marker lines, then the compact result object.
    let conv2 = conversation_value(&client, &base_url, &conv_id).await;
    let leaf_id = leaf_message_id(&conv2);
    let leaf = messages_of(&conv2)
        .iter()
        .find(|m| m["id"].as_str() == Some(leaf_id.as_str()))
        .expect("the leaf message exists");
    assert_eq!(
        leaf["content_type"].as_str(),
        Some("text"),
        "the query turn ends in an assistant text message; got {leaf}"
    );
    let text_out = text_of_message(leaf);
    assert!(
        text_out.starts_with("mock app query result: "),
        "the terminal text must echo the query result; got: {text_out}"
    );
    let json_start = text_out.find("{\"truncated\":").unwrap_or_else(|| {
        panic!("the echoed result carries the compact object; text: {text_out}")
    });
    let result: Value = serde_json::from_str(&text_out[json_start..])
        .unwrap_or_else(|_| panic!("the echoed result object parses as JSON; text: {text_out}"));
    let returned: Vec<String> = result
        .get("apps")
        .and_then(Value::as_array)
        .expect("the result object carries an apps array")
        .iter()
        .map(|app| {
            app["id"]
                .as_str()
                .expect("each app row carries an id")
                .to_string()
        })
        .collect();
    let mut actual = returned;
    let mut expected = vec![linked_one.clone(), linked_two.clone()];
    actual.sort();
    expected.sort();
    assert_eq!(
        actual, expected,
        "linked_only must return exactly the linked apps (the unlinked {unlinked} is absent); returned: {actual:?}"
    );

    delete_app(&client, &base_url, &linked_one).await;
    delete_app(&client, &base_url, &linked_two).await;
    delete_app(&client, &base_url, &unlinked).await;
    let _ = forest;
}

/// §D: a fork's membership is DERIVED FROM THE CLONED PATH — the apps whose
/// write markers the clone carries, not the conversation's whole
/// membership. Two sibling branch runs each create a different app (sibling
/// runs never see each other's tool results, so each run creates its own);
/// forking while viewing the first run links exactly that run's app — the
/// sibling run's app stays out of the fork.
#[tokio::test]
async fn fork_links_derived_from_the_cloned_path() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Fork Links Derived From The Cloned Path")
                .root_user("[MOCK_APP_CREATE:]")
                // No root tools: the gate is inert on the root run (plain
                // echo); the two branch runs are the ones that create apps.
                .root_assy("mock llm response for user message: [MOCK_APP_CREATE:]")
                // Run 2: the left branch from the root run — creates app A.
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "",
                    tools: vec!["create_application".to_string()],
                })
                // Back to the root run: the branch response views the NEW
                // run, and the switch target must be a direct child of the
                // branch point (the new run's head) on the viewed path.
                .switch_sibling("$root_assistant_branch_0_tool_use_1", 1)
                // Run 3: the right branch from the same root run — creates
                // app B (a distinct app: run 3's input carries no
                // ToolResult, so the gate creates again).
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "",
                    tools: vec!["create_application".to_string()],
                })
                // Back to run 2: the fork point must be viewed.
                .switch_sibling("$root_assistant_branch_1_tool_use_1", 2)
                // Fork while viewing run 2: the clone carries only app A's
                // write marker.
                .fork("$root_assistant_branch_0", "Forked"),
        )
        .await;
    let conv_id = forest.first_conv_id();
    let forked_id = forest
        .name_to_id
        .get("Forked")
        .expect("the fork registered under its spec name")
        .clone();

    // Resolve the two branch runs' tool_result nodes (the write-marker
    // carriers) through the testkit's label index.
    let labels = forest
        .branches
        .get(&conv_id)
        .expect("the grown conversation has a branch context")
        .label_to_id
        .clone();
    let left_result_id = labels
        .get("$root_assistant_branch_0_tool_result_1")
        .expect("the left run's tool_result is registered");
    let right_result_id = labels
        .get("$root_assistant_branch_1_tool_result_1")
        .expect("the right run's tool_result is registered");

    let conv = conversation_value(&client, &base_url, &conv_id).await;
    let by_id: std::collections::HashMap<&str, &Value> = messages_of(&conv)
        .iter()
        .map(|m| (m["id"].as_str().expect("message carries an id"), m))
        .collect();
    let left_app = write_marker_app_id_in_message(by_id[left_result_id.as_str()])
        .expect("the left run's tool_result carries the created app's write marker");
    let right_app = write_marker_app_id_in_message(by_id[right_result_id.as_str()])
        .expect("the right run's tool_result carries the created app's write marker");
    assert_ne!(
        left_app, right_app,
        "sibling runs never see each other's tool results, so each creates a distinct app; both gave: {left_app}"
    );

    // The parent conversation links BOTH apps (both runs executed in it).
    let mut actual_parent = linked_app_ids(&client, &base_url, &conv_id).await;
    let mut expected_parent = vec![left_app.clone(), right_app.clone()];
    actual_parent.sort();
    expected_parent.sort();
    assert_eq!(
        actual_parent, expected_parent,
        "the parent conversation links both branch runs' apps; linked: {actual_parent:?}"
    );

    // The fork links EXACTLY the cloned path's app — not the sibling's.
    let linked_fork = linked_app_ids(&client, &base_url, &forked_id).await;
    assert_eq!(
        linked_fork,
        vec![left_app.clone()],
        "the fork links only the apps the cloned path touched (the sibling run's {right_app} is not copied); linked: {linked_fork:?}"
    );

    delete_app(&client, &base_url, &left_app).await;
    delete_app(&client, &base_url, &right_app).await;
    let _ = forest; // alive until here for RAII cleanup (fork included).
}

/// §B + soft unlink: a `DELETE` of the link row is a soft unlink — it
/// empties the linked set and destroys nothing. The next touch (a
/// `take_ownership` get) re-links the same app.
#[tokio::test]
async fn soft_unlink_then_retake_relinks() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let app_id = create_app(&client, &base_url, "Retake Co").await;

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Soft Unlink Then Retake Relinks")
                .root_user(format!("[MOCK_APP_RETAKE: {app_id}]"))
                .root_assy("mock app retake: run ended")
                .root_tools(["get_application"]),
        )
        .await;
    let conv_id = forest.first_conv_id();

    // The take_ownership turn linked the app.
    let linked = linked_app_ids(&client, &base_url, &conv_id).await;
    assert_eq!(
        linked,
        vec![app_id.clone()],
        "the take_ownership arm must link the claimed app; linked: {linked:?}, app: {app_id}"
    );

    // Soft-unlink it.
    let (status, text) = delete_json_status(
        &client,
        &format!("{base_url}/conversations/{conv_id}/applications/{app_id}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the unlink must succeed: {text}");

    let linked = linked_app_ids(&client, &base_url, &conv_id).await;
    assert!(
        linked.is_empty(),
        "the unlink must empty the linked set; still linked: {linked:?}"
    );

    // Re-touch: a raw `POST /` on the root path (the RETAKE gate takes
    // ownership again on every turn start).
    let conv = conversation_value(&client, &base_url, &conv_id).await;
    let user_id = root_user_id(&conv);
    let parent_id = leaf_message_id(&conv);
    let mut bvcv = serde_json::Map::new();
    bvcv.insert(user_id, json!(1));
    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/"),
        &json!({
            "conversation_id": conv_id,
            "message": "re-check the application",
            "model_id": "test-model",
            "parent_id": parent_id,
            "tools": ["get_application"],
            "branch_viewed_child_variant": bvcv,
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the retake turn must succeed: {text}"
    );

    // The take re-linked the same app.
    let linked = linked_app_ids(&client, &base_url, &conv_id).await;
    assert_eq!(
        linked,
        vec![app_id.clone()],
        "the retake must re-link the same app; linked: {linked:?}, app: {app_id}"
    );

    delete_app(&client, &base_url, &app_id).await;
    let _ = forest;
}

/// §E: link-at-birth is gone. `POST /` with an `application_id` field in
/// the body still succeeds (the field is dead — accepted and ignored, not
/// rejected), and the new conversation's linked set is EMPTY.
#[tokio::test]
async fn link_at_birth_field_is_dead() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let app_id = create_app(&client, &base_url, "Birth Co").await;

    // A raw `POST /` (conversation-creating chat) with the dead field
    // present in the body.
    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/"),
        &json!({
            "message": "hi",
            "model_id": "test-model",
            "tools": [],
            "application_id": app_id,
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the dead application_id field must be ignored, not rejected: {text}"
    );
    let created: Value = serde_json::from_str(&text).expect("chat response is JSON");
    let conv_id = created["conversation_id"]
        .as_str()
        .expect("chat response carries the conversation id")
        .to_string();

    // No link was created at birth.
    let linked = linked_app_ids(&client, &base_url, &conv_id).await;
    assert!(
        linked.is_empty(),
        "link-at-birth must be gone — no link may be created from the dead field; linked: {linked:?}, app: {app_id}"
    );

    // Cleanup: delete the app, then the raw conversation (the public API
    // has no conversation-delete endpoint — the testkit DB seam does).
    delete_app(&client, &base_url, &app_id).await;
    let pool = get_db_pool().await;
    sqlx::query!(
        "DELETE FROM conversation_messages WHERE conversation_id = ?",
        &conv_id
    )
    .execute(&pool)
    .await
    .expect("clean up the raw conversation's messages");
    sqlx::query!("DELETE FROM conversations WHERE id = ?", &conv_id)
        .execute(&pool)
        .await
        .expect("clean up the raw conversation");
}
