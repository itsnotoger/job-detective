use crate::testkit::asserts;
use crate::testkit::{find_row, list_questions, record_question, record_question_as, render};

use super::*;

#[tokio::test]
async fn calibration_record_get_roundtrip() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let app_id = uuid::Uuid::new_v4().to_string();

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Calibration Roundtrip")
                .application_id(app_id.clone())
                .root_user("hello")
                .root_assy("mock: hello"),
        )
        .await;

    let q_id = record_question(&client, &base_url, "What is your target salary?", "150k").await;

    let list = list_questions(&client, &base_url).await;
    let row = find_row(&list, &q_id)
        .unwrap_or_else(|| panic!("the recorded row is present in the global list: {}", render(&list)));
    assert_eq!(row["id"], json!(q_id), "the recorded id round-trips: {row}");
    assert_eq!(row["question"], json!("What is your target salary?"), "the question round-trips: {row}");
    assert_eq!(row["answer"], json!("150k"), "the answer round-trips: {row}");
    assert!(row["created_at"].is_string(), "created_at is present and a string: {row}");
    assert!(row.get("application_id").is_none(), "the de-scoped row carries no application_id: {row}");

    let (status, _) = delete_json_status(&client, &format!("{base_url}/applications/{app_id}"), &json!({})).await;
    asserts::status(status, StatusCode::OK);

    let list2 = list_questions(&client, &base_url).await;
    assert!(
        find_row(&list2, &q_id).is_some(),
        "the question SURVIVES its job delete (the cascade is gone): {}",
        render(&list2)
    );

    let (dstatus, _) =
        delete_json_status(&client, &format!("{base_url}/calibration/questions/{q_id}"), &json!({})).await;
    asserts::status(dstatus, StatusCode::OK);

    let _ = forest;
}

#[tokio::test]
async fn calibration_ordering() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let app_a = uuid::Uuid::new_v4().to_string();
    let app_b = uuid::Uuid::new_v4().to_string();

    let forest = Forest::fresh()
        .await
        .grow(TreeSpec::new("Order A").application_id(app_a.clone()).root_user("a").root_assy("mock: a"))
        .await
        .grow(TreeSpec::new("Order B").application_id(app_b.clone()).root_user("b").root_assy("mock: b"))
        .await;

    let a1 = record_question(&client, &base_url, "A q1", "A a1").await;
    let a2 = record_question(&client, &base_url, "A q2", "A a2").await;
    let b1 = record_question(&client, &base_url, "B q1", "B a1").await;

    let list = list_questions(&client, &base_url).await;
    let pos = |id: &str| {
        list.iter()
            .position(|q| q["id"] == json!(id))
            .unwrap_or_else(|| panic!("recorded row {id} is present in the global list: {}", render(&list)))
    };
    assert!(
        pos(&a1) < pos(&a2) && pos(&a2) < pos(&b1),
        "insertion order pinned (a1 before a2 before b1): {}",
        render(&list)
    );

    for app in [&app_a, &app_b] {
        let (status, _) = delete_json_status(&client, &format!("{base_url}/applications/{app}"), &json!({})).await;
        asserts::status(status, StatusCode::OK);
    }
    for q in [&a1, &a2, &b1] {
        let (dstatus, _) =
            delete_json_status(&client, &format!("{base_url}/calibration/questions/{q}"), &json!({})).await;
        asserts::status(dstatus, StatusCode::OK);
    }

    let _ = forest;
}

#[tokio::test]
async fn calibration_derive_does_not_write_background() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let app_id = uuid::Uuid::new_v4().to_string();

    let forest = Forest::fresh()
        .await
        .grow(TreeSpec::new("Calibration Derive").application_id(app_id.clone()).root_user("d").root_assy("mock: d"))
        .await;

    let q_id =
        record_question(&client, &base_url, "What do you enjoy most about your work?", "Designing systems").await;

    let before = get_default_background(&client, &base_url).await;

    const KEY: &str = "test0128-derive";
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive?key={KEY}"),
        &json!({ "model_id": "mock-chat-v1", "background": "Calibration Derive test background", "created_by": "test", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::OK);
    let draft = drv["draft"].as_str().expect("the derive response carries a draft string").to_string();
    assert!(!draft.is_empty(), "the draft is non-empty: {drv}");
    asserts::field(&drv, "/model_id", &json!("mock-chat-v1"));

    let after = get_default_background(&client, &base_url).await;
    assert_eq!(
        before, after,
        "derive must NOT write the default user background (the default key \
         must be byte-identical before and after)"
    );

    let (status, _) = delete_json_status(&client, &format!("{base_url}/applications/{app_id}"), &json!({})).await;
    asserts::status(status, StatusCode::OK);

    let list = list_questions(&client, &base_url).await;
    assert!(
        find_row(&list, &q_id).is_some(),
        "the recorded answer SURVIVES its job delete (the cascade is gone): {}",
        render(&list)
    );

    let (dstatus, _) =
        delete_json_status(&client, &format!("{base_url}/calibration/questions/{q_id}"), &json!({})).await;
    asserts::status(dstatus, StatusCode::OK);

    let _ = forest;
}

#[tokio::test]
async fn calibration_missing_model_id_400s() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive"),
        &json!({ "background": "present but model_id is not", "generate_reasoning": true }),
    )
    .await;
    asserts::status(status, StatusCode::BAD_REQUEST);
    let err = drv["error"].as_str().expect("the 400 carries an error string");
    assert!(err.contains("model_id"), "the 400 must name model_id: {err}");
}

#[tokio::test]
async fn calibration_delete_one() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let q_id = record_question(&client, &base_url, "Delete-one question", "Delete-one answer").await;
    let list = list_questions(&client, &base_url).await;
    assert!(find_row(&list, &q_id).is_some(), "the recorded row is present before the delete: {}", render(&list));

    let (status, _) =
        delete_json_status(&client, &format!("{base_url}/calibration/questions/{q_id}"), &json!({})).await;
    asserts::status(status, StatusCode::OK);

    let list2 = list_questions(&client, &base_url).await;
    assert!(find_row(&list2, &q_id).is_none(), "the deleted row is GONE from the global list: {}", render(&list2));
}

#[tokio::test]
async fn calibration_delete_all() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let preexisting: Vec<Value> = list_questions(&client, &base_url).await;

    let marker = format!("cal-del-{}", uuid::Uuid::new_v4());
    let r1 = record_question_as(&client, &base_url, "Delete-all q1", "Delete-all a1", &marker).await;
    let r2 = record_question_as(&client, &base_url, "Delete-all q2", "Delete-all a2", &marker).await;

    let del_url = format!("{base_url}/calibration/questions?created_by={marker}");
    let (status, del_text) = delete_json_status(&client, &del_url, &json!({})).await;
    asserts::status(status, StatusCode::OK);
    let del: Value = serde_json::from_str(&del_text).expect("the delete-all body is valid JSON: {del_text}");
    asserts::field(&del, "/deleted", &json!(2));

    let list2 = list_questions(&client, &base_url).await;
    assert!(find_row(&list2, &r1).is_none(), "our row 1 is gone: {}", render(&list2));
    assert!(find_row(&list2, &r2).is_none(), "our row 2 is gone: {}", render(&list2));
    assert_eq!(list2.len(), preexisting.len(), "no pre-existing row was removed or added: {}", render(&list2));
    for row in &preexisting {
        let id = row["id"].as_str().expect("each pre-existing row carries an id");
        let after =
            find_row(&list2, id).unwrap_or_else(|| panic!("the pre-existing row {id} is intact: {}", render(&list2)));
        assert_eq!(
            row, after,
            "the pre-existing row {id} is byte-identical (content, flag, \
             provenance, timestamp): {after}"
        );
    }
}

#[tokio::test]
async fn calibration_delete_404() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let bogus = "no-such-calibration-question";
    let (status, text) =
        delete_json_status(&client, &format!("{base_url}/calibration/questions/{bogus}"), &json!({})).await;
    asserts::status(status, StatusCode::NOT_FOUND);
    let v: Value = serde_json::from_str(&text).expect("the 404 body is valid JSON: {text}");
    let err = v["error"].as_str().expect("the 404 carries an error string: {text}");
    assert!(err.contains(bogus), "the 404 must NAME the id: {err}");
}

#[tokio::test]
async fn calibration_answer_edit_leaves_transcript() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let app_id = uuid::Uuid::new_v4().to_string();

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Calibration Answer Edit")
                .application_id(app_id.clone())
                .root_user("ae")
                .root_assy("mock: ae"),
        )
        .await;

    let q_id = record_question(&client, &base_url, "AE question", "AE original answer").await;

    let before = snapshot_conversation_messages().await;

    let (status, _) = patch_json_status(
        &client,
        &format!("{base_url}/calibration/questions/{q_id}"),
        &json!({ "answer": "AE edited answer" }),
    )
    .await;
    asserts::status(status, StatusCode::OK);

    let list = list_questions(&client, &base_url).await;
    let row = find_row(&list, &q_id).unwrap_or_else(|| panic!("the edited row is present: {}", render(&list)));
    assert_eq!(row["answer"], json!("AE edited answer"), "the answer was updated: {row}");
    assert_eq!(row["question"], json!("AE question"), "the question is static (unchanged): {row}");

    let after = snapshot_conversation_messages().await;
    assert_eq!(before, after, "the answer edit must NOT touch conversation_messages (D12)");

    let (dstatus, _) =
        delete_json_status(&client, &format!("{base_url}/calibration/questions/{q_id}"), &json!({})).await;
    asserts::status(dstatus, StatusCode::OK);
    let (jstatus, _) = delete_json_status(&client, &format!("{base_url}/applications/{app_id}"), &json!({})).await;
    asserts::status(jstatus, StatusCode::OK);

    let _ = forest;
}
