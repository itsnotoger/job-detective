//! derive + resolve draft-lifecycle contracts, on dedicated background keys.
use crate::testkit::mock;
use crate::testkit::{asserts, record_question};

use super::*;

#[tokio::test]
async fn calibration_derive_draft_incorporates_recorded_answer() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let question = "0048 inc4 happy path question";
    let answer = "0048 inc4 happy path answer";
    let q_id = record_question(&client, &base_url, question, answer).await;

    let before = get_default_background(&client, &base_url).await;

    const KEY: &str = "test0128-d5";
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive?key={KEY}"),
        &json!({ "model_id": "mock-chat-v1", "background": "0048 inc4 happy path background", "created_by": "test", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let keys: Vec<&str> =
        drv.as_object().expect("the derive response is a JSON object: {drv}").keys().map(|s| s.as_str()).collect();
    let mut keys = keys;
    keys.sort_unstable();
    assert_eq!(keys, vec!["draft", "model_id"], "the response is exactly {{draft, model_id}}: {drv}");
    asserts::field(&drv, "/model_id", &json!("mock-chat-v1"));
    let draft = drv["draft"].as_str().expect("the derive response carries a draft string").to_string();

    assert!(!draft.is_empty(), "the draft is non-empty: {drv}");
    asserts::field(&drv, "/draft", &json!("mock llm response for user message: Write the updated user background."));
    assert!(
        !draft.contains(question),
        "the recorded question is NOT in the User-message echo (D11 — it moved to the System message): {draft}"
    );
    assert!(
        !draft.contains(answer),
        "the recorded answer is NOT in the User-message echo (D11 — it moved to the System message): {draft}"
    );

    let after = get_default_background(&client, &base_url).await;
    assert_eq!(
        before, after,
        "derive must NOT write user_background (the default key must be \
         byte-identical before and after)"
    );

    let (dstatus, _) =
        delete_json_status(&client, &format!("{base_url}/calibration/questions/{q_id}"), &json!({})).await;
    asserts::status(dstatus, StatusCode::OK);
}

#[tokio::test]
async fn background_reaches_provider_system_message() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // a missing row is empty content — the GET endpoint's no-row contract (user_bg.rs)
    let saved = get_default_background(&client, &base_url).await;

    let chat: Value = post_run(
        &client,
        &base_url,
        &json!({
            "message": mock::echo_system(),
            "model_id": "mock-chat-v1",
            "generate_reasoning": true,
        }),
    )
    .await;
    let conv_id = chat["conversation_id"].as_str().expect("the chat response carries a conversation_id").to_string();
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    let reply = chat["reply"].as_str().expect("the chat response carries a reply string").to_string();
    if saved.is_empty() {
        assert!(
            reply.contains("User Background:"),
            "D11: the User Background label remains even when the saved \
             background is empty (the layout is user-owned): {reply}"
        );
    } else {
        assert!(
            reply.contains("User Background:\n"),
            "a non-empty saved background must reach the provider's System \
             message (the seam is present): {reply}"
        );
        assert!(
            reply.ends_with(&saved),
            "the echoed System message must END with the saved background B \
             (System = prompt + \"\\n\\nUser Background:\\n\" + B): {reply}"
        );
    }
}

#[tokio::test]
async fn calibration_derive_uses_body_background() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const QUESTION: &str = "D7 body question";
    const ANSWER: &str = "D7 body answer";
    let q_id = record_question(&client, &base_url, QUESTION, ANSWER).await;

    const BODY: &str = "ZZ_BODY_TEXT_0109";

    const KEY: &str = "test0128-d7";
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive?key={KEY}"),
        &json!({ "model_id": "mock-chat-v1", "background": BODY, "created_by": "test", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let draft = drv["draft"].as_str().expect("the derive response carries a draft string").to_string();

    let (dstatus, _) =
        delete_json_status(&client, &format!("{base_url}/calibration/questions/{q_id}"), &json!({})).await;
    asserts::status(dstatus, StatusCode::OK);

    let expected = "mock llm response for user message: Write the updated user background.";
    asserts::field(&drv, "/draft", &json!(expected));
    assert!(
        !draft.contains(BODY),
        "the body background is NOT in the User-message echo (D11 — it moved to the System message): {draft}"
    );
    assert!(
        !draft.contains(QUESTION),
        "the recorded question is NOT in the User-message echo (D11 — it moved to the System message): {draft}"
    );
}

#[tokio::test]
async fn calibration_derive_missing_background_400s() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive"),
        &json!({ "model_id": "mock-chat-v1", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::BAD_REQUEST);
    let err = drv["error"].as_str().expect("the 400 carries an error string");
    assert!(err.contains("background"), "the 400 must name background: {err}");
}

#[tokio::test]
async fn draft_lifecycle_derive_resolve() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-lifecycle";
    const CONTENT: &str = "test0128 lifecycle seed background";

    let default_before = get_background_value(&client, &base_url, "default").await;

    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    let (status, putv) = put_json_status(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": CONTENT, "validate": false, "created_by": "test", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let put_value: Value = serde_json::from_str(&putv).unwrap_or_else(|_| panic!("PUT body is valid JSON: {putv}"));
    asserts::field(&put_value, "/content", &json!(CONTENT));

    let v = get_background_value(&client, &base_url, KEY).await;
    asserts::field(&v, "/content", &json!(CONTENT));
    assert_eq!(v["derived_from_model"], json!(null), "no saved provenance before any save: {v}");
    assert_eq!(v["derived_at"], json!(null), "no derived_at before any save: {v}");
    assert_eq!(v["draft"], json!(null), "no pending draft before any derive: {v}");

    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive?key={KEY}"),
        &json!({ "model_id": "mock-chat-v1", "background": CONTENT, "created_by": "test", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let expected = "mock llm response for user message: Write the updated user background.";
    let keys: Vec<&str> =
        drv.as_object().expect("the derive response is a JSON object: {drv}").keys().map(|s| s.as_str()).collect();
    let mut keys = keys;
    keys.sort_unstable();
    assert_eq!(keys, vec!["draft", "model_id"], "the derive response is exactly {{draft, model_id}}: {drv}");
    asserts::field(&drv, "/draft", &json!(expected));
    asserts::field(&drv, "/model_id", &json!("mock-chat-v1"));

    let v = get_background_value(&client, &base_url, KEY).await;
    asserts::field(&v, "/content", &json!(CONTENT));
    asserts::field(&v, "/draft/text", &json!(expected));
    asserts::field(&v, "/draft/model", &json!("mock-chat-v1"));
    assert_eq!(v["derived_from_model"], json!(null), "the derive does not set saved provenance (Inc 4's job): {v}");
    assert_eq!(v["derived_at"], json!(null), "the derive does not set derived_at (Inc 4's job): {v}");

    let (status, rv) =
        post_parsed(&client, &format!("{base_url}/calibration/derive/resolve?key={KEY}"), &json!({})).await;
    asserts::status(status, StatusCode::OK);
    let rkeys: Vec<&str> =
        rv.as_object().expect("the resolve response is a JSON object: {rv}").keys().map(|s| s.as_str()).collect();
    let mut rkeys = rkeys;
    rkeys.sort_unstable();
    assert_eq!(rkeys, vec!["ok"], "the resolve response is exactly {{ok}}: {rv}");
    asserts::field(&rv, "/ok", &json!(true));

    let v = get_background_value(&client, &base_url, KEY).await;
    assert_eq!(v["draft"], json!(null), "the resolve cleared the pending draft: {v}");
    asserts::field(&v, "/content", &json!(CONTENT));

    let (status, _) =
        post_parsed(&client, &format!("{base_url}/calibration/derive/resolve?key={KEY}"), &json!({})).await;
    asserts::status(status, StatusCode::OK);
    let v = get_background_value(&client, &base_url, KEY).await;
    assert_eq!(v["draft"], json!(null), "the draft is still gone: {v}");

    let default_after = get_background_value(&client, &base_url, "default").await;
    assert_eq!(
        default_before, default_after,
        "the production default row is byte-identical: {default_before} vs {default_after}"
    );
}

#[tokio::test]
async fn derive_replaces_prior_draft() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-replace";
    const BACKGROUND: &str = "test0128 replace background";
    let expected = "mock llm response for user message: Write the updated user background.";

    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive?key={KEY}"),
        &json!({ "model_id": "mock-chat-v1-A", "background": BACKGROUND, "created_by": "test", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&drv, "/draft", &json!(expected));
    asserts::field(&drv, "/model_id", &json!("mock-chat-v1-A"));
    let v = get_background_value(&client, &base_url, KEY).await;
    asserts::field(&v, "/draft/text", &json!(expected));
    asserts::field(&v, "/draft/model", &json!("mock-chat-v1-A"));
    asserts::field(&v, "/content", &json!(""));

    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive?key={KEY}"),
        &json!({ "model_id": "mock-chat-v1-B", "background": BACKGROUND, "created_by": "test", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&drv, "/draft", &json!(expected));
    asserts::field(&drv, "/model_id", &json!("mock-chat-v1-B"));
    let v = get_background_value(&client, &base_url, KEY).await;
    asserts::field(&v, "/draft/text", &json!(expected));
    asserts::field(&v, "/draft/model", &json!("mock-chat-v1-B"));
}

#[tokio::test]
async fn resolve_missing_row_noop() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-resolve-noop";

    let (status, rv) =
        post_parsed(&client, &format!("{base_url}/calibration/derive/resolve?key={KEY}"), &json!({})).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&rv, "/ok", &json!(true));

    let v = get_background_value(&client, &base_url, KEY).await;
    asserts::field(&v, "/content", &json!(""));
    assert_eq!(v["draft"], json!(null), "a missing row has no draft: {v}");
    assert_eq!(v["derived_from_model"], json!(null), "a missing row has no saved provenance: {v}");
    assert_eq!(v["derived_at"], json!(null), "a missing row has no derived_at: {v}");
}
