//! Plan 0099 inc 3 (part 2) — D10, the staleness notice on resume.
//!
//! The `continue` endpoint re-evaluates staleness at every resume point (D10):
//! it re-scans the visible path for `@@jd-app` markers, and if an application's
//! live revision has diverged past the last revision the model observed on the
//! path, it emits a synthetic notice node N at the resume leaf. N is a RUN
//! MEMBER (the run's `run_id`), hung under the resume leaf at variant 0, and
//! the advance loop's first node then hangs under N.
//!
//! The scan is idempotent per revision: the notice line stamps
//! `notified:<db_rev>`, raising the per-uuid notified maximum, so a subsequent
//! resume against the SAME revision is quiet (no second notice). A revision
//! that did not move (no divergence) is never noticed at all.
//!
//! These three tests pin that contract through the PUBLIC API (HTTP + the DB),
//! using the `[MOCK_STALE:<uuid>:<pauses>]` mock seam (a run whose first round
//! reads an application — writing a `@@jd-app <uuid> write observed:<rev>`
//! marker — then pauses `<pauses>` times on `ask_calibration`). Each test seeds a
//! childless U (form B), starts the run via `continue` (form B), pauses at the
//! first continuation point, applies the divergence (if any) DURING the pause,
//! then resumes to completion:
//!
//! - `resume_divergence_emits_notice_at_resume_point`: a revision bumped during
//!   the pause is noticed at the resume point (a synthetic notice node, a run
//!   member, under the resume's answer R); the run completes.
//! - `already_noticed_revision_is_not_re_emitted`: a second resume against the
//!   SAME revision is quiet — exactly ONE notice across both resumes.
//! - `no_divergence_no_notice`: a revision that did not move is not noticed —
//!   zero synthetic nodes across the run.
//!
//! The run is driven through `continue` (not a clean chat) because only the
//! `continue` endpoint can pause at a continuation point; a clean chat executes
//! every tool inline and never pauses, so a divergence-during-pause could not
//! be set up.

use reqwest::Client;
use sqlx::sqlite::SqlitePool;

use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_db_pool, get_parsed, post_continue, post_json_status,
    put_json_status,
};

use super::{count_nodes, pre_create_conversation};

/// The tools the `[MOCK_STALE]` seam needs: `get_application` (the marker) and
/// `ask_calibration` (the continuation tool that pauses).
const STALE_TOOLS: [&str; 2] = ["get_application", "ask_calibration"];

/// The `[MOCK_STALE]` seam's pause questions (pauses=2 in every test here).
/// Each recording test uses DISTINCT answers, so the (question, answer) row
/// lookup stays unambiguous across concurrent tests against the shared global
/// library.
const STALE_Q_1_2: &str = "mock stale continuation question (pause 1/2)";
const STALE_Q_2_2: &str = "mock stale continuation question (pause 2/2)";

/// `GET /calibration/questions` — the full global list (may carry pre-existing
/// rows; callers locate their own rows by (question, answer)).
async fn list_library(client: &Client, base_url: &str) -> serde_json::Value {
    let (status, value) = get_parsed(client, &format!("{base_url}/calibration/questions")).await;
    assert_eq!(status.as_u16(), 200, "GET /calibration/questions: {status}");
    value
}

/// All library rows whose question AND answer match exactly (concurrency-safe:
/// the mock question text is seam-local, and the per-test answers
/// disambiguate the tests from each other).
fn matching_rows(list: &serde_json::Value, question: &str, answer: &str) -> Vec<serde_json::Value> {
    list.as_array()
        .expect("the library list is an array")
        .iter()
        .filter(|row| row["question"] == question && row["answer"] == answer)
        .cloned()
        .collect()
}

/// Delete one library row via the public DELETE endpoint.
async fn delete_row(client: &Client, base_url: &str, row_id: &str) {
    let (status, text) =
        delete_json_status(client, &format!("{base_url}/calibration/questions/{row_id}"), &serde_json::json!({})).await;
    assert_eq!(status.as_u16(), 200, "the library row is deleted: {status}, {text}");
}

/// Delete this test's own two calibration_questions rows (the answered pauses).
/// The library is global and the tests run concurrently, so each test cleans up
/// after itself by its DISTINCT (question, answer) pairs.
async fn cleanup_library(client: &Client, base_url: &str, answer_1: &str, answer_2: &str) {
    let list = list_library(client, base_url).await;
    for (question, answer) in [(STALE_Q_1_2, answer_1), (STALE_Q_2_2, answer_2)] {
        let rows = matching_rows(&list, question, answer);
        assert_eq!(rows.len(), 1, "exactly one library row for ({question}, {answer}): {rows:?}");
        let row_id = rows[0]["id"].as_str().expect("the library row carries an id").to_string();
        delete_row(client, base_url, &row_id).await;
    }
}

/// The dense bvcv map for a single-run chain whose head hangs off the (sole) U
/// at variant 1: `{ U_id: 1 }`. A childless U (form B, 0 children) is not a
/// bvcv key, so the form B request uses `{}` instead.
fn bvcv_map(u_id: &str) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    m.insert(u_id.to_string(), serde_json::json!(1));
    serde_json::Value::Object(m)
}

/// Create a real application via the public API (`POST /applications`), seeded
/// to revision 1, and return its id.
async fn create_app(client: &Client, base_url: &str) -> String {
    let (status, text) =
        post_json_status(client, &format!("{base_url}/applications"), &serde_json::json!({ "company": "Stale Co" }))
            .await;
    let resp: serde_json::Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("the create response is valid JSON ({e}): {text}"));
    assert_eq!(status.as_u16(), 200, "the application was created: {status}, {text}");
    resp["id"].as_str().unwrap_or_else(|| panic!("the response carries the application id: {text}")).to_string()
}

/// Bump the application's revision by one (`PUT /applications/:id`), asserting a
/// real write ran (fields_updated >= 1). A 0-field update is a no-op (no bump).
async fn bump_app_revision(client: &Client, base_url: &str, app_id: &str) {
    let (status, text) = put_json_status(
        client,
        &format!("{base_url}/applications/{app_id}"),
        &serde_json::json!({ "company": "Diverged Co" }),
    )
    .await;
    let resp: serde_json::Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("the update response is valid JSON ({e}): {text}"));
    assert_eq!(status.as_u16(), 200, "the application was updated: {status}, {text}");
    assert!(
        resp["fields_updated"].as_i64().unwrap_or(0) >= 1,
        "the update bumped the revision (fields_updated >= 1): {text}"
    );
}

/// Seed a childless U (form B's first resumable row) whose content is the
/// encoded single text block `[MOCK_STALE:<app_id>:<pauses>]`, and return its id.
/// The mock's first round then reads the application (the marker) and pauses on
/// `ask_calibration`. Mirrors the childless-U seed in continue_endpoint.rs.
async fn seed_childless_u(pool: &SqlitePool, conv_id: &str, app_id: &str, pauses: usize) -> String {
    let u_id = uuid::Uuid::new_v4().to_string();
    let content = format!(r#"[{{"type":"text","text":"[MOCK_STALE:{app_id}:{pauses}]"}}]"#);
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason) VALUES (?, ?, 'user', ?, 'text', NULL, 0, NULL, 1, NULL)",
        &u_id,
        &conv_id,
        &content
    )
    .execute(pool)
    .await
    .expect("seed the childless U");
    u_id
}

/// The run's head id: the (sole) `tool_use` node at variant 1. Every run-internal
/// node is variant 0, so variant 1 uniquely identifies the head C0.
async fn get_head_id(pool: &SqlitePool, conv_id: &str) -> String {
    sqlx::query_scalar!(
        "SELECT id FROM conversation_messages WHERE conversation_id = ? AND role = 'tool_use' AND variant = 1",
        conv_id
    )
    .fetch_one(pool)
    .await
    .expect("the run's head (the tool_use variant-1 node) exists")
}

/// The (sole) synthetic notice node of a conversation: its parent id, run_id, and
/// content. Fails loudly if there is not exactly one.
async fn get_notice(pool: &SqlitePool, conv_id: &str) -> (Option<String>, Option<String>, String) {
    let rows = sqlx::query!(
        "SELECT parent_message_id, run_id, content FROM conversation_messages WHERE conversation_id = ? AND role = 'synthetic'",
        conv_id
    )
    .fetch_all(pool)
    .await
    .expect("query the synthetic notice");
    assert_eq!(rows.len(), 1, "exactly one synthetic notice node");
    let row = rows.into_iter().next().expect("one notice row");
    (row.parent_message_id, row.run_id, row.content)
}

/// Assert the notice's parent node is a `tool_result` R — the D10 position (the
/// notice hangs under the resume leaf, the resume's answer R).
async fn assert_notice_parent_is_tool_result(pool: &SqlitePool, parent_id: Option<&str>) {
    let parent_id = parent_id.expect("the notice has a parent (it hangs under the resume leaf)");
    let role: String = sqlx::query_scalar!("SELECT role FROM conversation_messages WHERE id = ?", parent_id)
        .fetch_one(pool)
        .await
        .expect("the notice's parent node exists");
    assert_eq!(role, "tool_result", "the notice hangs under the resume's answer R (a tool_result node)");
}

/// A form-B continue body (childless U start): no `run_id`, no `answer`, empty
/// bvcv.
fn form_b_body() -> serde_json::Value {
    serde_json::json!({
        "tools": STALE_TOOLS,
        "branch_viewed_child_variant": {}
    })
}

/// A form-A continue body (resume): the run's `run_id`, the continuation answer
/// (the resume leaf's next step), and the bvcv `{ U_id: 1 }`.
fn form_a_body(run_id: &str, u_id: &str, tool_use_id: &str, content: &str) -> serde_json::Value {
    serde_json::json!({
        "run_id": run_id,
        "tools": STALE_TOOLS,
        "answers": [{ "tool_use_id": tool_use_id, "content": content }],
        "branch_viewed_child_variant": bvcv_map(u_id)
    })
}

/// (a) A revision bumped during the pause is noticed at the resume point: the
/// D10 re-evaluation emits a synthetic notice node N (a run member, under the
/// resume's answer R), and the run completes.
#[tokio::test]
async fn resume_divergence_emits_notice_at_resume_point() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);
    let app_id = create_app(&client, &base_url).await;
    let u_id = seed_childless_u(&pool, &conv_id, &app_id, 2).await;

    let cont_url = format!("{base_url}/conversations/{conv_id}/continue");

    // Continue #1 (form B start): the first round reads the application (the
    // `@@jd-app <app_id> write observed:1` marker), the second round pauses on
    // the first `ask_calibration` (mock_tu_1).
    let resp1 = post_continue::<serde_json::Value>(&client, &cont_url, &form_b_body()).await;
    assert_eq!(resp1["completed"], false, "continue #1 pauses at the first continuation point: {resp1}");
    assert_eq!(resp1["final_leaf"]["role"], "tool_use", "the first pause is a continuation C: {resp1}");
    let run_id = resp1["run_id"].as_str().unwrap_or_else(|| panic!("the run_id is minted: {resp1}")).to_string();
    let head_id = get_head_id(&pool, &conv_id).await;
    assert_eq!(run_id, format!("r_{head_id}"), "the run_id is 'r_' || the head id: {resp1}");

    // The divergence: the application's revision is bumped (1 -> 2) DURING the pause.
    bump_app_revision(&client, &base_url, &app_id).await;

    // Continue #2 (form A resume, answer mock_tu_1): the D10 re-evaluation at the
    // resume point notices the divergence (a synthetic notice node under the
    // resume's answer R), then the advance loop pauses on the second
    // `ask_calibration` (mock_tu_2).
    let resp2 =
        post_continue::<serde_json::Value>(&client, &cont_url, &form_a_body(&run_id, &u_id, "mock_tu_1", "42")).await;
    assert_eq!(resp2["completed"], false, "continue #2 pauses at the second continuation point: {resp2}");
    assert_eq!(resp2["run_id"], run_id, "the run_id is unchanged (the same run advanced): {resp2}");

    // The notice fired at the resume point: exactly one synthetic node, a run
    // member (the run's run_id), hung under the resume's answer R, naming the
    // diverged application.
    let (notice_parent, notice_run_id, notice_content) = get_notice(&pool, &conv_id).await;
    assert_eq!(
        notice_run_id.as_deref(),
        Some(run_id.as_str()),
        "the notice is a run member (carries the run's run_id)"
    );
    assert_notice_parent_is_tool_result(&pool, notice_parent.as_deref()).await;
    assert!(
        notice_content.contains(&format!("@@jd-app {app_id}")),
        "the notice names the diverged application: {notice_content}"
    );

    // Continue #3 (form A resume, answer mock_tu_2): completes the run.
    let resp3 =
        post_continue::<serde_json::Value>(&client, &cont_url, &form_a_body(&run_id, &u_id, "mock_tu_2", "second"))
            .await;
    assert_eq!(resp3["completed"], true, "continue #3 completes the run: {resp3}");
    assert_eq!(resp3["run_id"], run_id, "the run_id is unchanged: {resp3}");
    assert_eq!(resp3["final_leaf"]["role"], "assistant", "the run ends at a terminal A: {resp3}");

    // The persisted chain: U, C0 (get_app), R0 (marker), C1 (acal), R1 (answer),
    // N (notice), C2 (acal), R2 (answer), A (terminal).
    assert_eq!(count_nodes(&pool, &conv_id, "user", "text").await, 1, "U");
    assert_eq!(count_nodes(&pool, &conv_id, "tool_use", "tool_use").await, 3, "C0, C1, C2");
    assert_eq!(count_nodes(&pool, &conv_id, "tool_result", "tool_result").await, 3, "R0, R1, R2");
    assert_eq!(count_nodes(&pool, &conv_id, "assistant", "text").await, 1, "A");
    assert_eq!(count_nodes(&pool, &conv_id, "synthetic", "text").await, 1, "exactly one notice (N)");

    // Cleanup: delete this test's own calibration_questions rows (recorded on
    // the two answered pauses).
    cleanup_library(&client, &base_url, "42", "second").await;
}

/// (b) An already-noticed revision is not re-emitted: the first resume notices
/// the divergence (exactly one notice), and a second resume against the SAME
/// revision is quiet (the notice's `notified:<rev>` stamp raised the per-uuid
/// notified maximum, so `db_rev > notified_rev` fails). Still exactly one notice
/// across both resumes — not two.
#[tokio::test]
async fn already_noticed_revision_is_not_re_emitted() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);
    let app_id = create_app(&client, &base_url).await;
    let u_id = seed_childless_u(&pool, &conv_id, &app_id, 2).await;

    let cont_url = format!("{base_url}/conversations/{conv_id}/continue");

    // Continue #1 (form B start): pause on the first `ask_calibration`.
    let resp1 = post_continue::<serde_json::Value>(&client, &cont_url, &form_b_body()).await;
    assert_eq!(resp1["completed"], false, "continue #1 pauses: {resp1}");
    let run_id = resp1["run_id"].as_str().unwrap_or_else(|| panic!("the run_id is minted: {resp1}")).to_string();

    // The divergence (bumped once, 1 -> 2) happens DURING the pause.
    bump_app_revision(&client, &base_url, &app_id).await;

    // Continue #2 (resume #1, answer mock_tu_1): the D10 re-evaluation notices
    // the divergence (exactly one notice). The run pauses on the second
    // `ask_calibration`.
    let resp2 =
        post_continue::<serde_json::Value>(&client, &cont_url, &form_a_body(&run_id, &u_id, "mock_tu_1", "42b")).await;
    assert_eq!(resp2["completed"], false, "continue #2 pauses: {resp2}");
    assert_eq!(
        count_nodes(&pool, &conv_id, "synthetic", "text").await,
        1,
        "resume #1 noticed the divergence (exactly one notice)"
    );

    // Continue #3 (resume #2, answer mock_tu_2, against the SAME revision-2
    // divergence): the D10 re-evaluation is QUIET — the first notice's
    // `notified:2` raised the per-uuid notified maximum, so `db_rev (2) >
    // notified_rev (2)` fails. No second notice. The run completes.
    let resp3 =
        post_continue::<serde_json::Value>(&client, &cont_url, &form_a_body(&run_id, &u_id, "mock_tu_2", "secondb"))
            .await;
    assert_eq!(resp3["completed"], true, "continue #3 completes: {resp3}");
    assert_eq!(
        count_nodes(&pool, &conv_id, "synthetic", "text").await,
        1,
        "resume #2 did NOT re-emit the already-noticed revision (still exactly one notice, not two)"
    );

    // Cleanup: delete this test's own calibration_questions rows (recorded on
    // the two answered pauses).
    cleanup_library(&client, &base_url, "42b", "secondb").await;
}

/// (c) A revision that did not move is not noticed: the D10 re-evaluation is
/// quiet on every resume (the live revision is still 1, equal to the marker's
/// observed 1), so there are zero synthetic nodes across the run.
#[tokio::test]
async fn no_divergence_no_notice() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);
    let app_id = create_app(&client, &base_url).await;
    let u_id = seed_childless_u(&pool, &conv_id, &app_id, 2).await;

    let cont_url = format!("{base_url}/conversations/{conv_id}/continue");

    // Continue #1 (form B start): pause on the first `ask_calibration`. The
    // application's revision is NOT bumped (no divergence).
    let resp1 = post_continue::<serde_json::Value>(&client, &cont_url, &form_b_body()).await;
    assert_eq!(resp1["completed"], false, "continue #1 pauses: {resp1}");
    let run_id = resp1["run_id"].as_str().unwrap_or_else(|| panic!("the run_id is minted: {resp1}")).to_string();

    // Continue #2 (resume, answer mock_tu_1): the D10 re-evaluation is QUIET (no
    // divergence — the revision is still 1, equal to the marker's observed 1).
    // Pauses on the second `ask_calibration`.
    let resp2 =
        post_continue::<serde_json::Value>(&client, &cont_url, &form_a_body(&run_id, &u_id, "mock_tu_1", "42c")).await;
    assert_eq!(resp2["completed"], false, "continue #2 pauses: {resp2}");
    assert_eq!(count_nodes(&pool, &conv_id, "synthetic", "text").await, 0, "no divergence -> no notice at resume #1");

    // Continue #3 (resume, answer mock_tu_2): completes. Still no notice.
    let resp3 =
        post_continue::<serde_json::Value>(&client, &cont_url, &form_a_body(&run_id, &u_id, "mock_tu_2", "secondc"))
            .await;
    assert_eq!(resp3["completed"], true, "continue #3 completes: {resp3}");
    assert_eq!(count_nodes(&pool, &conv_id, "synthetic", "text").await, 0, "no divergence -> no notice across the run");

    // Cleanup: delete this test's own calibration_questions rows (recorded on
    // the two answered pauses).
    cleanup_library(&client, &base_url, "42c", "secondc").await;
}
