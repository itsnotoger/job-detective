//! The save-time inclusion pass + the D6 save state machine (plan 0128 Inc 4),
//! exercised end-to-end over the PUBLIC API on DEDICATED test keys (the
//! production `key='default'` row is never written; `BackgroundKeyGuard`
//! deletes each test-key row on drop, and `QuestionRowGuard` deletes each
//! recorded library row on drop — success or panic — so the run leaves the
//! `default` row byte-identical and no test row behind).
//!
//! - **(a)** the DERIVE System message carries the recorded question rows AND
//!   the request background (observed via the `[MOCK_ECHO_SYSTEM]` seam, which
//!   echoes the resolved System message back as the draft);
//! - **(b)** the INCLUSION PASS System message carries the save's content AND
//!   the question rows (same seam on a validating PUT: the mock echoes the
//!   resolved System message, the handler strict-parses it as verdicts and
//!   fails, surfacing the raw model output — the echoed System text — in the
//!   400 error);
//! - **(c)** a FAILED derive (`[MOCK_ERROR]` in the System) writes NOTHING —
//!   the prior draft is cleared at derive start (txn 1 ran) but never re-written
//!   (txn 2 aborted), the flags are untouched, and the raw provider error is
//!   surfaced;
//! - **(d)** a FAILED inclusion pass (`[MOCK_ERROR]` in the System) writes
//!   NOTHING — the stored content and saved provenance are byte-identical and
//!   the flags are untouched (D7 evaluate-first-then-write), and the raw
//!   provider error is surfaced;
//! - **(e)** the D6 save state machine: a save with a PENDING draft + no
//!   `applied_model` 409s (must-choose); a save WITH `applied_model` records
//!   `derived_from_model` = the sent model and rewrites the flags; a
//!   hand-written save (no model, content changed) records
//!   `derived_from_model` = NULL; a no-op save (no model, content unchanged)
//!   returns 204 No Content (no body) and leaves provenance + flags UNTOUCHED;
//!   and `validate = false` assumes the scoped creator's
//!   questions included WITHOUT an LLM call (plan 0122 scoping: every save
//!   here passes `created_by: 'test'`, so the flag writes reach ONLY the
//!   suite's own rows);
//! - **(f)** the scoped-write contract (0128 follow-up D): a save with
//!   `created_by` present flips ONLY that creator's rows — a row stamped with
//!   a different creator keeps its flag.
use super::*;

/// RAII cleanup for the `calibration_questions` rows a test records: deletes
/// each tracked row (by id) on drop — success or panic — so no orphan row is
/// left in the global library (the seal gate asserts byte-identity of the
/// table). Direct SQL (like `BackgroundKeyGuard`) so the sync `drop` can clean
/// up.
struct QuestionRowGuard {
    ids: Vec<String>,
}

impl QuestionRowGuard {
    fn new() -> Self {
        Self { ids: Vec::new() }
    }
    /// Track a recorded row for cleanup on drop (borrows — the caller keeps
    /// owning the id for later assertions).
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
        // Block until the cleanup thread finishes.
        let _ = rx.recv();
    }
}

/// PUT a JSON body and parse the response; returns (status, parsed). (PUT
/// analogue of `post_parsed`.)
async fn put_parsed(client: &Client, url: &str, body: &Value) -> (StatusCode, Value) {
    let (status, text) = put_json_status(client, url, body).await;
    let value: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("response body is valid JSON: {text}"));
    (status, value)
}

/// The `background_included` flag of one library row, read through the public
/// `GET /calibration/questions` (the global list — callers locate their own row
/// by id).
fn row_flag(list: &[Value], id: &str) -> bool {
    find_row(list, id)
        .expect("the recorded row is present in the global list")
        .get("background_included")
        .and_then(|v| v.as_bool())
        .expect("the row carries a boolean background_included")
}

/// Record one Q&A stamped with an EXPLICIT creator (the `record_question`
/// analogue for a non-default stamp): test (f) owns a second creator stamp
/// (`'test-other'`) to prove a scoped save reaches only the scoped creator's
/// rows.
async fn record_question_as(client: &Client, base_url: &str, question: &str, answer: &str, created_by: &str) -> String {
    let (status, rec) = post_parsed(
        client,
        &format!("{base_url}/calibration/questions"),
        &json!({ "question": question, "answer": answer, "created_by": created_by }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {rec}");
    rec["id"].as_str().expect("the record response carries an id string").to_string()
}

/// (a) The DERIVE System message carries the recorded question rows AND the
///     request background. The System message is NOT persisted to the DB, so
///     the mock's `[MOCK_ECHO_SYSTEM]` seam — which echoes the received System
///     message text back as the reply — is the only observable. The marker is
///     placed in the request `background` (the `{{user_background}}` slot); the
///     recorded question row (scoped `created_by: 'test'`) fills
///     `{{questions}}`. The derive stores the echoed System text verbatim as the
///     draft, so asserting both sentinels appear in the draft proves both the
///     question rows and the background reached the provider's System message.
#[tokio::test]
async fn derive_system_message_carries_questions_and_background() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-inc4-a";
    const BG: &str = "[MOCK_ECHO_SYSTEM] test0128-inc4-a-background";
    const QUESTION: &str = "test0128-inc4-a-question";
    const ANSWER: &str = "test0128-inc4-a-answer";

    // Arm the guards before any write: even a failed record/derive assert leaves
    // no row behind.
    let mut q_guard = QuestionRowGuard::new();
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    // A recorded question (scoped `created_by: 'test') so `{{questions}}` is
    // non-empty and carries a known sentinel.
    let q_id = record_question(&client, &base_url, QUESTION, ANSWER).await;
    q_guard.track(&q_id);

    // Derive with the echo marker in the `background` (the `{{user_background}}`
    // slot). The resolved System message (derive-prompt.txt) carries the marker
    // → the mock echoes the ENTIRE System text back as the draft.
    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive?key={KEY}"),
        &json!({ "model_id": "test-model", "background": BG, "created_by": "test" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {drv}");
    let draft = drv["draft"].as_str().expect("the derive response carries a draft string").to_string();

    // Both sentinels reached the provider's System message (echoed into the
    // draft): the recorded question row AND the request background.
    assert!(draft.contains(QUESTION), "the recorded question row must reach the derive's System message: {draft}");
    assert!(
        draft.contains("test0128-inc4-a-background"),
        "the request background must reach the derive's System message: {draft}"
    );

    // Teardown is RAII: `_bg_guard` deletes the test-key row, `q_guard` deletes
    // the recorded row — success or panic.
}

/// (b) The INCLUSION PASS System message carries the save's content AND the
///     question rows. Same seam, on a validating PUT: the marker is placed in
///     the save's `content` (the `{{user_background}}` slot); the recorded
///     question row fills `{{questions}}`. The mock echoes the resolved System
///     text back as the reply; the handler strict-parses it as verdicts and
///     FAILS (the prompt text is not verdicts), surfacing the raw model output —
///     the echoed System text — in the 400 error. Asserting both sentinels are
///     in the error proves both the save content and the question rows reached
///     the inclusion pass's System message.
#[tokio::test]
async fn inclusion_pass_system_message_carries_content_and_questions() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-inc4-b";
    const CONTENT: &str = "[MOCK_ECHO_SYSTEM] test0128-inc4-b-content";
    const QUESTION: &str = "test0128-inc4-b-question";
    const ANSWER: &str = "test0128-inc4-b-answer";

    let mut q_guard = QuestionRowGuard::new();
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    let q_id = record_question(&client, &base_url, QUESTION, ANSWER).await;
    q_guard.track(&q_id);

    // A validating save (validate absent = true) with the echo marker in the
    // content. The inclusion pass's System message carries the marker → the mock
    // echoes the System text back → the handler strict-parses it and fails
    // (the prompt text is not `<index>: <true|false>` lines) → 400 with the raw
    // model output (the echoed System text) in the error.
    let (status, putv) = put_parsed(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": CONTENT, "model_id": "test-model", "created_by": "test" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {putv}");
    let err = putv["error"].as_str().expect("the 400 carries an error string");

    // Both sentinels reached the inclusion pass's System message (echoed into
    // the raw model output the 400 surfaces): the save's content AND the
    // recorded question row.
    assert!(
        err.contains("test0128-inc4-b-content"),
        "the save content must reach the inclusion pass's System message: {err}"
    );
    assert!(err.contains(QUESTION), "the recorded question row must reach the inclusion pass's System message: {err}");

    // The strict parse failed → nothing was written (D7): the test-key row was
    // never created.
    let v = get_background_value(&client, &base_url, KEY).await;
    assert_eq!(v["content"], json!(""), "a failed pass writes no content: {v}");
    assert_eq!(v["derived_from_model"], json!(null), "a failed pass writes no provenance: {v}");
}

/// (c) A FAILED derive (`[MOCK_ERROR]` in the System) writes NOTHING. A prior
///     successful derive writes a draft; the failed derive clears it at derive
///     start (txn 1 ran) and, when the LLM call fails, aborts BEFORE the draft
///     write (txn 2) — so the prior draft is gone and no new one is written, the
///     flags are untouched, and the raw provider error is surfaced (502).
#[tokio::test]
async fn failed_derive_writes_nothing() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-inc4-c";
    const BG: &str = "test0128-inc4-c-background";

    let mut q_guard = QuestionRowGuard::new();
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    // A clean recorded question (scoped `created_by: 'test') so the FIRST
    // (successful) derive has non-empty `{{questions}}` and no marker.
    let q_id = record_question(&client, &base_url, "test0128-inc4-c-q1", "test0128-inc4-c-a1").await;
    q_guard.track(&q_id);

    // Successful derive → 200, a draft is written to the keyed row.
    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive?key={KEY}"),
        &json!({ "model_id": "test-model", "background": BG, "created_by": "test" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {drv}");
    let v = get_background_value(&client, &base_url, KEY).await;
    assert!(
        v["draft"].is_object() && v["draft"]["text"].is_string() && !v["draft"]["text"].as_str().unwrap().is_empty(),
        "the successful derive wrote a pending draft: {v}"
    );

    // Record a question whose TEXT carries `[MOCK_ERROR]` (scoped `created_by:
    // 'test'), so the NEXT derive's System message carries the marker.
    let q_err = record_question(&client, &base_url, "[MOCK_ERROR] test0128-inc4-c-q2", "test0128-inc4-c-a2").await;
    q_guard.track(&q_err);

    // Failed derive: the System message carries `[MOCK_ERROR]` → the mock returns
    // a BadGateway. The handler clears the prior draft at derive start (txn 1)
    // and aborts BEFORE writing the new one (txn 2) → the raw error is surfaced
    // and NOTHING is written.
    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive?key={KEY}"),
        &json!({ "model_id": "test-model", "background": BG, "created_by": "test" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "body: {drv}");
    let err = drv["error"].as_str().expect("the 502 carries an error string");
    assert!(err.contains("[MOCK_ERROR]"), "the raw provider error (naming the seam) is surfaced: {err}");

    // Nothing was written: the prior draft was cleared (txn 1 ran) and never
    // re-written (txn 2 aborted).
    let v = get_background_value(&client, &base_url, KEY).await;
    assert_eq!(v["draft"], json!(null), "the failed derive cleared the prior draft and wrote no new one: {v}");

    // Teardown is RAII: `_bg_guard` deletes the test-key row, `q_guard` deletes
    // both recorded rows — success or panic.
}

/// (d) A FAILED inclusion pass (`[MOCK_ERROR]` in the System) writes NOTHING. A
///     prior derived save stores content + provenance; the failed validating
///     save (the marker in the save content → the inclusion pass's System
///     message carries it → the mock returns a BadGateway) aborts BEFORE the
///     write transaction (D7 evaluate-first-then-write) — so the stored content
///     and saved provenance are byte-identical and the flags are untouched, and
///     the raw provider error is surfaced (502).
#[tokio::test]
async fn failed_inclusion_pass_writes_nothing() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-inc4-d";
    const CONTENT: &str = "test0128-inc4-d-content";

    let mut q_guard = QuestionRowGuard::new();
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    // A recorded question (scoped `created_by: 'test') so the library is
    // non-empty; its flag is tracked across the save.
    let q_id = record_question(&client, &base_url, "test0128-inc4-d-q1", "test0128-inc4-d-a1").await;
    q_guard.track(&q_id);

    // A prior DERIVED save (applied_model present, validate off → assume-all,
    // scoped to the suite's creator): stores content + records provenance =
    // the sent model, and sets the scoped creator's questions included.
    let (status, putv) = put_parsed(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": CONTENT, "applied_model": "test-model-d", "validate": false, "created_by": "test" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {putv}");
    let v = get_background_value(&client, &base_url, KEY).await;
    assert_eq!(v["content"], json!(CONTENT), "the prior save stored the content: {v}");
    assert_eq!(v["derived_from_model"], json!("test-model-d"), "the prior save recorded provenance: {v}");
    let list = list_questions(&client, &base_url).await;
    assert!(row_flag(&list, &q_id), "the assume-all save set the question included: {list:?}");

    // A FAILED validating save: the marker is in the save content → the
    // inclusion pass's System message carries it → the mock returns a BadGateway
    // → the handler aborts BEFORE the write transaction → NOTHING is written.
    let (status, putv) = put_parsed(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": "[MOCK_ERROR] test0128-inc4-d-changed", "model_id": "test-model", "created_by": "test" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "body: {putv}");
    let err = putv["error"].as_str().expect("the 502 carries an error string");
    assert!(err.contains("[MOCK_ERROR]"), "the raw provider error (naming the seam) is surfaced: {err}");

    // NOTHING was written (D7): content and provenance are byte-identical to the
    // prior save, and the flag is untouched.
    let v = get_background_value(&client, &base_url, KEY).await;
    assert_eq!(v["content"], json!(CONTENT), "the failed pass did not change the content: {v}");
    assert_eq!(v["derived_from_model"], json!("test-model-d"), "the failed pass did not change the provenance: {v}");
    let list = list_questions(&client, &base_url).await;
    assert!(row_flag(&list, &q_id), "the failed pass did not change the flag: {list:?}");

    // Teardown is RAII: `_bg_guard` deletes the test-key row, `q_guard` deletes
    // the recorded row — success or panic.
}

/// (e1) D6 must-choose: a save with a PENDING draft + no `applied_model` 409s —
///     the user must resolve (apply/discard) the draft first. The 409 is
///     returned BEFORE any write, so the draft remains and the content is
///     unchanged.
#[tokio::test]
async fn save_pending_draft_no_model_409s() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-inc4-e1";
    const CONTENT: &str = "test0128-inc4-e1-content";

    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    // Seed the keyed row with content via the public PUT (hand-written save,
    // scoped to the suite's creator — the suite never saves unscoped).
    let (status, putv) = put_parsed(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": CONTENT, "validate": false, "created_by": "test" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {putv}");

    // Derive → a pending draft is written to the keyed row.
    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive?key={KEY}"),
        &json!({ "model_id": "test-model", "background": CONTENT, "created_by": "test" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {drv}");
    let v = get_background_value(&client, &base_url, KEY).await;
    assert_eq!(v["draft"], json!({ "text": drv["draft"], "model": "test-model" }), "a draft is pending: {v}");

    // A save with NO applied_model while a draft is pending → 409 (must-choose).
    let (status, putv) = put_parsed(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": "test0128-inc4-e1-changed", "validate": false, "created_by": "test" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "body: {putv}");
    let err = putv["error"].as_str().expect("the 409 carries an error string");
    assert!(err.contains("resolve"), "the 409 names the resolve-first requirement: {err}");

    // The 409 is returned before any write: the draft remains and the content is
    // unchanged.
    let v = get_background_value(&client, &base_url, KEY).await;
    assert_eq!(v["draft"]["model"], json!("test-model"), "the draft is still pending: {v}");
    assert_eq!(v["content"], json!(CONTENT), "the 409 did not change the content: {v}");

    // Teardown is RAII: `_bg_guard` deletes the test-key row on drop.
}

/// (e2) D6 derived save: a save WITH `applied_model` records
///     `derived_from_model` = the sent model (GET shows it) and rewrites the
///     flags (`validate = false` → assume-all: the scoped creator's questions
///     included).
#[tokio::test]
async fn save_applied_model_records_provenance_and_flags() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-inc4-e2";
    const CONTENT: &str = "test0128-inc4-e2-content";

    let mut q_guard = QuestionRowGuard::new();
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    // A recorded question (scoped `created_by: 'test'); starts NOT included.
    let q_id = record_question(&client, &base_url, "test0128-inc4-e2-q1", "test0128-inc4-e2-a1").await;
    q_guard.track(&q_id);
    let list = list_questions(&client, &base_url).await;
    assert!(!row_flag(&list, &q_id), "a fresh row starts not-included: {list:?}");

    // A DERIVED save (applied_model present, validate off → assume-all, scoped
    // to the suite's creator): records provenance = the sent model AND
    // rewrites the scoped creator's flags to included.
    let (status, putv) = put_parsed(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": CONTENT, "applied_model": "test-model-e2", "validate": false, "created_by": "test" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {putv}");
    // The inclusion pass was skipped (validate off): the response carries no
    // claim — both counts are present on the wire and null (assume-all is an
    // assumption, not a finding).
    assert!(
        putv.get("included_questions").is_some_and(|v| v.is_null()),
        "the validate-off response carries included_questions = null: {putv}"
    );
    assert!(
        putv.get("total_questions").is_some_and(|v| v.is_null()),
        "the validate-off response carries total_questions = null: {putv}"
    );
    let v = get_background_value(&client, &base_url, KEY).await;
    assert_eq!(v["content"], json!(CONTENT), "the save stored the content: {v}");
    assert_eq!(v["derived_from_model"], json!("test-model-e2"), "the save recorded provenance = the sent model: {v}");
    assert!(v["derived_at"].as_str().is_some(), "the save recorded derived_at: {v}");

    // The flags were rewritten wholesale (assume-all): the question is now
    // included.
    let list = list_questions(&client, &base_url).await;
    assert!(row_flag(&list, &q_id), "the save rewrote the flags (assume-all): {list:?}");

    // Teardown is RAII.
}

/// (e3) D6 hand-written save: a save with NO `applied_model` (content changed)
///     records `derived_from_model` = NULL — the content is hand-written, not
///     derived.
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

    // A hand-written save (no applied_model, content changed from the empty
    // stored row, validate off → assume-all, scoped to the suite's creator):
    // records NULL provenance.
    let (status, putv) = put_parsed(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": CONTENT, "validate": false, "created_by": "test" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {putv}");
    let v = get_background_value(&client, &base_url, KEY).await;
    assert_eq!(v["content"], json!(CONTENT), "the save stored the content: {v}");
    assert_eq!(v["derived_from_model"], json!(null), "a hand-written save records NULL provenance: {v}");
    assert_eq!(v["derived_at"], json!(null), "a hand-written save records no derived_at: {v}");

    // Teardown is RAII.
}

/// (e4) D6 no-op: a save with NO `applied_model` and content UNCHANGED writes
///     nothing and returns 204 No Content with NO body (nothing was written;
///     the DB already holds exactly the incoming content) — the saved
///     provenance (and flags) are left UNTOUCHED (asserted via a separate
///     GET). A prior derived save records provenance "m"; the no-op save
///     (same content, no model) must NOT clear it (a hand-written save WOULD
///     null it), proving the no-op detection.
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

    // A prior DERIVED save records provenance "m" + content.
    let (status, putv) = put_parsed(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": CONTENT, "applied_model": "m", "validate": false, "created_by": "test" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {putv}");
    let before = get_background_value(&client, &base_url, KEY).await;
    assert_eq!(before["derived_from_model"], json!("m"), "the prior save recorded provenance: {before}");

    // A no-op save: the SAME content, NO applied_model → nothing is written.
    // The backend returns 204 No Content with NO body.
    let (status, body) = put_json_status(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": CONTENT, "validate": false, "created_by": "test" }),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "a no-op save returns 204 No Content: {body}");
    assert_eq!(body, "", "a no-op save returns NO body: {body}");

    // The provenance is UNTOUCHED — still "m" (a hand-written save would have
    // nulled it), and the whole row is byte-identical to the prior save —
    // asserted via a separate GET (the 204 carries no row).
    let after = get_background_value(&client, &base_url, KEY).await;
    assert_eq!(after["derived_from_model"], json!("m"), "the no-op did not change the provenance: {after}");
    assert_eq!(after["content"], json!(CONTENT), "the no-op did not change the content: {after}");
    // derived_at is also untouched (a real re-save would have bumped it).
    assert_eq!(after["derived_at"], before["derived_at"], "the no-op did not change derived_at: {before} vs {after}");

    // Teardown is RAII.
}

/// (e5) D8 assume-all: a save with `validate = false` skips the inclusion pass
///     (NO LLM call) and marks the scoped creator's questions included. The
///     marker `[MOCK_ECHO_SYSTEM]` is in the save content — if the pass RAN
///     (validate true), the mock would echo it and the strict parse would 400;
///     a 200 proves the pass was skipped (no LLM call). The content is stored
///     as-is and the scoped creator's question is included.
#[tokio::test]
async fn save_validate_false_assume_all_no_llm_call() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-inc4-e5";
    // The echo marker in the content: a 200 (not a parse 400) proves the
    // inclusion pass was skipped — no LLM call was made.
    const CONTENT: &str = "[MOCK_ECHO_SYSTEM] test0128-inc4-e5-content";

    let mut q_guard = QuestionRowGuard::new();
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    // A recorded question (scoped `created_by: 'test'); starts NOT included.
    let q_id = record_question(&client, &base_url, "test0128-inc4-e5-q1", "test0128-inc4-e5-a1").await;
    q_guard.track(&q_id);
    let list = list_questions(&client, &base_url).await;
    assert!(!row_flag(&list, &q_id), "a fresh row starts not-included: {list:?}");

    // A save with validate = false: skips the pass, assumes the scoped
    // creator's questions included. A 200 (not a parse 400) proves no LLM call
    // was made.
    let (status, putv) = put_parsed(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": CONTENT, "validate": false, "created_by": "test" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "a validate=false save makes no LLM call (the marker did not 400): {putv}");
    // The inclusion pass was skipped (validate off): the response carries no
    // claim — both counts are present on the wire and null (assume-all is an
    // assumption, not a finding).
    assert!(
        putv.get("included_questions").is_some_and(|v| v.is_null()),
        "the validate-off response carries included_questions = null: {putv}"
    );
    assert!(
        putv.get("total_questions").is_some_and(|v| v.is_null()),
        "the validate-off response carries total_questions = null: {putv}"
    );
    let v = get_background_value(&client, &base_url, KEY).await;
    assert_eq!(v["content"], json!(CONTENT), "the content is stored as-is: {v}");

    // The scoped creator's question is included (assume-all, scoped).
    let list = list_questions(&client, &base_url).await;
    assert!(row_flag(&list, &q_id), "validate=false assumes the scoped creator's question included: {list:?}");

    // Teardown is RAII.
}

/// (f) The scoped-write contract (plan 0122 pattern; 0128 follow-up D): a
///     save with `created_by` present rewrites ONLY that creator's question
///     flags. Two fresh rows — one stamped `'test'`, one stamped
///     `'test-other'` — both start `background_included = 0`; a scoped
///     `validate: false` save (assume-all) flips the `'test'` row to 1 AND
///     leaves the `'test-other'` row at 0. Pre-fix (the param unknown and
///     silently ignored by serde) the unscoped assume-all flipped BOTH — the
///     second assertion below is the one that failed, pinning the defect.
#[tokio::test]
async fn save_scoped_writes_only_the_scoped_creator() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-followup-f";
    const CONTENT: &str = "test0128-followup-f-content";

    // Arm the guards before any write: even a failed record/save assert leaves
    // no row behind.
    let mut q_guard = QuestionRowGuard::new();
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    // Two fresh rows, each stamped with its OWN creator; both start NOT included.
    let q_id = record_question(&client, &base_url, "test0128-followup-f-q1", "test0128-followup-f-a1").await;
    q_guard.track(&q_id);
    let q_other_id =
        record_question_as(&client, &base_url, "test0128-followup-f-q2", "test0128-followup-f-a2", "test-other").await;
    q_guard.track(&q_other_id);
    let list = list_questions(&client, &base_url).await;
    assert!(!row_flag(&list, &q_id), "the 'test' row starts not-included: {list:?}");
    assert!(!row_flag(&list, &q_other_id), "the 'test-other' row starts not-included: {list:?}");

    // A scoped assume-all save (validate off, created_by present): writes ONLY
    // the scoped creator's flags.
    let (status, putv) = put_parsed(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": CONTENT, "validate": false, "created_by": "test" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {putv}");
    // The inclusion pass was skipped (validate off): the response carries no
    // claim — both counts are present on the wire and null (assume-all is an
    // assumption, not a finding).
    assert!(
        putv.get("included_questions").is_some_and(|v| v.is_null()),
        "the validate-off response carries included_questions = null: {putv}"
    );
    assert!(
        putv.get("total_questions").is_some_and(|v| v.is_null()),
        "the validate-off response carries total_questions = null: {putv}"
    );

    // The scoped creator's row flipped to included ...
    let list = list_questions(&client, &base_url).await;
    assert!(row_flag(&list, &q_id), "the scoped save set the scoped creator's question included: {list:?}");
    // ... and the other creator's row is untouched (the pre-fix unscoped
    // assume-all would have flipped it).
    assert!(!row_flag(&list, &q_other_id), "the scoped save left the other creator's question NOT included: {list:?}");

    // Teardown is RAII: `_bg_guard` deletes the test-key row, `q_guard` deletes
    // both recorded rows — success or panic.
}
