use crate::testkit::asserts;
use crate::testkit::mock;
use crate::testkit::{list_questions, record_question, record_question_as, row_flag};

use super::*;

struct QuestionRowGuard {
    ids: Vec<String>,
}

impl QuestionRowGuard {
    fn new() -> Self {
        Self { ids: Vec::new() }
    }
    fn track(&mut self, id: &str) {
        self.ids.push(id.to_string());
    }
}

impl Drop for QuestionRowGuard {
    fn drop(&mut self) {
        if self.ids.is_empty() {
            return;
        }
        let ids = std::mem::take(&mut self.ids);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_time().build() {
                rt.block_on(async {
                    let pool = get_db_pool().await;
                    for id in &ids {
                        let _ = sqlx::query!("DELETE FROM calibration_questions WHERE id = ?", id).execute(&pool).await;
                    }
                });
            }
            let _ = tx.send(());
        });
        let _ = rx.recv();
    }
}

async fn put_parsed(client: &Client, url: &str, body: &Value) -> (StatusCode, Value) {
    let (status, text) = put_json_status(client, url, body).await;
    let value: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("response body is valid JSON: {text}"));
    (status, value)
}

#[tokio::test]
async fn derive_system_message_carries_questions_and_background() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-inc4-a";
    let bg = format!("{} test0128-inc4-a-background", mock::echo_system());
    const QUESTION: &str = "test0128-inc4-a-question";
    const ANSWER: &str = "test0128-inc4-a-answer";

    let mut q_guard = QuestionRowGuard::new();
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    let q_id = record_question(&client, &base_url, QUESTION, ANSWER).await;
    q_guard.track(&q_id);

    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive?key={KEY}"),
        &json!({ "model_id": "mock-chat-v1", "background": bg, "created_by": "test", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let draft = drv["draft"].as_str().expect("the derive response carries a draft string").to_string();

    assert!(draft.contains(QUESTION), "the recorded question row must reach the derive's System message: {draft}");
    assert!(
        draft.contains("test0128-inc4-a-background"),
        "the request background must reach the derive's System message: {draft}"
    );
}

#[tokio::test]
async fn inclusion_pass_system_message_carries_content_and_questions() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-inc4-b";
    let content = format!("{} test0128-inc4-b-content", mock::echo_system());
    const QUESTION: &str = "test0128-inc4-b-question";
    const ANSWER: &str = "test0128-inc4-b-answer";

    let mut q_guard = QuestionRowGuard::new();
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    let q_id = record_question(&client, &base_url, QUESTION, ANSWER).await;
    q_guard.track(&q_id);

    let (status, putv) = put_parsed(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": content, "model_id": "mock-chat-v1", "created_by": "test", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::BAD_REQUEST);
    let err = putv["error"].as_str().expect("the 400 carries an error string");

    assert!(
        err.contains("test0128-inc4-b-content"),
        "the save content must reach the inclusion pass's System message: {err}"
    );
    assert!(err.contains(QUESTION), "the recorded question row must reach the inclusion pass's System message: {err}");

    let v = get_background_value(&client, &base_url, KEY).await;
    asserts::field(&v, "/content", &json!(""));
    assert_eq!(v["derived_from_model"], json!(null), "a failed pass writes no provenance: {v}");
}

#[tokio::test]
async fn failed_derive_writes_nothing() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-inc4-c";
    const BG: &str = "test0128-inc4-c-background";

    let mut q_guard = QuestionRowGuard::new();
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    let q_id = record_question(&client, &base_url, "test0128-inc4-c-q1", "test0128-inc4-c-a1").await;
    q_guard.track(&q_id);

    let (status, _) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive?key={KEY}"),
        &json!({ "model_id": "mock-chat-v1", "background": BG, "created_by": "test", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let v = get_background_value(&client, &base_url, KEY).await;
    assert!(
        v["draft"].is_object() && v["draft"]["text"].is_string() && !v["draft"]["text"].as_str().unwrap().is_empty(),
        "the successful derive wrote a pending draft: {v}"
    );

    let q_err = record_question(
        &client,
        &base_url,
        format!("{} test0128-inc4-c-q2", mock::error()).as_str(),
        "test0128-inc4-c-a2",
    )
    .await;
    q_guard.track(&q_err);

    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive?key={KEY}"),
        &json!({ "model_id": "mock-chat-v1", "background": BG, "created_by": "test", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::BAD_GATEWAY);
    let err = drv["error"].as_str().expect("the 502 carries an error string");
    assert!(err.contains("[MOCK_ERROR]"), "the raw provider error (naming the seam) is surfaced: {err}");

    let v = get_background_value(&client, &base_url, KEY).await;
    assert_eq!(v["draft"], json!(null), "the failed derive cleared the prior draft and wrote no new one: {v}");
}

#[tokio::test]
async fn failed_inclusion_pass_writes_nothing() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-inc4-d";
    const CONTENT: &str = "test0128-inc4-d-content";

    let mut q_guard = QuestionRowGuard::new();
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    let q_id = record_question(&client, &base_url, "test0128-inc4-d-q1", "test0128-inc4-d-a1").await;
    q_guard.track(&q_id);

    let (status, _) = put_parsed(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": CONTENT, "applied_model": "mock-chat-v1-d", "validate": false, "created_by": "test", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let v = get_background_value(&client, &base_url, KEY).await;
    asserts::field(&v, "/content", &json!(CONTENT));
    asserts::field(&v, "/derived_from_model", &json!("mock-chat-v1-d"));
    let list = list_questions(&client, &base_url).await;
    assert!(row_flag(&list, &q_id), "the assume-all save set the question included: {list:?}");

    let (status, putv) = put_parsed(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": format!("{} test0128-inc4-d-changed", mock::error()), "model_id": "mock-chat-v1", "created_by": "test", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::BAD_GATEWAY);
    let err = putv["error"].as_str().expect("the 502 carries an error string");
    assert!(err.contains("[MOCK_ERROR]"), "the raw provider error (naming the seam) is surfaced: {err}");

    let v = get_background_value(&client, &base_url, KEY).await;
    asserts::field(&v, "/content", &json!(CONTENT));
    asserts::field(&v, "/derived_from_model", &json!("mock-chat-v1-d"));
    let list = list_questions(&client, &base_url).await;
    assert!(row_flag(&list, &q_id), "the failed pass did not change the flag: {list:?}");
}

#[tokio::test]
async fn save_pending_draft_no_model_409s() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-inc4-e1";
    const CONTENT: &str = "test0128-inc4-e1-content";

    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    let (status, _) = put_parsed(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": CONTENT, "validate": false, "created_by": "test", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::OK);

    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive?key={KEY}"),
        &json!({ "model_id": "mock-chat-v1", "background": CONTENT, "created_by": "test", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let v = get_background_value(&client, &base_url, KEY).await;
    asserts::field(&v, "/draft", &json!({ "text": drv["draft"], "model": "mock-chat-v1" }));

    let (status, putv) = put_parsed(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": "test0128-inc4-e1-changed", "validate": false, "created_by": "test", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::CONFLICT);
    let err = putv["error"].as_str().expect("the 409 carries an error string");
    assert!(err.contains("resolve"), "the 409 names the resolve-first requirement: {err}");

    let v = get_background_value(&client, &base_url, KEY).await;
    asserts::field(&v, "/draft/model", &json!("mock-chat-v1"));
    asserts::field(&v, "/content", &json!(CONTENT));
}

#[tokio::test]
async fn save_applied_model_records_provenance_and_flags() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-inc4-e2";
    const CONTENT: &str = "test0128-inc4-e2-content";

    let mut q_guard = QuestionRowGuard::new();
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    let q_id = record_question(&client, &base_url, "test0128-inc4-e2-q1", "test0128-inc4-e2-a1").await;
    q_guard.track(&q_id);
    let list = list_questions(&client, &base_url).await;
    assert!(!row_flag(&list, &q_id), "a fresh row starts not-included: {list:?}");

    let (status, putv) = put_parsed(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": CONTENT, "applied_model": "mock-chat-v1-e2", "validate": false, "created_by": "test", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    assert!(
        putv.get("included_questions").is_some_and(|v| v.is_null()),
        "the validate-off response carries included_questions = null: {putv}"
    );
    assert!(
        putv.get("total_questions").is_some_and(|v| v.is_null()),
        "the validate-off response carries total_questions = null: {putv}"
    );
    let v = get_background_value(&client, &base_url, KEY).await;
    asserts::field(&v, "/content", &json!(CONTENT));
    asserts::field(&v, "/derived_from_model", &json!("mock-chat-v1-e2"));
    assert!(v["derived_at"].as_str().is_some(), "the save recorded derived_at: {v}");

    let list = list_questions(&client, &base_url).await;
    assert!(row_flag(&list, &q_id), "the save rewrote the flags (assume-all): {list:?}");
}

#[tokio::test]
async fn save_hand_written_null_provenance() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-inc4-e3";
    const CONTENT: &str = "test0128-inc4-e3-content";

    let mut q_guard = QuestionRowGuard::new();
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    let q_id = record_question(&client, &base_url, "test0128-inc4-e3-q1", "test0128-inc4-e3-a1").await;
    q_guard.track(&q_id);

    let (status, _) = put_parsed(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": CONTENT, "validate": false, "created_by": "test", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let v = get_background_value(&client, &base_url, KEY).await;
    asserts::field(&v, "/content", &json!(CONTENT));
    assert_eq!(v["derived_from_model"], json!(null), "a hand-written save records NULL provenance: {v}");
    assert_eq!(v["derived_at"], json!(null), "a hand-written save records no derived_at: {v}");
}

#[tokio::test]
async fn save_no_op_untouched() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-inc4-e4";
    const CONTENT: &str = "test0128-inc4-e4-content";

    let mut q_guard = QuestionRowGuard::new();
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    let q_id = record_question(&client, &base_url, "test0128-inc4-e4-q1", "test0128-inc4-e4-a1").await;
    q_guard.track(&q_id);

    let (status, _) = put_parsed(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": CONTENT, "applied_model": "m", "validate": false, "created_by": "test", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let before = get_background_value(&client, &base_url, KEY).await;
    asserts::field(&before, "/derived_from_model", &json!("m"));

    let (status, body) = put_json_status(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": CONTENT, "validate": false, "created_by": "test", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::NO_CONTENT);
    assert_eq!(body, "", "a no-op save returns NO body: {body}");

    let after = get_background_value(&client, &base_url, KEY).await;
    asserts::field(&after, "/derived_from_model", &json!("m"));
    asserts::field(&after, "/content", &json!(CONTENT));
    asserts::field(&after, "/derived_at", &before["derived_at"]);
}

#[tokio::test]
async fn save_validate_false_assume_all_no_llm_call() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-inc4-e5";
    let content = format!("{} test0128-inc4-e5-content", mock::echo_system());

    let mut q_guard = QuestionRowGuard::new();
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    let q_id = record_question(&client, &base_url, "test0128-inc4-e5-q1", "test0128-inc4-e5-a1").await;
    q_guard.track(&q_id);
    let list = list_questions(&client, &base_url).await;
    assert!(!row_flag(&list, &q_id), "a fresh row starts not-included: {list:?}");

    let (status, putv) = put_parsed(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": content, "validate": false, "created_by": "test", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    assert!(
        putv.get("included_questions").is_some_and(|v| v.is_null()),
        "the validate-off response carries included_questions = null: {putv}"
    );
    assert!(
        putv.get("total_questions").is_some_and(|v| v.is_null()),
        "the validate-off response carries total_questions = null: {putv}"
    );
    let v = get_background_value(&client, &base_url, KEY).await;
    asserts::field(&v, "/content", &json!(content));

    let list = list_questions(&client, &base_url).await;
    assert!(row_flag(&list, &q_id), "validate=false assumes the scoped creator's question included: {list:?}");
}

#[tokio::test]
async fn save_scoped_writes_only_the_scoped_creator() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-followup-f";
    const CONTENT: &str = "test0128-followup-f-content";

    let mut q_guard = QuestionRowGuard::new();
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    let q_id = record_question(&client, &base_url, "test0128-followup-f-q1", "test0128-followup-f-a1").await;
    q_guard.track(&q_id);
    let q_other_id =
        record_question_as(&client, &base_url, "test0128-followup-f-q2", "test0128-followup-f-a2", "test-other").await;
    q_guard.track(&q_other_id);
    let list = list_questions(&client, &base_url).await;
    assert!(!row_flag(&list, &q_id), "the 'test' row starts not-included: {list:?}");
    assert!(!row_flag(&list, &q_other_id), "the 'test-other' row starts not-included: {list:?}");

    let (status, putv) = put_parsed(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": CONTENT, "validate": false, "created_by": "test", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    assert!(
        putv.get("included_questions").is_some_and(|v| v.is_null()),
        "the validate-off response carries included_questions = null: {putv}"
    );
    assert!(
        putv.get("total_questions").is_some_and(|v| v.is_null()),
        "the validate-off response carries total_questions = null: {putv}"
    );

    let list = list_questions(&client, &base_url).await;
    assert!(row_flag(&list, &q_id), "the scoped save set the scoped creator's question included: {list:?}");
    assert!(!row_flag(&list, &q_other_id), "the scoped save left the other creator's question NOT included: {list:?}");
}
