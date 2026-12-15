use std::str::FromStr;

use reqwest::StatusCode;
use serde_json::{json, Value};

use crate::testkit::{asserts, get_db_pool, get_json_status, mock, Forest, ForestGrow, Tree, TreeSpec};

/// tokio I/O resources are bound to the runtime that created them, so Drop
/// drives cleanup on a fresh thread with its own runtime and pool.
struct AppSeedGuard {
    prefix: String,
}

impl AppSeedGuard {
    fn new(prefix: String) -> Self {
        Self { prefix }
    }
}

impl Drop for AppSeedGuard {
    fn drop(&mut self) {
        let prefix = std::mem::take(&mut self.prefix);
        let pattern = format!("{prefix}%");
        let database_url = crate::testkit::load_db_url();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_time().build() {
                rt.block_on(async {
                    let options = match sqlx::sqlite::SqliteConnectOptions::from_str(&database_url) {
                        Ok(options) => options.foreign_keys(true),
                        Err(err) => {
                            eprintln!(
                                "AppSeedGuard::drop: invalid database \
                                     URL: {err}"
                            );
                            return;
                        }
                    };
                    match sqlx::SqlitePool::connect_with(options).await {
                        Ok(pool) => {
                            if let Err(err) =
                                sqlx::query!("DELETE FROM applications WHERE id LIKE ?", pattern).execute(&pool).await
                            {
                                eprintln!(
                                    "AppSeedGuard::drop: failed to delete \
                                     applications LIKE {pattern}: {err}"
                                );
                            }
                        }
                        Err(err) => {
                            eprintln!(
                                "AppSeedGuard::drop: failed to connect for \
                                 cleanup: {err}"
                            );
                        }
                    }
                });
            } else {
                eprintln!(
                    "AppSeedGuard::drop: failed to build a tokio runtime — \
                     applications not deleted: {pattern}"
                );
            }
            let _ = tx.send(());
        });
        let _ = rx.recv();
    }
}

fn message_with_id<'a>(messages: &'a [Value], id: &str) -> &'a Value {
    messages.iter().find(|m| m["id"] == id).unwrap_or_else(|| panic!("message {id} not in GET response"))
}

fn node_id<'a>(tree: &'a Tree, label: &str) -> &'a str {
    tree.ctx
        .label_to_id
        .get(label)
        .map(String::as_str)
        .unwrap_or_else(|| panic!("label {label} not registered in tree"))
}

async fn seed_app(
    pool: &sqlx::SqlitePool,
    id: &str,
    company_name: &str,
    verdict_score: f64,
    stage_screen: i64,
    date_applied: &str,
    revision: i64,
) {
    sqlx::query!(
        r#"INSERT INTO applications (id, company_name, job_title, action_state, verdict_score, stage_screen, date_applied, revision)
           VALUES (?, ?, 'seed role', 'to_apply', ?, ?, ?, ?)"#,
        id,
        company_name,
        verdict_score,
        stage_screen,
        date_applied,
        revision
    )
    .execute(pool)
    .await
    .expect("seed application row");
}

fn split_query_result(content: &str) -> (&str, Value) {
    let at = content.rfind('\n').expect("content has a marker line above the detail object");
    let detail = &content[at + 1..];
    let detail_json: Value = serde_json::from_str(detail).expect("detail object is valid JSON");
    (&content[..at], detail_json)
}

#[tokio::test]
async fn app_query_filters_and_read_markers() {
    let pool = get_db_pool().await;
    let marker = format!("appq1-{}", uuid::Uuid::new_v4());
    let _guard = AppSeedGuard::new(marker.clone());

    let a = format!("{marker}-a");
    let b = format!("{marker}-b");
    let c = format!("{marker}-c");
    let d = format!("{marker}-d");
    let e = format!("{marker}-e");
    seed_app(&pool, &a, "acme", 8.0, 1, "2026-05-10 00:00:00", 1).await;
    seed_app(&pool, &b, "acme", 8.5, 1, "2025-01-01 00:00:00", 2).await;
    seed_app(&pool, &c, "acme", 2.0, 1, "2026-05-10 00:00:00", 3).await;
    seed_app(&pool, &d, "globex", 8.0, 1, "2026-05-10 00:00:00", 4).await;
    seed_app(&pool, &e, "acme", 8.0, 0, "2026-05-10 00:00:00", 5).await;

    let query = json!({
        "company_name": "ACME",
        "score_min": 7.5,
        "score_max": 9.0,
        "stage_screen": 1,
        "date_applied_from": "2026-04-01",
        "date_applied_to": "2026-06-30"
    });
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("App Query Filters")
                .root_user(format!("Find the matching applications. {}", mock::app_query(&query.to_string())))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_applications"]),
        )
        .await;
    let tree = forest.first_tree();

    assert_eq!(tree.message_count(), 4, "the tool turn persists a 4-node chain");

    let conv_id = forest.first_conv_id();
    let (status, body_str) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    asserts::status(status, StatusCode::OK);
    let body: Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let tool_result_block = &message_with_id(messages, node_id(tree, "$root_tool_result_1"))["content"][0];
    assert_eq!(tool_result_block["type"], "tool_result");
    assert_eq!(tool_result_block["tool_use_id"], "mock_tu_1");
    assert_eq!(tool_result_block["is_error"], false);
    let content = tool_result_block["content"].as_str().expect("tool_result content is a string");

    let (marker_block, detail) = split_query_result(content);

    assert_eq!(
        marker_block,
        format!("@@jd-app {a} read observed:1"),
        "one marker line for the returned app, stamping its own revision"
    );

    assert_eq!(detail["truncated"], json!(false), "one row is under the cap");
    assert_eq!(detail["limit"], json!(10), "the production cap is 10");
    let apps = detail["apps"].as_array().expect("apps is an array");
    assert_eq!(apps.len(), 1, "exactly one app satisfies all five filters");
    assert_eq!(apps[0]["id"], json!(a));
    assert_eq!(apps[0]["company_name"], json!("acme"));
    assert_eq!(apps[0]["verdict_score"], json!(8.0));
    assert_eq!(apps[0]["stage_screen"], json!(1));
    assert_eq!(apps[0]["revision"], json!(1));
}

#[tokio::test]
async fn app_query_caps_at_limit_and_truncates() {
    let pool = get_db_pool().await;
    let marker = format!("appq2-{}", uuid::Uuid::new_v4());
    let _guard = AppSeedGuard::new(marker.clone());

    let ids: Vec<String> = (0..11).map(|i| format!("{marker}-cap-{i:03}")).collect();
    for id in &ids {
        // Same SQL string as query_row_cap (tests/query/mod.rs): each distinct sqlx::query! string needs its own .sqlx/ entry — reusing an existing shape avoids adding another.
        sqlx::query!(
            "INSERT OR IGNORE INTO applications (id, company_name, job_title, action_state, revision) VALUES (?, ?, 'seed role', 'to_apply', 0)",
            id,
            &marker
        )
            .execute(&pool)
            .await
            .expect("seed cap row");
    }

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("App Query Cap")
                .root_user(format!(
                    "List the applications. {}",
                    mock::app_query(&format!("{{\"company_name\":\"{marker}\"}}"))
                ))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_applications"]),
        )
        .await;
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 4, "the tool turn persists a 4-node chain");

    let conv_id = forest.first_conv_id();
    let (status, body_str) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    asserts::status(status, StatusCode::OK);
    let body: Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let tool_result_block = &message_with_id(messages, node_id(tree, "$root_tool_result_1"))["content"][0];
    let content = tool_result_block["content"].as_str().expect("tool_result content is a string");

    let (marker_block, detail) = split_query_result(content);

    assert_eq!(detail["truncated"], json!(true), "truncated above the cap");
    assert_eq!(detail["limit"], json!(10), "the production cap is 10");
    let apps = detail["apps"].as_array().expect("apps is an array");
    assert_eq!(apps.len(), 10, "exactly 10 apps returned (the cap)");
    for (i, app) in apps.iter().enumerate().take(10) {
        assert_eq!(
            app["id"],
            json!(format!("{marker}-cap-{i:03}")),
            "returned row {i} is the {i}-th id in ORDER BY id"
        );
    }

    let marker_lines: Vec<&str> = marker_block.split('\n').collect();
    assert_eq!(marker_lines.len(), 10, "one marker per returned row; the beyond-cap row is excluded");
    for (i, &line) in marker_lines.iter().enumerate().take(10) {
        assert_eq!(
            line,
            format!("@@jd-app {marker}-cap-{i:03} read observed:0"),
            "marker {i} stamps the returned row in order"
        );
    }
    assert!(!marker_block.contains("cap-010"), "the beyond-cap row must get no read marker");
}

#[derive(sqlx::FromRow)]
struct AppCount {
    count: i64,
}

#[tokio::test]
async fn app_query_guard_cleans_up_on_panic() {
    let pool = get_db_pool().await;
    let marker = format!("appq3-{}", uuid::Uuid::new_v4());

    let seeded_id = format!("{marker}-a");
    seed_app(&pool, &seeded_id, "acme", 8.0, 1, "2026-05-10 00:00:00", 1).await;

    let like = format!("{marker}%");
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _guard = AppSeedGuard::new(marker.clone());
        panic!("simulated assertion failure");
    }));
    assert!(res.is_err(), "the closure must have panicked");

    let row = sqlx::query_as!(AppCount, "SELECT COUNT(*) AS count FROM applications WHERE id LIKE ?", like)
        .fetch_one(&pool)
        .await
        .expect("count query");
    assert_eq!(row.count, 0, "the guard deleted the seeded row despite the panic");
}
