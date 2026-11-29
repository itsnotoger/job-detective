//! Paused [U, N] user run must validate clean; the keep-flagging side (a run_id-NULL staleness leaf) is pinned in app_refetch/validate_staleness_leaf.rs.

use reqwest::StatusCode;

use crate::testkit::{asserts, get_parsed, validate, DeleteMode, Forest, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_validate_paused_user_run_no_notice_leaf() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate Paused User Run")
                .root_user("hi")
                .root_assy("first take")
                .root_kind("insight")
                .delete("$root_assistant", DeleteMode::Single),
        )
        .await;

    let tree = forest.first_tree();
    let conv_id = forest.first_conv_id();
    let u_id = tree.ctx.require_id("$root_user");
    let notice_id = tree.ctx.require_id("$root_notice");

    let (status, conv) = get_parsed(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    asserts::status(status, StatusCode::OK);
    let messages = conv["messages"].as_array().expect("the conversation carries its messages");
    let notice_row = messages
        .iter()
        .find(|m| m["id"] == serde_json::json!(notice_id))
        .unwrap_or_else(|| panic!("the surviving kind notice {notice_id} must be in the conversation tree: {conv}"))
        .clone();
    assert_eq!(
        notice_row["run_id"],
        serde_json::json!(format!("r_{u_id}")),
        "the surviving N is the first-class user-run member (run_id = 'r_' || U.id): {notice_row}"
    );

    let (status, value) = validate(&forest.client, &forest.base_url, &conv_id).await;
    asserts::status(status, StatusCode::OK);

    let arr = value["violations"].as_array().expect("violations is an array");

    assert!(
        !arr.iter().any(|v| v["type"] == "notice_leaf"),
        "the paused user-run [U, N] is a legal continuable state (the /continue form-B accepts the first-class N); validate must not report notice_leaf, got: {value}"
    );
    assert!(
        !arr.iter().any(|v| v["level"] == "error"),
        "the paused user-run [U, N] must not produce any Error-level violation, got: {value}"
    );
}
