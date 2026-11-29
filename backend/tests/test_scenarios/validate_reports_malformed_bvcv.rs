use reqwest::StatusCode;

use crate::testkit::{asserts, get_db_pool, validate, ChatOp, DeleteMode, Forest, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_validate_reports_malformed_bvcv() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate malformed bvcv (D9: invariant + legal resumable leaf)")
                .root_user("What is the plan for this project?")
                .root_assy("Here is the plan: scope the MVP, pick the data source, build the scraper.")
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: "Can you elaborate on the first step?",
                    user: "$run_u",
                    assy: "$run_a",
                    tools: Vec::new(),
                })
                .delete("$run_a", DeleteMode::Single),
        )
        .await;

    let tree = forest.first_tree();
    let conv_id = forest.first_conv_id();
    let root_user_id = tree.ctx.require_id("$root_user");

    let pool = get_db_pool().await;
    let dangling_variant: i64 = 5;
    sqlx::query!(
        "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ?",
        dangling_variant,
        root_user_id
    )
    .execute(&pool)
    .await
    .expect("direct-DB fixture write (dangling bvcv) must succeed");

    let (status, value) = validate(&forest.client, &forest.base_url, &conv_id).await;

    asserts::status(status, StatusCode::OK);

    let arr = value["violations"].as_array().expect("violations is an array");

    arr.iter()
        .find(|v| v["type"] == "invariant" && v["node_id"] == root_user_id)
        .unwrap_or_else(|| panic!("no invariant violation for root_user (the dangling bvcv) in {value}"));

    assert_eq!(arr.len(), 1, "expected exactly one violation (the invariant), got: {value}");
}
