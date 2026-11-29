use reqwest::StatusCode;
use serde_json::json;

use crate::testkit::{asserts, get_db_pool, seed_content_blocks, validate, Forest, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_validate_misplaced_notice_collapses_duplicates() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate misplaced notice (collapsing)")
                .root_user("What is the plan for this project?")
                .root_assy("Here is the plan: scope, data source, scraper."),
        )
        .await;

    let tree = forest.first_tree();
    let conv_id = forest.first_conv_id();
    let assistant_id = tree.ctx.require_id("$root_assistant");

    let pool = get_db_pool().await;
    let notice_ids = [
        "00000000-0000-4000-8000-000000000001",
        "00000000-0000-4000-8000-000000000002",
        "00000000-0000-4000-8000-000000000003",
    ];
    for (variant, notice_id) in notice_ids.iter().enumerate() {
        let variant = variant as i64;
        sqlx::query!(
            "INSERT INTO conversation_messages (id, conversation_id, role, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason) VALUES (?, ?, 'synthetic', ?, ?, NULL, 0, NULL)",
            notice_id,
            conv_id,
            assistant_id,
            variant,
        )
        .execute(&pool)
        .await
        .expect("direct-DB fixture INSERT (legacy synthetic-under-assistant) must succeed");
        seed_content_blocks(
            &pool,
            notice_id,
            r#"[{"type":"text","text":"[System notice] Application data changed since you last saw it:"}]"#,
        )
        .await;
    }

    let (status, value) = validate(&forest.client, &forest.base_url, &conv_id).await;

    asserts::status(status, StatusCode::OK);

    let arr = value["violations"].as_array().expect("violations is an array");

    let misplaced: Vec<&serde_json::Value> = arr.iter().filter(|v| v["type"] == "misplaced_notice").collect();
    assert_eq!(misplaced.len(), 1, "the three identical misplaced notices collapse into ONE entry, got: {value}");
    let entry = misplaced[0];
    assert_eq!(entry["level"], json!("warning"), "misplaced_notice is a WARNING: {entry}");
    assert_eq!(entry["on_active_path"], json!(false), "misplaced_notice is never on the active path: {entry}");
    assert_eq!(entry["count"], json!(3), "the collapsed entry carries count == 3: {entry}");
    let node_id = entry["node_id"].as_str().expect("the collapsed entry carries a node_id");
    assert!(notice_ids.contains(&node_id), "the collapsed node_id {node_id} must be one of the seeded legacy notices");

    assert_eq!(arr.len(), 1, "expected exactly one (collapsed) violation, got: {value}");
}

#[tokio::test]
async fn test_validate_truncation_notice_run_member_not_misplaced() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate truncation notice (run member, not misplaced)")
                .root_user("What is the plan for this project?")
                .root_assy("Here is the plan: scope, data source, scraper."),
        )
        .await;

    let tree = forest.first_tree();
    let conv_id = forest.first_conv_id();
    let assistant_id = tree.ctx.require_id("$root_assistant");

    let pool = get_db_pool().await;
    let notice_id = "00000000-0000-4000-8000-000000000004";
    let run_id = format!("r_{assistant_id}");
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason) VALUES (?, ?, 'synthetic', ?, 0, ?, 0, NULL)",
        notice_id,
        conv_id,
        assistant_id,
        run_id,
    )
    .execute(&pool)
    .await
    .expect("direct-DB fixture INSERT (truncation-notice run member) must succeed");
    seed_content_blocks(
        &pool,
        notice_id,
        r#"[{"type":"text","text":"[System notice] Your previous response was truncated by the token limit. Do not apologize for it, and act as if the break never happened — continue exactly where you left off"}]"#,
    )
    .await;

    let (status, value) = validate(&forest.client, &forest.base_url, &conv_id).await;

    asserts::status(status, StatusCode::OK);

    let arr = value["violations"].as_array().expect("violations is an array");

    assert!(
        !arr.iter().any(|v| v["type"] == "misplaced_notice"),
        "a run-member (truncation) synthetic under an assistant must NOT produce a misplaced_notice, got: {value}"
    );
    assert_eq!(
        arr.len(),
        0,
        "the truncation-notice run member is a legal shape — zero violations expected, got: {value}"
    );
}
