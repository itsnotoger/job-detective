//! Regression: a never-deleted insight conversation (U -> N -> A, N mid-tree non-leaf) must not report notice_leaf.
//! The flagged shape (a stranded run_id-NULL staleness leaf) is pinned in app_refetch/validate_staleness_leaf.rs; the legal paused [U, N] side in test_scenarios/validate_paused_user_run.rs.

use reqwest::StatusCode;

use crate::testkit::{asserts, validate, Forest, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_validate_notice_leaf_ignores_mid_tree() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate notice leaf mid-tree").root_user("hi").root_assy("first take").root_kind("insight"),
        )
        .await;

    let conv_id = forest.first_conv_id();
    let (status, value) = validate(&forest.client, &forest.base_url, &conv_id).await;

    asserts::status(status, StatusCode::OK);

    let arr = value["violations"].as_array().expect("violations is an array");

    assert!(
        !arr.iter().any(|v| v["type"] == "notice_leaf"),
        "a mid-tree (non-leaf) synthetic must not report notice_leaf, got: {value}"
    );
}
