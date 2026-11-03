//! The record/derive loop + the delete and answer-edit endpoints (plan 0036,
//! plan 0048 increment 2): the record→GET round-trip and insertion order, the
//! derive non-write + `model_id` contract, the delete-one / delete-all /
//! delete-404 endpoints, and the answer-only PATCH (D12 — history is never
//! rewritten).
use super::*;

/// 1. Record → GET round-trip (global list), then job DELETE no longer
///    cascade-removes the row (plan 0048 D4 durability).
#[tokio::test]
async fn calibration_record_get_roundtrip() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let app_id = uuid::Uuid::new_v4().to_string();

    // grow() creates the job (RAII-registered) and a linked conversation.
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

    // The global GET returns the recorded row (located by id — the list is
    // global and may carry pre-existing rows).
    let list = list_questions(&client, &base_url).await;
    let row = find_row(&list, &q_id)
        .unwrap_or_else(|| panic!("the recorded row is present in the global list: {}", render(&list)));
    assert_eq!(row["id"], json!(q_id), "the recorded id round-trips: {row}");
    assert_eq!(row["question"], json!("What is your target salary?"), "the question round-trips: {row}");
    assert_eq!(row["answer"], json!("150k"), "the answer round-trips: {row}");
    assert!(row["created_at"].is_string(), "created_at is present and a string: {row}");
    assert!(row.get("application_id").is_none(), "the de-scoped row carries no application_id: {row}");

    // DELETE the job — the FK cascade is gone (plan 0048 D1/D4): the row
    // SURVIVES (calibration is about the user, not the thread).
    let (status, del_text) =
        delete_json_status(&client, &format!("{base_url}/applications/{app_id}"), &json!({})).await;
    assert_eq!(status, StatusCode::OK, "body: {del_text}");

    // The row still exists after the job delete.
    let list2 = list_questions(&client, &base_url).await;
    assert!(
        find_row(&list2, &q_id).is_some(),
        "the question SURVIVES its job delete (the cascade is gone): {}",
        render(&list2)
    );

    // Explicit cleanup: the cascade no longer removes the row — delete it
    // via the public DELETE endpoint (plan 0048 inc 2).
    let (dstatus, dtext) =
        delete_json_status(&client, &format!("{base_url}/calibration/questions/{q_id}"), &json!({})).await;
    assert_eq!(dstatus, StatusCode::OK, "body: {dtext}");

    let _ = forest; // alive until here: its Drop cleans up the conversation
                    // (the app delete above already removed the job and its link rows).
}

/// 2. The global list is pinned to insertion order (`created_at ASC,
///    rowid ASC`) — rows recorded in this order come back in that order.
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

    // Three questions, recorded in this order (two jobs mirror the
    // pre-descope shape; the ordering is on the global list).
    let a1 = record_question(&client, &base_url, "A q1", "A a1").await;
    let a2 = record_question(&client, &base_url, "A q2", "A a2").await;
    let b1 = record_question(&client, &base_url, "B q1", "B a1").await;

    // The global list carries the three rows in insertion order (their
    // relative order — pre-existing rows are not ours to assert).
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

    // DELETE both jobs — their questions survive (D4). Clean the rows up via
    // the public DELETE endpoint (the cascade is gone — plan 0048 inc 2).
    for app in [&app_a, &app_b] {
        let (status, text) = delete_json_status(&client, &format!("{base_url}/applications/{app}"), &json!({})).await;
        assert_eq!(status, StatusCode::OK, "body: {text}");
    }
    for q in [&a1, &a2, &b1] {
        let (dstatus, dtext) =
            delete_json_status(&client, &format!("{base_url}/calibration/questions/{q}"), &json!({})).await;
        assert_eq!(dstatus, StatusCode::OK, "body: {dtext}");
    }

    let _ = forest; // alive until here: its Drop cleans up the conversations
                    // (the app deletes above already removed the jobs and their link rows).
}

/// 3. Derive (mock) returns a non-empty draft (response `{draft, model_id}`,
///    plan 0128 Inc 3) and writes ONLY the pending draft to the DEDICATED
///    test key — the `default` user background is byte-identical before and
///    after (D4: derive never writes the saved content or the production
///    row; the test-key row is deleted by the guard on drop).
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

    // Record an answer so the derive has something to read.
    let q_id =
        record_question(&client, &base_url, "What do you enjoy most about your work?", "Designing systems").await;

    // Capture the `default` background BEFORE the derive (read-only).
    let before = get_default_background(&client, &base_url).await;

    // The derive writes the pending draft to the keyed row (plan 0128 Inc 3,
    // D4) — a DEDICATED test key, never the production `default` row. The
    // guard deletes the test-key row on drop (success or panic).
    const KEY: &str = "test0128-derive";
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    // The `background` body field (plan 0109 inc 5, D7): the editor's current
    // text — what the user is looking at, not the saved row. Scoped to the
    // suite's creator (plan 0122 Inc 2): the derive reads AND flips ONLY
    // 'test' rows — the user's rows are neither pulled into the prompt nor
    // flipped.
    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive?key={KEY}"),
        &json!({ "model_id": "test-model", "background": "Calibration Derive test background", "created_by": "test" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {drv}");
    let draft = drv["draft"].as_str().expect("the derive response carries a draft string").to_string();
    assert!(!draft.is_empty(), "the draft is non-empty: {drv}");
    // plan 0128 Inc 3: the response carries the model that produced the draft.
    assert_eq!(drv["model_id"], json!("test-model"), "the response echoes model_id: {drv}");

    // The `default` background is byte-identical after the derive (D4: the
    // derive writes ONLY the pending draft of the keyed row — never the
    // saved content, never the production row).
    let after = get_default_background(&client, &base_url).await;
    assert_eq!(
        before, after,
        "derive must NOT write the default user background (the default key \
         must be byte-identical before and after)"
    );

    // DELETE the job — the cascade is gone (plan 0048 D1/D4): the recorded
    // answer SURVIVES.
    let (status, text) = delete_json_status(&client, &format!("{base_url}/applications/{app_id}"), &json!({})).await;
    assert_eq!(status, StatusCode::OK, "body: {text}");

    // The row still exists after the job delete (D4 durability).
    let list = list_questions(&client, &base_url).await;
    assert!(
        find_row(&list, &q_id).is_some(),
        "the recorded answer SURVIVES its job delete (the cascade is gone): {}",
        render(&list)
    );

    // Explicit cleanup: the cascade no longer removes the row — delete it
    // via the public DELETE endpoint (plan 0048 inc 2).
    let (dstatus, dtext) =
        delete_json_status(&client, &format!("{base_url}/calibration/questions/{q_id}"), &json!({})).await;
    assert_eq!(dstatus, StatusCode::OK, "body: {dtext}");

    let _ = forest; // alive until here: its Drop cleans up the conversation
                    // (the app delete above already removed the job and its link rows).
}

/// 4. A missing `model_id` 400s and names `model_id` on `derive` — checked
///    before any lookup, so no job needs to exist. (The `suggest` endpoint
///    was retired by plan 0048 increment 2.)
#[tokio::test]
async fn calibration_missing_model_id_400s() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // Derive without model_id → 400 naming model_id (a present `background`
    // is insufficient — model_id is checked first).
    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive"),
        &json!({ "background": "present but model_id is not" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {drv}");
    let err = drv["error"].as_str().expect("the 400 carries an error string");
    assert!(err.contains("model_id"), "the 400 must name model_id: {err}");
}

/// 5. `DELETE /calibration/questions/:id` removes exactly that row — it
///    disappears from the global list.
#[tokio::test]
async fn calibration_delete_one() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // Record a row; it is present in the global list.
    let q_id = record_question(&client, &base_url, "Delete-one question", "Delete-one answer").await;
    let list = list_questions(&client, &base_url).await;
    assert!(find_row(&list, &q_id).is_some(), "the recorded row is present before the delete: {}", render(&list));

    // DELETE /calibration/questions/:id — 200.
    let (status, del_text) =
        delete_json_status(&client, &format!("{base_url}/calibration/questions/{q_id}"), &json!({})).await;
    assert_eq!(status, StatusCode::OK, "body: {del_text}");

    // Gone from the global list.
    let list2 = list_questions(&client, &base_url).await;
    assert!(find_row(&list2, &q_id).is_none(), "the deleted row is GONE from the global list: {}", render(&list2));
    // No job/conversation was created → no orphan data.
}

/// 6. `DELETE /calibration/questions?created_by=test` — the SCOPED delete
///    (plan 0122 Inc 2): returns the deleted count (exactly the test's own
///    `'test'` rows) and the rows are gone, while every pre-existing (user)
///    row is untouched — the whole-library wipe is eliminated (a test can no
///    longer reach user rows at all).
#[tokio::test]
async fn calibration_delete_all() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // Snapshot the pre-existing rows (the list is global and may carry rows
    // the test did not create) — they must come back byte-identical.
    let preexisting: Vec<Value> = list_questions(&client, &base_url).await;

    // Record two rows of our own (stamped `created_by: 'test'`).
    let r1 = record_question(&client, &base_url, "Delete-all q1", "Delete-all a1").await;
    let r2 = record_question(&client, &base_url, "Delete-all q2", "Delete-all a2").await;

    // DELETE /calibration/questions?created_by=test — 200 with the deleted
    // count (exactly our two rows).
    let (status, del_text) =
        delete_json_status(&client, &format!("{base_url}/calibration/questions?created_by=test"), &json!({})).await;
    assert_eq!(status, StatusCode::OK, "body: {del_text}");
    let del: Value = serde_json::from_str(&del_text).expect("the delete-all body is valid JSON: {del_text}");
    let deleted = del["deleted"].as_u64().expect("the delete-all response carries a numeric deleted count: {del_text}");
    assert_eq!(deleted, 2, "the scoped delete removes exactly our rows: {del_text}");

    // Our rows are gone; every pre-existing row is intact (same row set,
    // each row byte-identical — content, flag, provenance, timestamp).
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

/// 7. `DELETE /calibration/questions/<id>` on a nonexistent id 404s and
///    NAMES the id.
#[tokio::test]
async fn calibration_delete_404() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let bogus = "no-such-calibration-question";
    let (status, text) =
        delete_json_status(&client, &format!("{base_url}/calibration/questions/{bogus}"), &json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "body: {text}");
    let v: Value = serde_json::from_str(&text).expect("the 404 body is valid JSON: {text}");
    let err = v["error"].as_str().expect("the 404 carries an error string: {text}");
    assert!(err.contains(bogus), "the 404 must NAME the id: {err}");
    // No data was created → nothing to clean up.
}

/// 8. `PATCH /calibration/questions/:id` updates the `answer` only (the
///    `question` is static) and does NOT add, remove, or rewrite ANY
///    `conversation_messages` row (D12 — history is never rewritten).
#[tokio::test]
async fn calibration_answer_edit_leaves_transcript() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let app_id = uuid::Uuid::new_v4().to_string();

    // A conversation with a transcript to assert against (root user + assy).
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Calibration Answer Edit")
                .application_id(app_id.clone())
                .root_user("ae")
                .root_assy("mock: ae"),
        )
        .await;

    // Record a row with a known original answer.
    let q_id = record_question(&client, &base_url, "AE question", "AE original answer").await;

    // Snapshot the transcript BEFORE the edit.
    let before = snapshot_conversation_messages().await;

    // PATCH /calibration/questions/:id — answer only.
    let (status, patch_text) = patch_json_status(
        &client,
        &format!("{base_url}/calibration/questions/{q_id}"),
        &json!({ "answer": "AE edited answer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {patch_text}");

    // The answer actually changed in the global list (question unchanged).
    let list = list_questions(&client, &base_url).await;
    let row = find_row(&list, &q_id).unwrap_or_else(|| panic!("the edited row is present: {}", render(&list)));
    assert_eq!(row["answer"], json!("AE edited answer"), "the answer was updated: {row}");
    assert_eq!(row["question"], json!("AE question"), "the question is static (unchanged): {row}");

    // The transcript is byte-identical (D12 — no add/modify of
    // conversation_messages).
    let after = snapshot_conversation_messages().await;
    assert_eq!(before, after, "the answer edit must NOT touch conversation_messages (D12)");

    // Cleanup: delete our row (via the public DELETE endpoint) and the job.
    let (dstatus, dtext) =
        delete_json_status(&client, &format!("{base_url}/calibration/questions/{q_id}"), &json!({})).await;
    assert_eq!(dstatus, StatusCode::OK, "body: {dtext}");
    let (jstatus, jtext) = delete_json_status(&client, &format!("{base_url}/applications/{app_id}"), &json!({})).await;
    assert_eq!(jstatus, StatusCode::OK, "body: {jtext}");

    let _ = forest; // alive until here: its Drop cleans up the conversation
                    // (the app delete above already removed the job and its link rows).
}
