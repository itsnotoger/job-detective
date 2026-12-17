use std::str::FromStr;

use chrono::Utc;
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
    stage_screen: &str,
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

#[allow(clippy::too_many_arguments)]
async fn seed_app_full(
    pool: &sqlx::SqlitePool,
    id: &str,
    company_name: &str,
    job_title: &str,
    action_state: &str,
    verdict_score: f64,
    stage_screen: &str,
    date_last_activity: Option<&str>,
    revision: i64,
) {
    sqlx::query!(
        r#"INSERT INTO applications (id, company_name, job_title, action_state, verdict_score, stage_screen, date_last_activity, revision)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?)"#,
        id,
        company_name,
        job_title,
        action_state,
        verdict_score,
        stage_screen,
        date_last_activity,
        revision
    )
    .execute(pool)
    .await
    .expect("seed application row");
}

async fn seed_stale_set(pool: &sqlx::SqlitePool, marker: &str) -> Vec<String> {
    let today = Utc::now().format("%Y-%m-%d").to_string();
    let company = format!("{marker}-co");
    let ids: Vec<String> = (1..=4).map(|i| format!("{marker}-stale-{i}")).collect();
    seed_app_full(pool, &ids[0], &company, "role one", "our_turn", 5.0, "scheduled", Some("2020-01-01"), 1).await;
    seed_app_full(pool, &ids[1], &company, "role two", "our_turn", 5.0, "scheduled", Some(&today), 2).await;
    seed_app_full(pool, &ids[2], &company, "role three", "their_turn", 5.0, "scheduled", Some("2020-01-01"), 3).await;
    seed_app_full(pool, &ids[3], &company, "role four", "our_turn", 5.0, "scheduled", None, 4).await;
    ids
}

fn app_ids(detail: &Value) -> Vec<String> {
    detail["apps"]
        .as_array()
        .expect("detail carries an apps array")
        .iter()
        .map(|app| app["id"].as_str().expect("each row carries an id").to_string())
        .collect()
}

async fn run_query_tool_turn(scenario: &str, user_text: &str) -> Value {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new(scenario)
                .root_user(user_text.to_string())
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
    tool_result_block.clone()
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
    seed_app(&pool, &a, &format!("{marker}-acme"), 8.0, "scheduled", "2026-05-10 00:00:00", 1).await;
    seed_app(&pool, &b, &format!("{marker}-acme"), 8.5, "scheduled", "2025-01-01 00:00:00", 2).await;
    seed_app(&pool, &c, &format!("{marker}-acme"), 2.0, "scheduled", "2026-05-10 00:00:00", 3).await;
    seed_app(&pool, &d, &format!("{marker}-globex"), 8.0, "scheduled", "2026-05-10 00:00:00", 4).await;
    seed_app(&pool, &e, &format!("{marker}-acme"), 8.0, "not_applicable", "2026-05-10 00:00:00", 5).await;

    let query = json!({
        "company_name": format!("{marker}-ACME"),
        "score_min": 7.5,
        "score_max": 9.0,
        "stage_screen": "scheduled",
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
    assert_eq!(apps[0]["company_name"], json!(format!("{marker}-acme")));
    assert_eq!(apps[0]["verdict_score"], json!(8.0));
    assert_eq!(apps[0]["stage_screen"], json!("scheduled"));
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
    seed_app(&pool, &seeded_id, "acme", 8.0, "scheduled", "2026-05-10 00:00:00", 1).await;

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

#[tokio::test]
async fn app_query_or_within_field_multi_values() {
    let pool = get_db_pool().await;
    let marker = format!("appq4-{}", uuid::Uuid::new_v4());
    let _guard = AppSeedGuard::new(marker.clone());

    let acme = format!("{marker}-acme");
    let globex = format!("{marker}-globex");
    let initech = format!("{marker}-initech");
    seed_app(&pool, &acme, &format!("{marker}-acme"), 8.0, "scheduled", "2026-05-10 00:00:00", 1).await;
    seed_app(&pool, &globex, &format!("{marker}-globex"), 9.0, "passed", "2026-05-10 00:00:00", 2).await;
    seed_app(&pool, &initech, &format!("{marker}-initech"), 7.0, "scheduled", "2026-05-10 00:00:00", 3).await;

    let query = json!({"company_name": [format!("{marker}-acme"), format!("{marker}-globex")]});
    let block = run_query_tool_turn(
        "App Query Or Within Field Multi Values",
        &format!("Find the matching applications. {}", mock::app_query(&query.to_string())),
    )
    .await;
    assert_eq!(block["is_error"], json!(false), "the multi-value query must succeed: {block}");
    let content = block["content"].as_str().expect("tool_result content is a string");
    let (marker_block, detail) = split_query_result(content);

    assert_eq!(detail["truncated"], json!(false), "two rows are under the cap");
    let mut ids = app_ids(&detail);
    ids.sort();
    let mut expected = vec![acme.clone(), globex.clone()];
    expected.sort();
    assert_eq!(ids, expected, "OR within company_name returns exactly the acme+globex rows, never initech");

    let apps = detail["apps"].as_array().expect("apps is an array");
    assert_eq!(apps[0]["id"], json!(acme), "default id ordering puts acme first");
    assert_eq!(apps[0]["action_state"], json!("to_apply"));
    assert_eq!(apps[0]["verdict_score"], json!(8.0));
    assert!(apps[0].get("job_description_text").is_none(), "curated core excludes non-core columns: {}", apps[0]);
    assert!(apps[0].get("activity_log").is_none(), "curated core excludes non-core columns: {}", apps[0]);

    let marker_lines: Vec<&str> = marker_block.split('\n').collect();
    assert_eq!(marker_lines.len(), 2, "one read marker per returned row");
    assert_eq!(marker_lines[0], format!("@@jd-app {acme} read observed:1"));
    assert_eq!(marker_lines[1], format!("@@jd-app {globex} read observed:2"));
}

#[tokio::test]
async fn app_query_and_across_fields() {
    let pool = get_db_pool().await;
    let marker = format!("appq5-{}", uuid::Uuid::new_v4());
    let _guard = AppSeedGuard::new(marker.clone());

    let acme = format!("{marker}-acme");
    let globex = format!("{marker}-globex");
    let initech = format!("{marker}-initech");
    seed_app(&pool, &acme, &format!("{marker}-acme"), 8.0, "scheduled", "2026-05-10 00:00:00", 1).await;
    seed_app(&pool, &globex, &format!("{marker}-globex"), 9.0, "passed", "2026-05-10 00:00:00", 2).await;
    seed_app(&pool, &initech, &format!("{marker}-initech"), 7.0, "scheduled", "2026-05-10 00:00:00", 3).await;

    let query = json!({
        "company_name": [format!("{marker}-acme"), format!("{marker}-globex")],
        "stage_screen": ["passed"]
    });
    let block = run_query_tool_turn(
        "App Query And Across Fields",
        &format!("Find the matching applications. {}", mock::app_query(&query.to_string())),
    )
    .await;
    assert_eq!(block["is_error"], json!(false), "the composed query must succeed: {block}");
    let content = block["content"].as_str().expect("tool_result content is a string");
    let (_, detail) = split_query_result(content);

    assert_eq!(app_ids(&detail), vec![globex], "AND-across narrows the OR-within set to the single intersection row");
}

#[tokio::test]
async fn app_query_order_by_stored_column_desc() {
    let pool = get_db_pool().await;
    let marker = format!("appq6-{}", uuid::Uuid::new_v4());
    let _guard = AppSeedGuard::new(marker.clone());

    // Id order deliberately differs from score order so the ordering lever is observable.
    // Shared marker company_name scopes the query to these rows only (live DB has unrelated rows).
    let a = format!("{marker}-a");
    let b = format!("{marker}-b");
    let c = format!("{marker}-c");
    let d = format!("{marker}-d");
    seed_app(&pool, &a, &marker, 3.0, "scheduled", "2026-05-10 00:00:00", 1).await;
    seed_app(&pool, &b, &marker, 9.0, "scheduled", "2026-05-10 00:00:00", 2).await;
    seed_app(&pool, &c, &marker, 5.0, "scheduled", "2026-05-10 00:00:00", 3).await;
    seed_app(&pool, &d, &marker, 7.0, "scheduled", "2026-05-10 00:00:00", 4).await;

    let input = json!({
        "filters": {"company_name": marker.clone()},
        "order_by": {"column": "verdict_score", "direction": "desc"}
    });
    let block = run_query_tool_turn(
        "App Query Order By Stored Column Desc",
        &format!("Rank them. {}", mock::app_query_input(&input.to_string())),
    )
    .await;
    assert_eq!(block["is_error"], json!(false), "the ordered query must succeed: {block}");
    let content = block["content"].as_str().expect("tool_result content is a string");
    let (marker_block, detail) = split_query_result(content);

    assert_eq!(detail["truncated"], json!(false));
    assert_eq!(
        app_ids(&detail),
        vec![b.clone(), d.clone(), c.clone(), a.clone()],
        "descending verdict_score order: 9, 7, 5, 3"
    );

    let marker_lines: Vec<&str> = marker_block.split('\n').collect();
    assert_eq!(marker_lines.len(), 4, "one read marker per returned row, in the ordered sequence");
    assert_eq!(marker_lines[0], format!("@@jd-app {b} read observed:2"));
    assert_eq!(marker_lines[1], format!("@@jd-app {d} read observed:4"));
    assert_eq!(marker_lines[2], format!("@@jd-app {c} read observed:3"));
    assert_eq!(marker_lines[3], format!("@@jd-app {a} read observed:1"));
}

#[tokio::test]
async fn app_query_order_by_rejects_unknown_column() {
    let input = json!({"order_by": {"column": "listing_age"}});
    let block = run_query_tool_turn(
        "App Query Order By Rejects Unknown Column",
        &format!("Rank them. {}", mock::app_query_input(&input.to_string())),
    )
    .await;

    assert_eq!(block["is_error"], json!(true), "a computed/unknown order key must be rejected loudly");
    let content = block["content"].as_str().expect("tool_result content is a string");
    assert!(content.contains("listing_age"), "the rejection names the offending key: {content}");
    assert!(content.contains("not a stored applications column"), "{content}");
    assert!(content.contains("verdict_score"), "the rejection lists the allowed columns: {content}");
}

#[tokio::test]
async fn app_query_zero_filter_top_n_cap() {
    let pool = get_db_pool().await;
    let marker = format!("appq7-{}", uuid::Uuid::new_v4());
    let _guard = AppSeedGuard::new(marker.clone());

    let ids: Vec<String> = (0..12).map(|i| format!("{marker}-zero-{i:03}")).collect();
    for id in &ids {
        // Same SQL string as the existing cap test: each distinct sqlx::query! shape needs its own .sqlx entry.
        sqlx::query!(
            "INSERT OR IGNORE INTO applications (id, company_name, job_title, action_state, revision) VALUES (?, ?, 'seed role', 'to_apply', 0)",
            id,
            &marker
        )
            .execute(&pool)
            .await
            .expect("seed zero-filter row");
    }

    // Scope to the seeded marker company_name so live-DB rows cannot shift global ORDER BY id position.
    let block = run_query_tool_turn(
        "App Query Zero Filter Top N Cap",
        &format!("List everything. {}", mock::app_query(&format!("{{\"company_name\":\"{marker}\"}}"))),
    )
    .await;
    assert_eq!(block["is_error"], json!(false), "a zero-filter query must succeed: {block}");
    let content = block["content"].as_str().expect("tool_result content is a string");
    let (marker_block, detail) = split_query_result(content);

    assert_eq!(detail["truncated"], json!(true), "twelve rows exceed the cap");
    assert_eq!(detail["limit"], json!(10), "the production cap is 10");
    let returned = app_ids(&detail);
    assert_eq!(returned, ids[..10].to_vec(), "the first ten ids in ORDER BY id are returned");

    let marker_lines: Vec<&str> = marker_block.split('\n').collect();
    assert_eq!(marker_lines.len(), 10, "one marker per returned row; the beyond-cap rows get none");
    assert!(!marker_block.contains("zero-010"), "the beyond-cap row must get no read marker");
}

#[tokio::test]
async fn app_query_staleness_predicate_and_null_exclusion() {
    let pool = get_db_pool().await;
    let marker = format!("appq8-{}", uuid::Uuid::new_v4());
    let _guard = AppSeedGuard::new(marker.clone());
    let ids = seed_stale_set(&pool, &marker).await;

    let query = json!({"company_name": format!("{marker}-co"), "date_last_activity_older_than_days": 7});
    let block = run_query_tool_turn(
        "App Query Staleness Predicate And Null Exclusion",
        &format!("Find the stale ones. {}", mock::app_query(&query.to_string())),
    )
    .await;
    assert_eq!(block["is_error"], json!(false), "the staleness query must succeed: {block}");
    let content = block["content"].as_str().expect("tool_result content is a string");
    let (_, detail) = split_query_result(content);

    let returned = app_ids(&detail);
    assert_eq!(
        returned,
        vec![ids[0].clone(), ids[2].clone()],
        "only the old-activity rows match (id order: stale-1, stale-3)"
    );
    assert!(!returned.contains(&ids[1]), "today's activity is not older than 7 days");
    assert!(!returned.contains(&ids[3]), "NULL date_last_activity never matches the staleness predicate");
}

#[tokio::test]
async fn app_query_needs_input_composition() {
    let pool = get_db_pool().await;
    let marker = format!("appq9-{}", uuid::Uuid::new_v4());
    let _guard = AppSeedGuard::new(marker.clone());
    let ids = seed_stale_set(&pool, &marker).await;

    let query = json!({
        "company_name": format!("{marker}-co"),
        "action_state": ["our_turn"],
        "date_last_activity_older_than_days": 7
    });
    let block = run_query_tool_turn(
        "App Query Needs Input Composition",
        &format!("Who needs a nudge? {}", mock::app_query(&query.to_string())),
    )
    .await;
    assert_eq!(block["is_error"], json!(false), "the composed query must succeed: {block}");
    let content = block["content"].as_str().expect("tool_result content is a string");
    let (_, detail) = split_query_result(content);

    assert_eq!(app_ids(&detail), vec![ids[0].clone()], "only the stale our_turn row needs input");
}
