mod core;
mod derive_background;
mod origin;
mod query_questions;
mod save_inclusion;

use crate::testkit::asserts;

pub(crate) use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_db_pool, get_json_status, patch_json_status,
    post_json_status, post_run, put_json_status, Forest, ForestGrow, TreeSpec,
};
pub(crate) use reqwest::{Client, StatusCode};
pub(crate) use serde_json::{json, Value};

async fn post_parsed(client: &Client, url: &str, body: &Value) -> (StatusCode, Value) {
    let (status, text) = post_json_status(client, url, body).await;
    let value: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("response body is valid JSON: {text}"));
    (status, value)
}

/// Snapshot every conversation_messages row as `id|role|blocks`, where
/// `blocks` reassembles the message's `content_blocks` rows (by position)
/// into the legacy JSON block-array form — so the before/after byte-equality
/// assertion (an answer edit must not touch conversation_messages) keeps
/// covering the message's content. Self-consistent: both snapshots are taken
/// with this same query, after the migration.
async fn snapshot_conversation_messages() -> Vec<String> {
    let pool = get_db_pool().await;
    sqlx::query_scalar!(
        r#"SELECT m.id || '|' || m.role || '|' || COALESCE((
            SELECT json_group_array(
                CASE b.content_type
                  WHEN 'text' THEN '{"type":"text","text":' || b.payload || '}'
                  WHEN 'reasoning' THEN '{"type":"reasoning","text":' || b.payload || ',"signature":' || COALESCE(b.meta -> 'signature', 'null') || '}'
                  WHEN 'tool_use' THEN '{"type":"tool_use","id":' || (b.meta -> 'id') || ',"name":' || (b.meta -> 'name') || ',"input":' || b.payload || '}'
                  WHEN 'tool_result' THEN '{"type":"tool_result","tool_use_id":' || (b.meta -> 'tool_use_id') || ',"content":' || b.payload || CASE WHEN b.is_error IS NULL THEN '' WHEN b.is_error = 1 THEN ',"is_error":true' ELSE ',"is_error":false' END || '}'
                END
            ) FROM content_blocks b WHERE b.message_id = m.id ORDER BY b.position
        ), '[]') FROM conversation_messages m ORDER BY rowid"#
    )
    .fetch_all(&pool)
    .await
    .expect("snapshotting conversation_messages succeeds")
}

async fn get_background_value(client: &Client, base_url: &str, key: &str) -> Value {
    let (status, text) = get_json_status(client, &format!("{base_url}/user-background?key={key}")).await;
    asserts::status(status, StatusCode::OK);
    serde_json::from_str(&text).unwrap_or_else(|_| panic!("response body is valid JSON: {text}"))
}

async fn get_default_background(client: &Client, base_url: &str) -> String {
    let (status, text) = get_json_status(client, &format!("{base_url}/user-background")).await;
    asserts::status(status, StatusCode::OK);
    let value: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("response body is valid JSON: {text}"));
    value["content"].as_str().expect("the background response carries a content string").to_string()
}

/// Deletes the given user_background row on drop. Tests must arm it with a
/// dedicated key — never the default.
struct BackgroundKeyGuard {
    key: Option<String>,
}

impl BackgroundKeyGuard {
    fn new(key: String) -> Self {
        Self { key: Some(key) }
    }
}

impl Drop for BackgroundKeyGuard {
    fn drop(&mut self) {
        let Some(key) = self.key.take() else { return };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_time().build() {
                rt.block_on(async {
                    let pool = get_db_pool().await;
                    let _ = sqlx::query!("DELETE FROM user_background WHERE key = ?", key).execute(&pool).await;
                });
            }
            let _ = tx.send(());
        });
        let _ = rx.recv();
    }
}

/// Returns the draft — under the plain-echo mock this is a constant fixed-trigger
/// echo, because the background/answer data lives in the resolved System message,
/// which the echo does not return.
async fn run_derive(client: &Client, base_url: &str, key: &str, background: &str) -> String {
    let (status, drv) = post_parsed(
        client,
        &format!("{base_url}/calibration/derive?key={key}"),
        &json!({ "model_id": "mock-chat-v1", "background": background, "created_by": "test" }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    drv["draft"].as_str().expect("the derive response carries a draft string").to_string()
}

fn result_question_ids(result: &Value, truncated: bool) -> Vec<String> {
    let obj = result.as_object().expect("the result is a JSON object: {result}");
    let mut keys: Vec<&str> = obj.keys().map(|s| s.as_str()).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec!["limit", "questions", "truncated"],
        "the result carries exactly {{truncated, limit, questions}}: {result}"
    );
    assert_eq!(result["limit"], json!(10), "the limit is pinned at 10: {result}");
    assert_eq!(result["truncated"], json!(truncated), "the truncated flag: {result}");
    let mut ids = Vec::new();
    for q in result["questions"].as_array().expect("questions is an array: {result}") {
        let qobj = q.as_object().expect("each question is an object: {q}");
        let mut qkeys: Vec<&str> = qobj.keys().map(|s| s.as_str()).collect();
        qkeys.sort_unstable();
        assert_eq!(
            qkeys,
            vec!["id", "question"],
            "each question carries exactly {{id, question}} (no answer, no staleness marker): {q}"
        );
        ids.push(q["id"].as_str().expect("the question carries an id string: {q}").to_string());
    }
    ids
}
