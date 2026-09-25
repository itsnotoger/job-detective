//! `query_applications` native tool coverage, driven end to end through the
//! public API: a chat round with `query_applications` enabled whose first
//! user message carries the mock's `[MOCK_APP_QUERY:]` gate. The mock emits
//! the tool call (its `filters` are the gate's JSON payload, passed through
//! verbatim), the handler runs the production query, and we assert on the
//! persisted `tool_result` content through the GET boundary.
//!
//! Seeding is DIRECT (the testkit pool), not the public `POST /applications`
//! API, for two reasons:
//! - test 1 needs a controlled `apply_date`. The public create endpoint
//!   stamps `CURRENT_TIMESTAMP` on every row (`ApplicationInput` has no
//!   `apply_date` field), so a date-range filter could never exclude a row —
//!   the filter would be vacuous.
//! - test 2 needs more rows than the production cap (10) in one deterministic
//!   `ORDER BY id`; 11+ POSTs are impractically slow.
//!
//! Both seed under a fresh-UUID id/company marker and delete every row they
//! insert on the way out, so the run leaves no application rows behind.

use serde_json::{json, Value};

use crate::testkit::{get_db_pool, get_json_status, Forest, ForestGrow, Tree, TreeSpec};

/// Find the GET-boundary message object for a UUID, or panic.
fn message_with_id<'a>(messages: &'a [Value], id: &str) -> &'a Value {
    messages
        .iter()
        .find(|m| m["id"] == id)
        .unwrap_or_else(|| panic!("message {id} not in GET response"))
}

/// Resolve a label to its UUID through the tree's label map, or panic.
fn node_id<'a>(tree: &'a Tree, label: &str) -> &'a str {
    tree.ctx
        .label_to_id
        .get(label)
        .map(String::as_str)
        .unwrap_or_else(|| panic!("label {label} not registered in tree"))
}

/// Insert one application row with full control over the filtered columns
/// (`company`, `score`, `interview_invite`, `apply_date`) plus `id` and
/// `revision` (the marker stamps `read observed:<revision>`).
async fn seed_app(
    pool: &sqlx::SqlitePool,
    id: &str,
    company: &str,
    score: i64,
    interview_invite: bool,
    apply_date: &str,
    revision: i64,
) {
    sqlx::query!(
        r#"INSERT INTO applications (id, company, score, interview_invite, apply_date, revision)
           VALUES (?, ?, ?, ?, ?, ?)"#,
        id,
        company,
        score,
        interview_invite,
        apply_date,
        revision
    )
    .execute(pool)
    .await
    .expect("seed application row");
}

/// Delete a single application row by id (the fresh-UUID marker keeps the
/// delete precise — it cannot touch any other row). A failed cleanup surfaces.
async fn delete_app(pool: &sqlx::SqlitePool, id: &str) {
    sqlx::query!("DELETE FROM applications WHERE id = ?", id)
        .execute(pool)
        .await
        .expect("cleanup: failed to delete the seeded application row");
}

/// Split a `query_applications` tool_result content string into its marker
/// block (everything before the final newline) and the detail JSON object
/// (the last line — `{"truncated":…,"limit":…,"apps":[…]}`, single-line).
fn split_query_result(content: &str) -> (&str, Value) {
    let at = content
        .rfind('\n')
        .expect("content has a marker line above the detail object");
    let detail = &content[at + 1..];
    let detail_json: Value =
        serde_json::from_str(detail).expect("detail object is valid JSON");
    (&content[..at], detail_json)
}

/// 1. Filters + read-marker stamping: a single combined filter (case-
///    insensitive `company` LIKE, inclusive `score` range, exact `interview_
///    invite` boolean, inclusive `apply_date` range) returns EXACTLY the one
///    app that satisfies all five conditions, and the tool_result carries one
///    `@@jd-app … read observed:<rev>` marker for it (the row's own revision)
///    plus `truncated: false`. Each of the four other seeded rows is excluded
///    by exactly one filter, proving the AND-combination and each filter's
///    semantics individually.
#[tokio::test]
async fn app_query_filters_and_read_markers() {
    let pool = get_db_pool().await;
    let marker = format!("appq1-{}", uuid::Uuid::new_v4());

    // Five rows, distinct on every filtered property. Only `-a` satisfies all
    // five filters; each other row is excluded by exactly one condition:
    //   -a  acme  80  true   2026-05-10  -> MATCH (the expected result)
    //   -b  acme  85  true   2025-01-01  -> excluded: apply_date < from bound
    //   -c  acme  20  true   2026-05-10  -> excluded: score < score_min
    //   -d  globex 80  true  2026-05-10  -> excluded: company LIKE misses
    //   -e  acme  80  false  2026-05-10  -> excluded: interview_invite != true
    let a = format!("{marker}-a");
    let b = format!("{marker}-b");
    let c = format!("{marker}-c");
    let d = format!("{marker}-d");
    let e = format!("{marker}-e");
    seed_app(&pool, &a, "acme", 80, true, "2026-05-10 00:00:00", 1).await;
    seed_app(&pool, &b, "acme", 85, true, "2025-01-01 00:00:00", 2).await;
    seed_app(&pool, &c, "acme", 20, true, "2026-05-10 00:00:00", 3).await;
    seed_app(&pool, &d, "globex", 80, true, "2026-05-10 00:00:00", 4).await;
    seed_app(&pool, &e, "acme", 80, false, "2026-05-10 00:00:00", 5).await;

    let query = json!({
        "company": "ACME",
        "score_min": 75,
        "score_max": 90,
        "interview_invite": true,
        "apply_date_from": "2026-04-01",
        "apply_date_to": "2026-06-30"
    });
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("App Query Filters")
                .root_user(format!(
                    "Find the matching applications. [MOCK_APP_QUERY: {query}]"
                ))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_applications"]),
        )
        .await;
    let tree = forest.first_tree();

    // The tool turn is the 4-node chain U -> C -> R -> A.
    assert_eq!(tree.message_count(), 4, "the tool turn persists a 4-node chain");

    let conv_id = forest.first_conv_id();
    let (status, body_str) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id))
            .await;
    assert!(status.is_success(), "GET conversation returned {status}");
    let body: Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let tool_result_block = &message_with_id(messages, node_id(tree, "$root_tool_result_1"))["content"][0];
    assert_eq!(tool_result_block["type"], "tool_result");
    assert_eq!(tool_result_block["tool_use_id"], "mock_tu_1");
    assert_eq!(tool_result_block["is_error"], false);
    let content = tool_result_block["content"]
        .as_str()
        .expect("tool_result content is a string");

    let (marker_block, detail) = split_query_result(content);

    // Exactly one `read` marker, for the one matching row, stamping ITS
    // revision (not a constant — `-a` was seeded with revision 1).
    assert_eq!(
        marker_block,
        format!("@@jd-app {a} read observed:1"),
        "one marker line for the returned app, stamping its own revision"
    );

    // The detail object: exactly the matching app in raw JSON, not truncated.
    assert_eq!(detail["truncated"], json!(false), "one row is under the cap");
    assert_eq!(detail["limit"], json!(10), "the production cap is 10");
    let apps = detail["apps"].as_array().expect("apps is an array");
    assert_eq!(apps.len(), 1, "exactly one app satisfies all five filters");
    // The serialized Application carries no `apply_date` (the date filter acts
    // on the DB column only — the 22-column projection omits it). The date
    // range is proven by `-b` (differing only by date) being excluded above.
    assert_eq!(apps[0]["id"], json!(a));
    assert_eq!(apps[0]["company"], json!("acme"));
    assert_eq!(apps[0]["score"], json!(80));
    assert_eq!(apps[0]["interview_invite"], json!(true));
    assert_eq!(apps[0]["revision"], json!(1));

    // Cleanup: delete every seeded row (the fresh-UUID marker is unique to
    // this run, so the delete cannot touch any other row).
    for id in [&a, &b, &c, &d, &e] {
        delete_app(&pool, id).await;
    }
}

/// 2. Cap + truncation: seed 11 rows (one over the production cap of 10) that
///    all match the filter, in a deterministic `ORDER BY id`. The tool returns
///    EXACTLY the first 10 (in `id` order), flags `truncated: true`, and stamps
///    a `read` marker for EACH returned row only — the beyond-cap 11th row
///    gets no marker.
#[tokio::test]
async fn app_query_caps_at_limit_and_truncates() {
    let pool = get_db_pool().await;
    let marker = format!("appq2-{}", uuid::Uuid::new_v4());

    // 11 rows, all sharing `company = marker` so the `company` LIKE filter
    // matches every one. Ids are `{marker}-cap-000..010`: the shared prefix
    // plus a zero-padded suffix makes `ORDER BY id` exactly 000, 001, …, 010.
    let ids: Vec<String> = (0..11).map(|i| format!("{marker}-cap-{i:03}")).collect();
    for id in &ids {
        // The 2-column insert reuses a query shape already in the offline
        // cache (tests/query/mod.rs `query_row_cap`); revision defaults to 0,
        // so every marker reads `read observed:0`.
        sqlx::query!(
            "INSERT OR IGNORE INTO applications (id, company) VALUES (?, ?)",
            id, &marker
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
                    "List the applications. [MOCK_APP_QUERY: {{\"company\":\"{marker}\"}}]"
                ))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_applications"]),
        )
        .await;
    let tree = forest.first_tree();
    assert_eq!(tree.message_count(), 4, "the tool turn persists a 4-node chain");

    let conv_id = forest.first_conv_id();
    let (status, body_str) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id))
            .await;
    assert!(status.is_success(), "GET conversation returned {status}");
    let body: Value = serde_json::from_str(&body_str).expect("GET body is valid JSON");
    let messages = body["messages"].as_array().expect("messages is array");

    let tool_result_block = &message_with_id(messages, node_id(tree, "$root_tool_result_1"))["content"][0];
    let content = tool_result_block["content"]
        .as_str()
        .expect("tool_result content is a string");

    let (marker_block, detail) = split_query_result(content);

    // The detail object: exactly 10 apps (the cap), in `ORDER BY id`, and the
    // truncation flag is set (an 11th row exists).
    assert_eq!(detail["truncated"], json!(true), "truncated above the cap");
    assert_eq!(detail["limit"], json!(10), "the production cap is 10");
    let apps = detail["apps"].as_array().expect("apps is an array");
    assert_eq!(apps.len(), 10, "exactly 10 apps returned (the cap)");
    for i in 0..10 {
        assert_eq!(
            apps[i]["id"],
            json!(format!("{marker}-cap-{i:03}")),
            "returned row {i} is the {i}-th id in ORDER BY id"
        );
    }

    // Exactly 10 marker lines — one per RETURNED row, in order. The beyond-cap
    // row (cap-010) is truncated away and gets no marker.
    let marker_lines: Vec<&str> = marker_block.split('\n').collect();
    assert_eq!(
        marker_lines.len(),
        10,
        "one marker per returned row; the beyond-cap row is excluded"
    );
    for i in 0..10 {
        assert_eq!(
            marker_lines[i],
            format!("@@jd-app {marker}-cap-{i:03} read observed:0"),
            "marker {i} stamps the returned row in order"
        );
    }
    assert!(
        !marker_block.contains("cap-010"),
        "the beyond-cap row must get no read marker"
    );

    // Cleanup: delete every seeded row.
    for id in &ids {
        delete_app(&pool, id).await;
    }
}
