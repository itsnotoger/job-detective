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
//! - **derive** (test 3): `POST /calibration/derive?key=` (mock) returns a
//!   non-empty `draft` and writes ONLY the pending draft to the keyed test
//!   row — `GET /user-background` (the `default` key) is byte-identical
//!   before and after (plan 0128 Inc 3, D4: derive never writes the saved
//!   content or the `default` row under a test key); the recorded answer
//!   survives the job delete (D4);
//! - **model_id contract** (test 4): a missing `model_id` 400s and names
//!   `model_id` on `derive` (checked before any lookup, so no job needs to
//!   exist). The `suggest` endpoint was retired by plan 0048 inc 2;
//! - **delete-one** (test 5): `DELETE /calibration/questions/:id` removes
//!   exactly that row — it disappears from the global list;
//! - **delete-all (scoped)** (test 6): `DELETE
//!   /calibration/questions?created_by=test` returns the deleted count
//!   (exactly the test's own `'test'` rows) and the rows are gone, while
//!   every pre-existing (user) row is untouched (plan 0122 Inc 2 — the
//!   whole-library wipe is eliminated);
//! - **delete 404** (test 7): `DELETE /calibration/questions/<id>` on a
//!   nonexistent id 404s and NAMES the id;
//! - **answer edit** (test 8): `PATCH /calibration/questions/:id` updates the
//!   `answer` only (the `question` is static) and does NOT add, remove, or
//!   rewrite ANY `conversation_messages` row (D12 — history is never
//!   rewritten, prompt-cache safety);
//! - **D5 happy path** (test 9): `POST /calibration/derive?key=` (mock)
//!   returns the constant fixed-trigger echo as `draft` — the response
//!   contract is pinned field-for-field at `{"draft", "model_id"}` (plan
//!   0128 Inc 3) — and writes ONLY the pending draft to the keyed test row;
//!   the `default` background is byte-identical before and after;
//! - **D6 background reaches the provider** (test 10): the approved user
//!   background reaches the provider's System message — the System message is
//!   NOT persisted to the DB (only the system prompt is un-stored), so the
//!   mock's `[MOCK_ECHO_SYSTEM]` seam (echoes the received System text back as
//!   the reply) is the only observable; the test READS the saved `default`
//!   background (read-only — never a sentinel PUT), chats with the trigger,
//!   and asserts the echoed System message ends with the saved background and
//!   carries the `User Background:` seam (D11, plan 0128: the label is
//!   user-owned in the template, so it REMAINS even when the saved background
//!   is empty — the accepted divergence).
//! - **D7 body background** (test 11, plan 0109 inc 5; D11, plan 0128
//!   re-pinned): `POST /calibration/derive` returns the constant
//!   fixed-trigger echo — the data now lives in the resolved System message
//!   (derive-prompt.txt `{{user_background}}` + `{{questions}}`), so the test
//!   asserts the body background and the recorded answer are NOT in the echo
//!   (the plain mock echo does not return the System message);
//! - **D7 background contract** (test 12, plan 0109 inc 5): a missing
//!   `background` 400s and NAMES `background` (checked before any lookup —
//!   like `model_id`);
//! - **D2 flag lifecycle** (test 13, plan 0116): the `background_included`
//!   flag over the record/derive loop, read through the public
//!   `GET /calibration/questions` — a recorded row starts
//!   `background_included: false`; a successful SCOPED `POST
//!   /calibration/derive` (`created_by: 'test'`) sets
//!   `background_included: true` on that creator's rows and leaves every
//!   pre-existing (user) row's flag UNCHANGED; a row recorded AFTER the
//!   derive starts `background_included: false` while the old rows stay `true`;
//! - **D3 default set** (test 14, plan 0116): `query_questions` with NO
//!   input returns exactly the `background_included: false` rows — in `created_at ASC,
//!   rowid ASC` order, capped at the limit of 10 with the `truncated` flag —
//!   the derive-flipped row is excluded; the result contract is
//!   `{"truncated": bool, "limit": 10, "questions": [{id, question}]}` and
//!   the terminal A echoes it verbatim;
//! - **D3 search_deep** (test 15): `search_deep: true` lifts the derived
//!   restriction (the flipped row comes back) — bare deep returns the whole
//!   library in order; deep + `query` exactly the question-text matches;
//! - **D3 query** (test 16): `query` is a CASE-INSENSITIVE substring over
//!   the QUESTION text only (a probe of the answer text matches nothing);
//! - **D3 truncation** (test 17): a match set larger than the limit returns
//!   the first 10 in order with `truncated: true`.
//! - **D4 draft lifecycle** (test 18, plan 0128 Inc 3): end-to-end via the
//!   public API on a dedicated test key — PUT content → derive `?key=`
//!   (200 `{draft, model_id}`) → GET shows the pending draft as nested
//!   `{text, model}` with the content UNCHANGED and the saved provenance
//!   (`derived_from_model` / `derived_at`) still null → resolve `?key=`
//!   (200 `{ok}`) → GET shows the draft GONE → resolve again (idempotent) →
//!   the production `default` row is byte-identical throughout;
//! - **D4 draft replacement** (test 19, plan 0128 Inc 3): a prior draft is
//!   cleared at derive start and replaced on success — derive with model A,
//!   then model B: the pending draft's `model` transitions A → B;
//! - **D5 resolve no-op** (test 20, plan 0128 Inc 3): resolving a key that
//!   was never created is a 200 no-op (missing row = nothing to clear); the
//!   row's GET keeps the "no row → empty" contract.
//!
//! Test hygiene (HARD): the library is GLOBAL (plan 0048 D1), so tests
//! cannot assert list length or emptiness — they locate their own rows by
//! the server-returned id. The job-delete cascade is gone, so each test that
//! records a row EXPLICITLY deletes it via the public DELETE endpoint so no
//! orphan row is left behind. Every row the suite writes is stamped
//! `created_by: 'test'` (plan 0122 Inc 2) — never write a row you cannot
//! scope to your own creator: the global mutators (the derive flag-set, the
//! scoped delete-all) are driven with the `created_by: 'test'` scope so they
//! read, flip, and delete ONLY the suite's own rows, and pre-existing (user)
//! rows are structurally unreachable by a scoped operation (`WHERE
//! created_by = ?` never matches a row the suite did not stamp). Tests are
//! READ-ONLY with respect to the production `user_background` row
//! (`key='default'`) — test 10 GETs the saved `default` background, and the
//! derive tests (plan 0128 Inc 3) write the pending draft to DEDICATED test
//! keys (`?key=test0128…` — the derive stores the draft on the keyed row,
//! D4) and delete those rows via the `BackgroundKeyGuard` RAII guard on drop
//! (success or panic), so the run leaves the `default` row byte-identical
//! and no test row behind. The plan 0116 D3 tests (14-17) drive the
//! `query_questions` tool end-to-end through the public run-stream endpoint
//! with the mock's `[MOCK_QUERY_QUESTIONS…]` markers (the `get_question`
//! module's tool-invocation precedent), pre-create their conversations via
//! direct SQL, and delete them (messages first) via an RAII guard on drop
//! (success or panic).
//!
//! Twenty `#[tokio::test]`s against a running backend (mock provider).
//!
//! Layout: `core` (the record/derive loop + the delete and answer-edit
//! endpoints), `derive_background` (the derive background contracts D5/D6/D7),
//! and `query_questions` (plan 0116: the `background_included` flag + the
//! `query_questions` tool). The shared helpers and RAII guards live here, in
//! the module.

mod core;
mod derive_background;
mod query_questions;
mod save_inclusion;

use crate::testkit::asserts;

// Re-exports so child modules' `use super::*` reliably sees these:
pub(crate) use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_db_pool, get_json_status, patch_json_status,
    post_json_status, post_run, put_json_status, Forest, ForestGrow, TreeSpec,
};
pub(crate) use reqwest::{Client, StatusCode};
pub(crate) use serde_json::{json, Value};

/// POST a JSON body and parse the response; returns (status, parsed).
async fn post_parsed(client: &Client, url: &str, body: &Value) -> (StatusCode, Value) {
    let (status, text) = post_json_status(client, url, body).await;
    let value: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("response body is valid JSON: {text}"));
    (status, value)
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

/// `GET /user-background` for the given key — the FULL response JSON value
/// (plan 0128 Inc 3: `{content, derived_from_model, derived_at,
/// draft}`) — for field-for-field pins and whole-value before/after
/// comparisons. Read-only: never called with a write.
async fn get_background_value(client: &Client, base_url: &str, key: &str) -> Value {
    let (status, text) = get_json_status(client, &format!("{base_url}/user-background?key={key}")).await;
    asserts::status(status, StatusCode::OK);
    serde_json::from_str(&text).unwrap_or_else(|_| panic!("response body is valid JSON: {text}"))
}

/// `GET /user-background` (the `default` key) — returns the raw content.
/// Read-only: never called with a write.
async fn get_default_background(client: &Client, base_url: &str) -> String {
    let (status, text) = get_json_status(client, &format!("{base_url}/user-background")).await;
    asserts::status(status, StatusCode::OK);
    let value: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("response body is valid JSON: {text}"));
    value["content"].as_str().expect("the background response carries a content string").to_string()
}

/// RAII cleanup for the `user_background` row a test creates under a
/// DEDICATED test key (plan 0128 Inc 3 — the derive writes the pending draft
/// to the keyed row, D4, and the test must never write the production
/// `key='default'` row): deletes that row on drop — success or panic — so
/// the run leaves no test row behind and the `default` row is byte-identical
/// after. Mirrors `ConvGuard`.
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
        // Block until the cleanup thread finishes.
        let _ = rx.recv();
    }
}

// ── plan 0116 D3: `query_questions` tool-invocation helpers ──────────────

/// Run a mock derive against the DEDICATED test `key` (plan 0128 Inc 3, D4 —
/// the derive writes the pending draft to the keyed row, so the test key
/// must never be `'default'`) and SCOPED to the suite's creator
/// (`created_by: 'test'` — plan 0122 Inc 2): the endpoint reads AND flips
/// ONLY `'test'` rows, so the user's rows are neither pulled into the prompt
/// nor flipped. The caller arms a `BackgroundKeyGuard` for the key (the
/// draft write creates/updates the row; the guard deletes it on drop).
/// Returns the draft — the mock echoes the fixed User trigger verbatim (D11:
/// the data lives in the resolved System message, which the plain echo does
/// not return).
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

/// The question ids of a `query_questions` result, after pinning the result
/// contract: exactly the keys `{truncated, limit, questions}`, `limit` 10,
/// the given `truncated` flag, and each question exactly `{id, question}`
/// (no answer, no staleness marker).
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
