//! Calibration Q&A (plan 0036, backend): the record/derive loop + the delete
//! and answer-edit endpoints (plan 0048 increment 2) over the
//! `calibration_questions` table —
//!
//! - **round-trip** (test 1): record a Q&A → `GET /calibration/questions`
//!   (the global list — plan 0048 D1 de-scoped it from jobs) returns it with
//!   the recorded fields; deleting the job does NOT remove it (the
//!   `application_id` FK cascade is gone — D4 durability: calibration is
//!   about the user, not the thread);
//! - **ordering** (test 2): the global list comes back in insertion order
//!   (`created_at ASC, rowid ASC` — pinned here by matching the
//!   server-returned ids);
//! - **derive** (test 3): `POST /calibration/derive` (mock) returns a
//!   non-empty `draft` and does NOT write `user_background` — `GET
//!   /user-background` (the `default` key) is byte-identical before and
//!   after; the recorded answer survives the job delete (D4);
//! - **model_id contract** (test 4): a missing `model_id` 400s and names
//!   `model_id` on `derive` (checked before any lookup, so no job needs to
//!   exist). The `suggest` endpoint was retired by plan 0048 inc 2;
//! - **delete-one** (test 5): `DELETE /calibration/questions/:id` removes
//!   exactly that row — it disappears from the global list;
//! - **delete-all** (test 6): `DELETE /calibration/questions` returns the
//!   deleted count (every row that existed) and the rows are gone;
//! - **delete 404** (test 7): `DELETE /calibration/questions/<id>` on a
//!   nonexistent id 404s and NAMES the id;
//! - **answer edit** (test 8): `PATCH /calibration/questions/:id` updates the
//!   `answer` only (the `question` is static) and does NOT add, remove, or
//!   rewrite ANY `conversation_messages` row (D12 — history is never
//!   rewritten, prompt-cache safety).
//!
//! Test hygiene (HARD): the library is GLOBAL (plan 0048 D1), so tests
//! cannot assert list length or emptiness — they locate their own rows by
//! the server-returned id. The job-delete cascade is gone, so each test that
//! records a row EXPLICITLY deletes it via the public DELETE endpoint so no
//! orphan row is left behind (the delete-all test's snapshot/restore of
//! pre-existing rows uses direct SQL — that path has no endpoint). No test
//! ever writes the real
//! user background (the `default` key is the user's own data) — the derive
//! test is a read-only assertion only. The delete-all test legitimately wipes
//! the whole (global) library, so it snapshots the pre-existing rows first
//! and restores them (exact id/content/timestamp) afterward, leaving the
//! library as it found it.
//!
//! Eight `#[tokio::test]`s against a running backend (mock provider).

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};

use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_db_pool, get_json_status, get_parsed, patch_json_status,
    post_json_status, Forest, ForestGrow, TreeSpec,
};

/// POST a JSON body and parse the response; returns (status, parsed).
async fn post_parsed(client: &Client, url: &str, body: &Value) -> (StatusCode, Value) {
    let (status, text) = post_json_status(client, url, body).await;
    let value: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("response body is valid JSON: {text}"));
    (status, value)
}

/// Record one Q&A; returns the server-assigned question id.
async fn record_question(client: &Client, base_url: &str, question: &str, answer: &str) -> String {
    let (status, rec) = post_parsed(
        client,
        &format!("{base_url}/calibration/questions"),
        &json!({ "question": question, "answer": answer }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {rec}");
    rec["id"].as_str().expect("the record response carries an id string").to_string()
}

/// `GET /calibration/questions` — the full global list (may carry
/// pre-existing rows; callers locate their own rows by id).
async fn list_questions(client: &Client, base_url: &str) -> Vec<Value> {
    let (status, list) = get_parsed(client, &format!("{base_url}/calibration/questions")).await;
    assert_eq!(status, StatusCode::OK, "body: {list}");
    list.as_array().expect("the list is an array").clone()
}

/// Find a row by id in a question list.
fn find_row<'a>(list: &'a [Value], id: &str) -> Option<&'a Value> {
    list.iter().find(|q| q["id"] == json!(id))
}

/// Render a question list as a JSON string for panic messages.
fn render(list: &[Value]) -> String {
    serde_json::to_string(list).unwrap_or_else(|_| "<unserializable>".to_string())
}

/// Snapshot `conversation_messages` as an ordered set of `id|role|content`
/// strings (ordered by rowid). A byte-identical before/after snapshot proves
/// an operation added, removed, or rewrote NO transcript row (D12).
async fn snapshot_conversation_messages() -> Vec<String> {
    let pool = get_db_pool().await;
    sqlx::query_scalar!("SELECT id || '|' || role || '|' || content FROM conversation_messages ORDER BY rowid")
        .fetch_all(&pool)
        .await
        .expect("snapshotting conversation_messages succeeds")
}

/// Restore calibration rows (exact id/question/answer/created_at) via direct
/// SQL — used by the delete-all test to put the global library back to its
/// pre-test state after the endpoint legitimately wipes it.
async fn restore_calibration_rows(rows: &[Value]) {
    let pool = get_db_pool().await;
    for row in rows {
        let id = row["id"].as_str().expect("each row carries an id");
        let question = row["question"].as_str().expect("each row carries a question");
        let answer = row["answer"].as_str().expect("each row carries an answer");
        let created_at = row["created_at"].as_str().expect("each row carries a created_at");
        sqlx::query!(
            "INSERT INTO calibration_questions (id, question, answer, created_at) VALUES (?, ?, ?, ?)",
            id,
            question,
            answer,
            created_at
        )
        .execute(&pool)
        .await
        .expect("restoring the pre-existing calibration row succeeds");
    }
}

/// `GET /user-background` (the `default` key) — returns the raw content.
/// Read-only: never called with a write.
async fn get_default_background(client: &Client, base_url: &str) -> String {
    let (status, text) = get_json_status(client, &format!("{base_url}/user-background")).await;
    assert_eq!(status, StatusCode::OK, "body: {text}");
    let value: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("response body is valid JSON: {text}"));
    value["content"].as_str().expect("the background response carries a content string").to_string()
}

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

/// 3. Derive (mock) returns a non-empty draft and does NOT write the
///    `default` user background (byte-identical before and after).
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

    let (status, drv) =
        post_parsed(&client, &format!("{base_url}/calibration/derive"), &json!({ "model_id": "test-model" })).await;
    assert_eq!(status, StatusCode::OK, "body: {drv}");
    let draft = drv["draft"].as_str().expect("the derive response carries a draft string").to_string();
    assert!(!draft.is_empty(), "the draft is non-empty: {drv}");

    // The `default` background is byte-identical after the derive (no
    // auto-save — the sign-off boundary).
    let after = get_default_background(&client, &base_url).await;
    assert_eq!(
        before, after,
        "derive must NOT write user_background (the default key must be \
         byte-identical before and after)"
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

    // Derive without model_id → 400 naming model_id.
    let (status, drv) = post_parsed(&client, &format!("{base_url}/calibration/derive"), &json!({})).await;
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

/// 6. `DELETE /calibration/questions` returns the deleted count (every row
///    that existed) and the rows are gone.
#[tokio::test]
async fn calibration_delete_all() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // Snapshot ALL pre-existing rows (the list is global) so we can restore
    // them after the endpoint legitimately wipes the whole library.
    let preexisting: Vec<Value> = list_questions(&client, &base_url).await;

    // Record two rows of our own.
    let r1 = record_question(&client, &base_url, "Delete-all q1", "Delete-all a1").await;
    let r2 = record_question(&client, &base_url, "Delete-all q2", "Delete-all a2").await;
    let total_before = preexisting.len() + 2;

    // DELETE /calibration/questions — 200 with the deleted count.
    let (status, del_text) =
        delete_json_status(&client, &format!("{base_url}/calibration/questions"), &json!({})).await;
    assert_eq!(status, StatusCode::OK, "body: {del_text}");
    let del: Value = serde_json::from_str(&del_text).expect("the delete-all body is valid JSON: {del_text}");
    let deleted = del["deleted"].as_u64().expect("the delete-all response carries a numeric deleted count: {del_text}");
    assert_eq!(deleted as usize, total_before, "the deleted count matches every row that existed: {del_text}");

    // Our rows are gone from the (now empty) global list.
    let list2 = list_questions(&client, &base_url).await;
    assert!(find_row(&list2, &r1).is_none(), "our row 1 is gone: {}", render(&list2));
    assert!(find_row(&list2, &r2).is_none(), "our row 2 is gone: {}", render(&list2));

    // Restore the pre-existing user rows (exact id/content/timestamp) — the
    // endpoint wiped them; the test must leave the library as it found it.
    restore_calibration_rows(&preexisting).await;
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
