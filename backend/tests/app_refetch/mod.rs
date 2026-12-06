//! Application staleness end to end, through the public HTTP API: the chat-flow round
//! trip and the branch-flow notice. The `@@jd-app` marker formats live in `src/staleness.rs`.

mod branch_flow;
mod chat_notice_ops;
mod fork_and_delete;
mod refetch;
mod validate_staleness_leaf;

use std::str::FromStr;

use crate::testkit::mock;
pub(crate) use crate::testkit::{
    asserts, bump_app, check_backend, delete_app, get_backend_url, get_parsed, post_json_status, post_run, seed_app,
    AppSeed,
};
pub(crate) use reqwest::{Client, StatusCode};
pub(crate) use serde_json::{json, Value};

fn node_by_role(new_messages: &Value, kind: &str, where_msg: &str) -> Value {
    let arr =
        new_messages.as_array().unwrap_or_else(|| panic!("{where_msg}: new_messages is not an array: {new_messages}"));
    arr.iter()
        .find(|n| n["role"] == json!(kind))
        .cloned()
        .unwrap_or_else(|| panic!("{where_msg}: no node with role {kind}: {new_messages}"))
}

fn block_of_type(node: &Value, block_type: &str, where_msg: &str) -> Value {
    let content =
        node["content"].as_array().unwrap_or_else(|| panic!("{where_msg}: node content is not an array: {node}"));
    content
        .iter()
        .find(|b| b["type"] == json!(block_type))
        .cloned()
        .unwrap_or_else(|| panic!("{where_msg}: no {block_type} block in the node's content: {node}"))
}

fn text_block_text(node: &Value, where_msg: &str) -> String {
    block_of_type(node, "text", where_msg)["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{where_msg}: the text block carries no text string: {node}"))
        .to_string()
}

async fn turn1_refetch(client: &Client, base_url: &str, app_id: &str) -> (String, String, Value) {
    let turn1: Value = post_run(
        client,
        &format!("{base_url}/"),
        &json!({
            "message": format!("{} show me this application", mock::app_refetch(&[app_id])),
            "tools": ["get_application"],
            "model_id": "mock-chat-v1",
        }),
    )
    .await;
    let conv_id = turn1["conversation_id"].as_str().expect("turn 1 carries a conversation_id").to_string();
    let a1_id = turn1["assistant_message_id"].as_str().expect("turn 1 carries an assistant_message_id").to_string();
    (conv_id, a1_id, turn1)
}

fn assert_turn1_read_marker(turn1: &Value, app_id: &str) {
    let new_messages1 = &turn1["new_messages"];
    let tool_result1 = node_by_role(new_messages1, "tool_result", "turn 1");
    let tr1_block = block_of_type(&tool_result1, "tool_result", "turn 1 tool_result node");
    let tr1_content = tr1_block["content"].as_str().expect("the turn-1 tool_result carries its content string");
    assert!(
        tr1_content.contains(&format!("@@jd-app {app_id} read observed:1")),
        "the turn-1 fetch stamps the read marker at revision 1: {tr1_content}"
    );
}

async fn put_bump_rev2(client: &Client, base_url: &str, app_id: &str) {
    bump_app(client, base_url, app_id, &json!({ "job_title": "Senior Backend Engineer" })).await;
    let (status, row) = get_parsed(client, &format!("{base_url}/applications/{app_id}")).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(2));
}

/// A drop guard that deletes every conversation the test created at drop,
/// success or panic.
///
/// `Drop` is synchronous, so the async deletes run on a fresh `std::thread`
/// (a runtime cannot be `block_on`-ed from the test's own) with a FRESH sqlx
/// pool: tokio I/O resources are bound to the runtime that created them, so a
/// pool from the test's runtime driven from the fresh one would hang.
struct ConversationCleanup {
    conversation_ids: Vec<String>,
}

impl ConversationCleanup {
    fn new() -> Self {
        Self { conversation_ids: Vec::new() }
    }

    fn track(&mut self, conversation_id: &str) {
        self.conversation_ids.push(conversation_id.to_string());
    }
}

impl Drop for ConversationCleanup {
    fn drop(&mut self) {
        if self.conversation_ids.is_empty() {
            return;
        }
        let ids = std::mem::take(&mut self.conversation_ids);
        let database_url = crate::testkit::load_db_url();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_time().build() {
                rt.block_on(async {
                    let options = match sqlx::sqlite::SqliteConnectOptions::from_str(&database_url) {
                        Ok(options) => options.foreign_keys(true),
                        Err(err) => {
                            eprintln!(
                                "ConversationCleanup::drop: invalid database \
                                     URL: {err}"
                            );
                            return;
                        }
                    };
                    match sqlx::SqlitePool::connect_with(options).await {
                        Ok(pool) => {
                            for id in &ids {
                                if let Err(err) =
                                    sqlx::query!("DELETE FROM conversation_messages WHERE conversation_id = ?", id)
                                        .execute(&pool)
                                        .await
                                {
                                    eprintln!(
                                        "ConversationCleanup::drop: failed to delete \
                                         messages for {id}: {err}"
                                    );
                                }
                                if let Err(err) =
                                    sqlx::query!("DELETE FROM conversations WHERE id = ?", id).execute(&pool).await
                                {
                                    eprintln!(
                                        "ConversationCleanup::drop: failed to delete \
                                         conversation {id}: {err}"
                                    );
                                }
                            }
                        }
                        Err(err) => {
                            eprintln!(
                                "ConversationCleanup::drop: failed to connect for \
                                 cleanup: {err}"
                            );
                        }
                    }
                });
            } else {
                eprintln!(
                    "ConversationCleanup::drop: failed to build a tokio runtime — \
                     conversations not deleted: {ids:?}"
                );
            }
            let _ = tx.send(());
        });
        let _ = rx.recv();
    }
}

/// The shared branch-flow setup: create an application,
/// run a turn-1 fetch (stamping the read marker at revision 1 on the shared
/// path root→U2), and a quiet turn 2 (U2 + run2, a single text node). Returns
/// the ids and the post-turn-2 bvcv map needed to drive a branch.
///
/// The read marker MUST sit on the shared path root→U2 (hence two turns): a
/// fetch in the branched run's own subtree is correctly invisible to the
/// branch's re-scan, so a single turn would never notice. The caller tracks
/// `conv_id` for cleanup and then bumps the app / branches / forks from here.
struct BranchBase {
    app_id: String,
    conv_id: String,
    u1_id: String,
    u2_id: String,
    head2_id: String,
    turn2_bvcv: Value,
}

async fn setup_branch_base(client: &Client, base_url: &str) -> BranchBase {
    let app_id = seed_app(client, base_url, AppSeed::new("Acme").job_title("Backend Engineer")).await;

    let (conv_id, a1_id, turn1) = turn1_refetch(client, base_url, &app_id).await;
    let u1_id = turn1["user_message_id"].as_str().expect("turn 1 carries a user_message_id (the U node)").to_string();

    assert_turn1_read_marker(&turn1, &app_id);

    let mut turn2_body = json!({
        "conversation_id": conv_id,
        "message": "is it still the same?",
        "parent_id": a1_id,
        "tools": ["get_application"],
        "model_id": "mock-chat-v1",
    });
    turn2_body["branch_viewed_child_variant"] = turn1["branch_viewed_child_variant"].clone();
    let turn2: Value = post_run(client, &format!("{base_url}/"), &turn2_body).await;

    asserts::field(&turn2, "/new_messages/0/role", &json!("user"));
    let u2_id = turn2["user_message_id"].as_str().expect("turn 2 carries a user_message_id (the U node)").to_string();
    let head2_id = turn2["assistant_message_id"]
        .as_str()
        .expect("turn 2 carries an assistant_message_id (the single-text run2 head)")
        .to_string();
    let turn2_bvcv = turn2["branch_viewed_child_variant"].clone();

    BranchBase { app_id, conv_id, u1_id, u2_id, head2_id, turn2_bvcv }
}

/// The branch-notice state: the base setup plus an external PUT
/// (rev→2, making the app stale vs the turn-1 read marker) plus a branch from
/// run2's head. The stale re-scan (root→U2 inclusive) fires the notice N under
/// U2 (variant 2) and the mock re-fetches (v2_head under N). Returns the ids
/// and the full branch response for detailed assertions.
#[allow(dead_code)]
struct NoticedBranch {
    app_id: String,
    conv_id: String,
    u1_id: String,
    u2_id: String,
    head2_id: String,
    notice_id: String,
    v2_head_id: String,
    branch: Value,
}

async fn establish_noticed_branch(client: &Client, base_url: &str, base: BranchBase) -> NoticedBranch {
    put_bump_rev2(client, base_url, &base.app_id).await;

    let mut branch_body = json!({
        "run_id": format!("r_{}", base.head2_id),
        "tools": ["get_application"],
    });
    branch_body["branch_viewed_child_variant"] = base.turn2_bvcv.clone();
    let branch: Value =
        post_run(client, &format!("{base_url}/conversations/{}/branch", base.conv_id), &branch_body).await;

    let new_messages = &branch["new_messages"];
    let arr = new_messages.as_array().expect("branch new_messages is an array");
    let notice = arr.first().expect("a stale branch's new_messages is non-empty");
    asserts::field(&branch, "/new_messages/0/role", &json!("synthetic"));
    let notice_id = notice["id"].as_str().expect("the notice node carries an id").to_string();
    let v2_head = arr.get(1).expect("the notice is followed by the new run head");
    let v2_head_id = v2_head["id"].as_str().expect("the new run head carries an id").to_string();

    NoticedBranch {
        app_id: base.app_id,
        conv_id: base.conv_id,
        u1_id: base.u1_id,
        u2_id: base.u2_id,
        head2_id: base.head2_id,
        notice_id,
        v2_head_id,
        branch,
    }
}
