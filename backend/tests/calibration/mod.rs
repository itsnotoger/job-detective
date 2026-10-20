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
//!   rewritten, prompt-cache safety);
//! - **D5 happy path** (test 9): `POST /calibration/derive` (mock) returns a
//!   draft that INCORPORATES the recorded answer (the recorded Q&A reaches the
//!   LLM and round-trips into the draft) and does NOT write `user_background`
//!   — the re-derive half of the sign-off boundary (the non-write guarantee is
//!   pinned separately by test 3);
//! - **D6 background reaches the provider** (test 10): the approved user
//!   background reaches the provider's System message — the System message is
//!   NOT persisted to the DB (only the system prompt is un-stored), so the
//!   mock's `[MOCK_ECHO_SYSTEM]` seam (echoes the received System text back as
//!   the reply) is the only observable; the test sets a sentinel background
//!   under the `default` key, chats with the trigger, and asserts the reply
//!   contains the sentinel.
//! - **D7 body background** (test 11, plan 0109 inc 5): `POST
//!   /calibration/derive` computes the draft from the request's `background`
//!   body text (what the user is looking at in the editor) — the mock's
//!   echoed draft CONTAINS the body text and NOT the saved row (no DB
//!   fallback);
//! - **D7 background contract** (test 12, plan 0109 inc 5): a missing
//!   `background` 400s and NAMES `background` (checked before any lookup —
//!   like `model_id`).
//!
//! Test hygiene (HARD): the library is GLOBAL (plan 0048 D1), so tests
//! cannot assert list length or emptiness — they locate their own rows by
//! the server-returned id. The job-delete cascade is gone, so each test that
//! records a row EXPLICITLY deletes it via the public DELETE endpoint so no
//! orphan row is left behind (the delete-all test's snapshot/restore of
//! pre-existing rows uses direct SQL — that path has no endpoint). All tests
//! are read-only with respect to `user_background` EXCEPT the D6 test (test
//! 10) and the D7 test (test 11), which write a sentinel under the `default`
//! key — each restored byte-exactly by an RAII guard on drop (success or
//! panic) — because the System message / the derive prompt are not persisted
//! to the DB, so the mock's echo is the only observable. The delete-all test
//! legitimately wipes the whole (global) library, so it snapshots the
//! pre-existing rows first and restores them (exact id/content/timestamp)
//! afterward, leaving the library as it found it.
//!
//! Twelve `#[tokio::test]`s against a running backend (mock provider).

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};

use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_db_pool, get_json_status, get_parsed, patch_json_status,
    post_json_status, post_run, put_json_status, Forest, ForestGrow, TreeSpec,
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

/// RAII cleanup for the `default` user background (plan 0048 inc 4, D6). The
/// D6 test is the first to WRITE the user's own `default` background, so it
/// MUST leave it exactly as it found it. Stores the prior state (row absent →
/// `None`; present → `Some(content)`) and restores it on drop (success or
/// panic): `None` → delete the row the test created; `Some(c)` → upsert `c`
/// back (the same upsert the public `PUT /user-background` issues).
struct BkgGuard {
    prior: Option<String>,
}

impl BkgGuard {
    fn new(prior: Option<String>) -> Self {
        Self { prior }
    }
}

impl Drop for BkgGuard {
    fn drop(&mut self) {
        let prior = self.prior.take();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_time().build() {
                rt.block_on(async {
                    let pool = get_db_pool().await;
                    match prior {
                        Some(content) => {
                            let _ = sqlx::query!(
                                "INSERT INTO user_background(key, content) VALUES('default', ?) \
                                 ON CONFLICT(key) DO UPDATE SET content = excluded.content, \
                                 updated_at = datetime('now')",
                                content
                            )
                            .execute(&pool)
                            .await;
                        }
                        None => {
                            let _ =
                                sqlx::query!("DELETE FROM user_background WHERE key = 'default'").execute(&pool).await;
                        }
                    }
                });
            }
            let _ = tx.send(());
        });
        // Block until the cleanup thread finishes.
        let _ = rx.recv();
    }
}

/// RAII cleanup for the server-generated conversation a successful chat test
/// creates (plan 0048 inc 4, D6): deletes it (messages first, then the row) on
/// drop — success or panic — so no test row is left in the dev DB. Mirrors
/// `ConvGuard` in `conversation_creation.rs`.
struct ConvGuard {
    conv_id: Option<String>,
}

impl ConvGuard {
    fn new(conv_id: String) -> Self {
        Self { conv_id: Some(conv_id) }
    }
}

impl Drop for ConvGuard {
    fn drop(&mut self) {
        let Some(conv_id) = self.conv_id.take() else { return };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_time().build() {
                rt.block_on(async {
                    let pool = get_db_pool().await;
                    let _ = sqlx::query!("DELETE FROM conversation_messages WHERE conversation_id = ?", conv_id)
                        .execute(&pool)
                        .await;
                    let _ = sqlx::query!("DELETE FROM conversations WHERE id = ?", conv_id).execute(&pool).await;
                });
            }
            let _ = tx.send(());
        });
        // Block until the cleanup thread finishes.
        let _ = rx.recv();
    }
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

    // The `background` body field (plan 0109 inc 5, D7): the editor's current
    // text — what the user is looking at, not the saved row.
    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive"),
        &json!({ "model_id": "test-model", "background": "Calibration Derive test background" }),
    )
    .await;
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

/// 9. D5 happy path (plan 0048 inc 4): `POST /calibration/derive` (mock)
///    returns a draft that INCORPORATES the recorded answer — the recorded Q&A
///    reaches the LLM and round-trips into the draft (the re-derive half of the
///    sign-off boundary). Mock-determinism contract: a single `[System, User]`
///    call with no Assistant message → the mock echoes the LAST User message,
///    which carries the recorded answers + current background, so the draft is
///    a pure function that CONTAINS the recorded question and answer. The
///    non-write guarantee is pinned separately (test 3); here we also assert it
///    (the draft is a proposal, NOT persisted).
#[tokio::test]
async fn calibration_derive_draft_incorporates_recorded_answer() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // Record an answer the derive will read.
    let question = "0048 inc4 happy path question";
    let answer = "0048 inc4 happy path answer";
    let q_id = record_question(&client, &base_url, question, answer).await;

    // Capture the `default` background BEFORE the derive (read-only).
    let before = get_default_background(&client, &base_url).await;

    // The `background` body field (plan 0109 inc 5, D7): the editor's current
    // text — what the user is looking at, not the saved row.
    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive"),
        &json!({ "model_id": "test-model", "background": "0048 inc4 happy path background" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {drv}");
    let draft = drv["draft"].as_str().expect("the derive response carries a draft string").to_string();

    // Happy path: the draft is non-empty AND incorporates the recorded Q&A
    // (the recorded answer reached the LLM and came back in the draft).
    assert!(!draft.is_empty(), "the draft is non-empty: {drv}");
    assert!(
        draft.contains(question),
        "the draft INCORPORATES the recorded question (the Q&A reached the LLM): {draft}"
    );
    assert!(draft.contains(answer), "the draft INCORPORATES the recorded answer (the Q&A reached the LLM): {draft}");

    // Sign-off boundary: the draft is a proposal — the `default` background is
    // byte-identical after the derive (no auto-save).
    let after = get_default_background(&client, &base_url).await;
    assert_eq!(
        before, after,
        "derive must NOT write user_background (the default key must be \
         byte-identical before and after)"
    );

    // Cleanup: delete the recorded row via the public DELETE endpoint (the
    // global library is not ours to leave rows in).
    let (dstatus, dtext) =
        delete_json_status(&client, &format!("{base_url}/calibration/questions/{q_id}"), &json!({})).await;
    assert_eq!(dstatus, StatusCode::OK, "body: {dtext}");
}

/// 10. D6 (plan 0048 inc 4): the approved user background reaches the
///     provider's System message. The System message is NOT persisted to the
///     DB (only the system prompt is un-stored), so the mock's
///     `[MOCK_ECHO_SYSTEM]` seam — which echoes the received System message
///     text back as the assistant reply — is the ONLY observable. The test
///     sets a unique sentinel background under the `default` key (the same key
///     `load_user_background` reads for `build_messages`), chats with the echo
///     trigger, and asserts the assistant reply CONTAINS the sentinel. Teardown
///     is RAII: `BkgGuard` restores the `default` background to its exact
///     pre-test state (row absent/present + content) and `ConvGuard` deletes
///     the server-generated conversation (messages first) — success or panic —
///     so no orphan data remains.
#[tokio::test]
async fn background_reaches_provider_system_message() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;

    // Capture the EXACT prior state of the `default` background (row absent →
    // None; present → Some(content)) so teardown restores it precisely.
    let prior_default: Option<String> =
        sqlx::query_scalar!("SELECT content FROM user_background WHERE key = 'default'")
            .fetch_optional(&pool)
            .await
            .expect("reading the prior default background succeeds");
    let _bkg_guard = BkgGuard::new(prior_default);

    // Set a unique sentinel background under the `default` key (the same key
    // the LLM path reads) via the public PUT endpoint.
    const SENTINEL: &str = "ZZ_BG_SENTINEL_0048";
    let (status, put_text) =
        put_json_status(&client, &format!("{base_url}/user-background"), &json!({ "content": SENTINEL })).await;
    assert_eq!(status, StatusCode::OK, "body: {put_text}");
    assert_eq!(
        get_default_background(&client, &base_url).await,
        SENTINEL,
        "the sentinel background is stored under the default key"
    );

    // Chat with the echo trigger: the mock echoes the received System message
    // (which carries the background) back as the assistant reply.
    let chat: Value = post_run(
        &client,
        &base_url,
        &json!({
            "message": "[MOCK_ECHO_SYSTEM]",
            "model_id": "test-model",
        }),
    )
    .await;
    let conv_id = chat["conversation_id"].as_str().expect("the chat response carries a conversation_id").to_string();
    // Arm the conversation guard immediately: even if a later assert fails, the
    // server-generated conversation is deleted on drop (no orphan row).
    let _conv_guard = ConvGuard::new(conv_id);

    let reply = chat["reply"].as_str().expect("the chat response carries a reply string").to_string();
    assert!(
        reply.contains(SENTINEL),
        "the approved background must reach the provider's System message \
         (the echoed assistant reply must contain the sentinel): {reply}"
    );

    // Teardown is RAII: `_bkg_guard` restores the `default` background to its
    // exact prior state and `_conv_guard` deletes the conversation (messages
    // first) on drop — success or panic. No orphan data remains.
}

/// 11. D7 (plan 0109 inc 5): `POST /calibration/derive` computes the draft
///     from the request's `background` body text — what the user is looking
///     at in the editor — NOT the saved row. The saved row gets a unique
///     sentinel (the text the OLD DB-reading code would have used); the body
///     carries different text. Mock-determinism contract: the mock echoes the
///     LAST User message byte-for-byte, so the draft must CONTAIN the body
///     text and NOT the saved-row sentinel (no DB fallback). Teardown is
///     RAII: `BkgGuard` restores the `default` background to its exact prior
///     state (success or panic), and the recorded question row is deleted via
///     the public DELETE endpoint BEFORE the draft asserts, so a failed
///     derive assert cannot orphan it.
#[tokio::test]
async fn calibration_derive_uses_body_background() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;

    // Capture the EXACT prior state of the `default` background (row absent →
    // None; present → Some(content)) so teardown restores it precisely.
    let prior_default: Option<String> =
        sqlx::query_scalar!("SELECT content FROM user_background WHERE key = 'default'")
            .fetch_optional(&pool)
            .await
            .expect("reading the prior default background succeeds");
    let _bkg_guard = BkgGuard::new(prior_default);

    // Saved row: a unique sentinel — the text a DB-reading implementation
    // would have used. It must NOT reach the draft.
    const SAVED: &str = "ZZ_SAVED_ROW_0109";
    let (status, put_text) =
        put_json_status(&client, &format!("{base_url}/user-background"), &json!({ "content": SAVED })).await;
    assert_eq!(status, StatusCode::OK, "body: {put_text}");

    // A recorded question so the answers section is non-empty (the two
    // sections of the User message stay distinguishable in the echo).
    let q_id = record_question(&client, &base_url, "D7 body question", "D7 body answer").await;

    // Body text: different from the saved row — the editor's current text.
    const BODY: &str = "ZZ_BODY_TEXT_0109";
    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive"),
        &json!({ "model_id": "test-model", "background": BODY }),
    )
    .await;

    // Delete the recorded row BEFORE asserting — a failed derive assert must
    // not leave an orphan in the global library.
    let (dstatus, dtext) =
        delete_json_status(&client, &format!("{base_url}/calibration/questions/{q_id}"), &json!({})).await;
    assert_eq!(dstatus, StatusCode::OK, "body: {dtext}");

    assert_eq!(status, StatusCode::OK, "body: {drv}");
    let draft = drv["draft"].as_str().expect("the derive response carries a draft string").to_string();
    assert!(
        draft.contains(BODY),
        "the draft must contain the BODY background (what the user is looking \
         at), not the saved row: {draft}"
    );
    assert!(!draft.contains(SAVED), "the draft must NOT contain the saved-row background (no DB fallback): {draft}");

    // Teardown is RAII: `_bkg_guard` restores the `default` background to its
    // exact prior state on drop (success or panic).
}

/// 12. D7 (plan 0109 inc 5): a missing `background` 400s and NAMES
///     `background` — checked before any lookup (no DB fallback, so no job or
///     background row needs to exist).
#[tokio::test]
async fn calibration_derive_missing_background_400s() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // model_id present, background absent → 400 naming background.
    let (status, drv) =
        post_parsed(&client, &format!("{base_url}/calibration/derive"), &json!({ "model_id": "test-model" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {drv}");
    let err = drv["error"].as_str().expect("the 400 carries an error string");
    assert!(err.contains("background"), "the 400 must name background: {err}");
}
