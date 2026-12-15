use std::str::FromStr;

use crate::testkit::{
    asserts, cleanup_library, get_db_pool, mock_stale_content, seed_app, seed_childless_u, seed_conversation, AppSeed,
    ContinueAnswer, Forest, ForestGrow, TreeSpec,
};

const STALE_TOOLS: [&str; 2] = ["get_application", "ask_calibration"];

fn stale_tools() -> Vec<String> {
    STALE_TOOLS.iter().map(ToString::to_string).collect()
}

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
        let _ = rx.recv();
    }
}

#[tokio::test]
async fn resume_divergence_emits_notice_at_resume_point() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;
    let app_id = seed_app(&forest.client, &forest.base_url, AppSeed::new("Stale Co")).await;
    let _app_guard = AppOrphanGuard::new(app_id.clone());
    let content = mock_stale_content(&app_id);
    seed_childless_u(&pool, &conv_id, &content).await;

    let spec = TreeSpec::new("notice_a")
        .pre_seeded_conv(&conv_id)
        .continue_off_head(stale_tools())
        .bump_app(app_id.clone(), serde_json::json!({ "company_name": "Diverged Co" }))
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

    let resp = forest.op_response("continue_0").expect("the form-B continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(false));
    asserts::field(resp, "/final_leaf/role", &serde_json::json!("tool_use"));
    let run_id = resp["run_id"].as_str().unwrap_or_else(|| panic!("the run_id is minted: {resp}")).to_string();
    assert_eq!(
        run_id,
        format!("r_{}", tree.sole_head_id("tool_use")),
        "the run_id is 'r_' || the run head's id (C0): {resp}"
    );

    let bump = forest.op_response("app_bump_0").expect("the mid-run bump op response is recorded");
    assert!(
        bump["fields_updated"].as_i64().unwrap_or(0) >= 1,
        "the update bumped the revision (fields_updated >= 1): {bump:?}"
    );

    let resp = forest.op_response("continue_1").expect("the first form-A continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(false));
    asserts::field(resp, "/run_id", &serde_json::json!(run_id));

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

    let resp = forest.op_response("continue_2").expect("the second form-A continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(true));
    asserts::field(resp, "/run_id", &serde_json::json!(run_id));
    asserts::field(resp, "/final_leaf/role", &serde_json::json!("assistant"));

    assert_eq!(tree.ids_by_role("user").len(), 1, "U");
    assert_eq!(tree.ids_by_role("tool_use").len(), 3, "C0, C1, C2");
    assert_eq!(tree.ids_by_role("tool_result").len(), 3, "R0, R1, R2");
    assert_eq!(tree.ids_by_role("assistant").len(), 1, "A");
    assert_eq!(tree.ids_by_role("synthetic").len(), 1, "exactly one notice (N)");

    cleanup_library(&forest.client, &forest.base_url, "42", "second").await;
}

#[tokio::test]
async fn already_noticed_revision_is_not_re_emitted() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;
    let app_id = seed_app(&forest.client, &forest.base_url, AppSeed::new("Stale Co")).await;
    let _app_guard = AppOrphanGuard::new(app_id.clone());
    let content = mock_stale_content(&app_id);
    seed_childless_u(&pool, &conv_id, &content).await;

    let spec = TreeSpec::new("notice_b")
        .pre_seeded_conv(&conv_id)
        .continue_off_head(stale_tools())
        .bump_app(app_id.clone(), serde_json::json!({ "company_name": "Diverged Co" }))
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

    let resp = forest.op_response("continue_0").expect("the form-B continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(false));

    let resp = forest.op_response("continue_1").expect("the first form-A continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(false));
    let new = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    let synthetic = new.iter().filter(|m| m["role"].as_str() == Some("synthetic")).count();
    assert_eq!(synthetic, 1, "resume #1 noticed the divergence (exactly one notice): {resp}");

    let resp = forest.op_response("continue_2").expect("the second form-A continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(true));
    assert_eq!(
        tree.ids_by_role("synthetic").len(),
        1,
        "resume #2 did NOT re-emit the already-noticed revision (still exactly one notice, not two)"
    );

    cleanup_library(&forest.client, &forest.base_url, "42b", "secondb").await;
}

#[tokio::test]
async fn no_divergence_no_notice() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;
    let app_id = seed_app(&forest.client, &forest.base_url, AppSeed::new("Stale Co")).await;
    let _app_guard = AppOrphanGuard::new(app_id.clone());
    let content = mock_stale_content(&app_id);
    seed_childless_u(&pool, &conv_id, &content).await;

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

    let resp = forest.op_response("continue_0").expect("the form-B continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(false));

    let resp = forest.op_response("continue_1").expect("the first form-A continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(false));
    let new = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    let synthetic = new.iter().filter(|m| m["role"].as_str() == Some("synthetic")).count();
    assert_eq!(synthetic, 0, "no divergence -> no notice at resume #1: {resp}");

    let resp = forest.op_response("continue_2").expect("the second form-A continue op response is recorded");
    asserts::field(resp, "/completed", &serde_json::json!(true));
    assert_eq!(tree.ids_by_role("synthetic").len(), 0, "no divergence -> no notice across the run");

    cleanup_library(&forest.client, &forest.base_url, "42c", "secondc").await;
}
