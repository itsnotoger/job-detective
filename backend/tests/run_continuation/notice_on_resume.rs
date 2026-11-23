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
//! These three tests pin that contract through the PUBLIC API (the
//! `continue` / `PUT /applications` wire + the tree oracle), using the
//! `[MOCK_STALE:<uuid>:<pauses>]` mock seam (a run whose first round reads an
//! application — writing a `@@jd-app <uuid> write observed:<rev>`
//! marker — then pauses `<pauses>` times on `ask_calibration`). Each test
//! seeds a childless U, starts the run via `continue` (form B), pauses at the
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
//! The run is driven through `continue` (not a clean chat): a childless U is
//! not reachable via a chat (a chat creates its U in the same request), so the
//! U is pre-seeded and `continue` (form B) starts the run off it; each form-A
//! resume then answers one pending `ask_calibration`. The run pauses at every
//! continuation point, and each resume point is a D10 re-evaluation — exactly
//! what makes a divergence DURING a pause observable (the staleness-on-resume
//! contract this module pins).
//!
//! Tree DSL (plan 0136 I2 B): the pre-seeded childless-U conv is adopted via
//! `pre_seeded_conv`; `continue_off_head` (form B) starts the run off the U
//! (the first round reads the application — the `@@jd-app` marker — then
//! pauses on the first `ask_calibration`); the divergence (tests a, b) is the
//! mid-run `bump_app` step (a single-field partial `PUT /applications/{id}`);
//! the two `continue_with` steps resume the SAME run — both target the
//! invariant run head `$continue_0_0` (the run's first member,
//! `run_id = r_{C0}`), NOT the pause leaf `$continue_0_2` (an internal member,
//! variant 0). The wire facts are asserted on the recorded op responses
//! (`continue_{k}` / `app_bump_0`); the persisted chain and the notice are
//! read from the tree oracle.

use std::str::FromStr;

use crate::testkit::{
    asserts, cleanup_library, get_db_pool, mock_stale_content, seed_app, seed_childless_u, seed_conversation, AppSeed,
    ContinueAnswer, Forest, ForestGrow, TreeSpec,
};

/// The tools the `[MOCK_STALE]` seam needs: `get_application` (the marker) and
/// `ask_calibration` (the continuation tool that pauses).
const STALE_TOOLS: [&str; 2] = ["get_application", "ask_calibration"];

/// `STALE_TOOLS` in the Tree DSL's offered-set form (the dense `Vec<String>`
/// every continue step sends as its `tools` payload).
fn stale_tools() -> Vec<String> {
    STALE_TOOLS.iter().map(ToString::to_string).collect()
}

/// A drop guard that deletes the application this test seeded when the test
/// ends, whether it succeeded or failed.
///
/// The suite runs against the production DB (`./data`), and a test that fails
/// after seeding the application (before it can clean up) would leave the
/// `applications` row behind. The guard deletes it directly from the database
/// at drop time — the same house pattern as `ConversationCleanup` in
/// `app_refetch/mod.rs` and `Forest::drop` in `testkit/forest.rs`.
///
/// `Drop` is synchronous, but the delete is async. A fresh runtime cannot be
/// `block_on`-ed on the test's own thread — the test already runs inside a
/// `#[tokio::test]` runtime, and starting a runtime from within one panics —
/// so the delete runs on a fresh `std::thread` (which has no active runtime)
/// and `Drop` waits for it, so the delete completes before the test is
/// considered done. A failure is reported to stderr but never panics: a
/// cleanup failure must not mask the test's own result.
///
/// The pool is built FRESH on the fresh runtime for the same family of reasons
/// the runtime is fresh: tokio I/O resources are bound to the runtime that
/// created them, so a pool from the test's runtime driven from the second
/// runtime would hang. A fresh pool builds its connections on the fresh
/// runtime, where they register with that runtime's I/O driver.
struct AppOrphanGuard {
    app_id: String,
}

impl AppOrphanGuard {
    fn new(app_id: String) -> Self {
        Self { app_id }
    }
}

impl Drop for AppOrphanGuard {
    fn drop(&mut self) {
        if self.app_id.is_empty() {
            return;
        }
        let app_id = std::mem::take(&mut self.app_id);
        let database_url = crate::testkit::load_db_url();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_time().build() {
                rt.block_on(async {
                    // Drop cannot panic (it may run mid-unwind), so a failed
                    // cleanup is surfaced, not swallowed: the raw sqlx error
                    // text goes to stderr, where the test output shows it.
                    let options = match sqlx::sqlite::SqliteConnectOptions::from_str(&database_url) {
                        Ok(options) => options.foreign_keys(true),
                        Err(err) => {
                            eprintln!("AppOrphanGuard::drop: invalid database URL: {err}");
                            return;
                        }
                    };
                    match sqlx::SqlitePool::connect_with(options).await {
                        Ok(pool) => {
                            if let Err(err) =
                                sqlx::query!("DELETE FROM applications WHERE id = ?", app_id).execute(&pool).await
                            {
                                eprintln!("AppOrphanGuard::drop: failed to delete application {app_id}: {err}");
                            }
                        }
                        Err(err) => {
                            eprintln!("AppOrphanGuard::drop: failed to connect for cleanup: {err}");
                        }
                    }
                });
            } else {
                eprintln!(
                    "AppOrphanGuard::drop: failed to build a tokio runtime — \
                     application not deleted: {app_id}"
                );
            }
            let _ = tx.send(());
        });
        // Block until the cleanup thread finishes.
        let _ = rx.recv();
    }
}

/// (a) A revision bumped during the pause is noticed at the resume point: the
/// D10 re-evaluation emits a synthetic notice node N (a run member, under the
/// resume's answer R), and the run completes.
#[tokio::test]
async fn resume_divergence_emits_notice_at_resume_point() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;
    let app_id = seed_app(&forest.client, &forest.base_url, AppSeed::new("Stale Co")).await;
    let _app_guard = AppOrphanGuard::new(app_id.clone());
    let content = mock_stale_content(&app_id);
    seed_childless_u(&pool, &conv_id, &content).await;

    // Continue #0 (form B start): the first round reads the application (the
    // `@@jd-app <app_id> write observed:1` marker), the second round pauses on
    // the first `ask_calibration` (mock_tu_1). The divergence — the revision
    // bump (1 -> 2) — happens DURING the pause, then the two form-A resumes
    // (answers "42" / "second") advance the SAME run to completion.
    let spec = TreeSpec::new("notice_a")
        .pre_seeded_conv(&conv_id)
        .continue_off_head(stale_tools())
        .bump_app(app_id.clone(), serde_json::json!({ "company": "Diverged Co" }))
        .continue_with(
            "$continue_0_0",
            ContinueAnswer { tool_use_id: "mock_tu_1".to_string(), content: "42".to_string() },
            stale_tools(),
        )
        .continue_with(
            "$continue_0_0",
            ContinueAnswer { tool_use_id: "mock_tu_2".to_string(), content: "second".to_string() },
            stale_tools(),
        );
    let forest = forest.grow(spec).await;
    let tree = forest.first_tree();

    // Continue #0 (form B start, the PAUSE): completed=false, final leaf the
    // pause C (a tool_use), and the minted run_id — `'r_' || the run head's id`
    // (the head is C0, `$continue_0_0`, the run's first member).
    let resp = forest.op_response("continue_0").expect("the form-B continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(false));
    asserts::field(resp, "/final_leaf/role", &serde_json::json!("tool_use"));
    let run_id = resp["run_id"].as_str().unwrap_or_else(|| panic!("the run_id is minted: {resp}")).to_string();
    assert_eq!(
        run_id,
        format!("r_{}", tree.sole_head_id("tool_use")),
        "the run_id is 'r_' || the run head's id (C0): {resp}"
    );

    // The divergence: the application's revision is bumped (1 -> 2) DURING the
    // pause — a real write ran (a 0-field update is a no-op and would not bump
    // the revision).
    let bump = forest.op_response("app_bump_0").expect("the mid-run bump op response is recorded");
    assert!(
        bump["fields_updated"].as_i64().unwrap_or(0) >= 1,
        "the update bumped the revision (fields_updated >= 1): {bump:?}"
    );

    // Continue #1 (form A resume, answer mock_tu_1="42"): the D10 re-evaluation
    // at the resume point notices the divergence, then the advance loop pauses
    // on the second `ask_calibration` (mock_tu_2) — still incomplete, same run.
    let resp = forest.op_response("continue_1").expect("the first form-A continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(false));
    asserts::field(resp, "/run_id", &serde_json::json!(run_id));

    // The notice fired at the resume point: exactly one synthetic node (N), a
    // run member (the run's run_id), hung under the resume's answer R (a
    // tool_result), naming the diverged application.
    let notice_id = tree.sole_id("synthetic");
    let notice = &tree.messages[&notice_id];
    assert_eq!(
        notice.run_id.as_deref(),
        Some(run_id.as_str()),
        "the notice is a run member (carries the run's run_id)"
    );
    let notice_parent =
        notice.parent_message_id.as_deref().expect("the notice has a parent (it hangs under the resume's answer R)");
    assert_eq!(
        tree.messages[notice_parent].role, "tool_result",
        "the notice hangs under the resume's answer R (a tool_result node)"
    );
    assert!(
        notice.content.contains(&format!("@@jd-app {app_id}")),
        "the notice names the diverged application: {}",
        notice.content
    );

    // Continue #2 (form A resume, answer mock_tu_2="second"): completes the run.
    let resp = forest.op_response("continue_2").expect("the second form-A continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(true));
    asserts::field(resp, "/run_id", &serde_json::json!(run_id));
    asserts::field(resp, "/final_leaf/role", &serde_json::json!("assistant"));

    // The persisted chain: U, C0 (get_app, the run head), R0 (the marker),
    // C1 (acal), R1 (the answer), N (the notice), C2 (acal), R2 (the answer),
    // A (the terminal).
    assert_eq!(tree.ids_by_role("user").len(), 1, "U");
    assert_eq!(tree.ids_by_role("tool_use").len(), 3, "C0, C1, C2");
    assert_eq!(tree.ids_by_role("tool_result").len(), 3, "R0, R1, R2");
    assert_eq!(tree.ids_by_role("assistant").len(), 1, "A");
    assert_eq!(tree.ids_by_role("synthetic").len(), 1, "exactly one notice (N)");

    // Cleanup: delete this test's own calibration_questions rows (recorded on
    // the two answered pauses).
    cleanup_library(&forest.client, &forest.base_url, "42", "second").await;
}

/// (b) An already-noticed revision is not re-emitted: the first resume notices
/// the divergence (exactly one notice), and a second resume against the SAME
/// revision is quiet (the notice's `notified:<rev>` stamp raised the per-uuid
/// notified maximum, so `db_rev > notified_rev` fails). Still exactly one notice
/// across both resumes — not two.
#[tokio::test]
async fn already_noticed_revision_is_not_re_emitted() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;
    let app_id = seed_app(&forest.client, &forest.base_url, AppSeed::new("Stale Co")).await;
    let _app_guard = AppOrphanGuard::new(app_id.clone());
    let content = mock_stale_content(&app_id);
    seed_childless_u(&pool, &conv_id, &content).await;

    // Continue #0 (form B start): pause on the first `ask_calibration`. The
    // divergence (bumped once, 1 -> 2) happens DURING the pause. Resume #1
    // (answer mock_tu_1="42b") and resume #2 (answer mock_tu_2="secondb")
    // advance the SAME run to completion.
    let spec = TreeSpec::new("notice_b")
        .pre_seeded_conv(&conv_id)
        .continue_off_head(stale_tools())
        .bump_app(app_id.clone(), serde_json::json!({ "company": "Diverged Co" }))
        .continue_with(
            "$continue_0_0",
            ContinueAnswer { tool_use_id: "mock_tu_1".to_string(), content: "42b".to_string() },
            stale_tools(),
        )
        .continue_with(
            "$continue_0_0",
            ContinueAnswer { tool_use_id: "mock_tu_2".to_string(), content: "secondb".to_string() },
            stale_tools(),
        );
    let forest = forest.grow(spec).await;
    let tree = forest.first_tree();

    // Continue #0 (form B start, the PAUSE): completed=false.
    let resp = forest.op_response("continue_0").expect("the form-B continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(false));

    // Resume #1 (answer mock_tu_1): the D10 re-evaluation notices the
    // divergence — EXACTLY one notice — and the run pauses on the second
    // `ask_calibration`. The relay is [R1 (the answer), N (the notice), C2
    // (the next pause)]: wire = DB at that point, so exactly one synthetic in
    // the relay is exactly one synthetic in the DB after resume #1.
    let resp = forest.op_response("continue_1").expect("the first form-A continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(false));
    let new = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    let synthetic = new.iter().filter(|m| m["role"].as_str() == Some("synthetic")).count();
    assert_eq!(synthetic, 1, "resume #1 noticed the divergence (exactly one notice): {resp}");

    // Resume #2 (answer mock_tu_2, against the SAME revision-2 divergence): the
    // D10 re-evaluation is QUIET — the first notice's `notified:2` raised the
    // per-uuid notified maximum, so `db_rev (2) > notified_rev (2)` fails. No
    // second notice. The run completes.
    let resp = forest.op_response("continue_2").expect("the second form-A continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(true));
    assert_eq!(
        tree.ids_by_role("synthetic").len(),
        1,
        "resume #2 did NOT re-emit the already-noticed revision (still exactly one notice, not two)"
    );

    // Cleanup: delete this test's own calibration_questions rows (recorded on
    // the two answered pauses).
    cleanup_library(&forest.client, &forest.base_url, "42b", "secondb").await;
}

/// (c) A revision that did not move is not noticed: the D10 re-evaluation is
/// quiet on every resume (the live revision is still 1, equal to the marker's
/// observed 1), so there are zero synthetic nodes across the run.
#[tokio::test]
async fn no_divergence_no_notice() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;
    let app_id = seed_app(&forest.client, &forest.base_url, AppSeed::new("Stale Co")).await;
    let _app_guard = AppOrphanGuard::new(app_id.clone());
    let content = mock_stale_content(&app_id);
    seed_childless_u(&pool, &conv_id, &content).await;

    // Continue #0 (form B start): pause on the first `ask_calibration`. The
    // application's revision is NOT bumped (no divergence — no mid-run
    // app-mutation step). Resume #1 (answer mock_tu_1="42c") and resume #2
    // (answer mock_tu_2="secondc") advance the SAME run to completion.
    let spec = TreeSpec::new("notice_c")
        .pre_seeded_conv(&conv_id)
        .continue_off_head(stale_tools())
        .continue_with(
            "$continue_0_0",
            ContinueAnswer { tool_use_id: "mock_tu_1".to_string(), content: "42c".to_string() },
            stale_tools(),
        )
        .continue_with(
            "$continue_0_0",
            ContinueAnswer { tool_use_id: "mock_tu_2".to_string(), content: "secondc".to_string() },
            stale_tools(),
        );
    let forest = forest.grow(spec).await;
    let tree = forest.first_tree();

    // Continue #0 (form B start, the PAUSE): completed=false.
    let resp = forest.op_response("continue_0").expect("the form-B continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(false));

    // Resume #1 (answer mock_tu_1): the D10 re-evaluation is QUIET (no
    // divergence — the revision is still 1, equal to the marker's observed
    // 1). The relay is [R1 (the answer), C2 (the next pause)] — no synthetic.
    // The run pauses on the second `ask_calibration`.
    let resp = forest.op_response("continue_1").expect("the first form-A continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(false));
    let new = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    let synthetic = new.iter().filter(|m| m["role"].as_str() == Some("synthetic")).count();
    assert_eq!(synthetic, 0, "no divergence -> no notice at resume #1: {resp}");

    // Resume #2 (answer mock_tu_2): completes. Still no notice.
    let resp = forest.op_response("continue_2").expect("the second form-A continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(true));
    assert_eq!(tree.ids_by_role("synthetic").len(), 0, "no divergence -> no notice across the run");

    // Cleanup: delete this test's own calibration_questions rows (recorded on
    // the two answered pauses).
    cleanup_library(&forest.client, &forest.base_url, "42c", "secondc").await;
}
