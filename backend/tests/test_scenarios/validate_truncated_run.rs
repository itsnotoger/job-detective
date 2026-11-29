use reqwest::StatusCode;

use crate::testkit::mock;
use crate::testkit::{asserts, delete_json_status, validate, Forest, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_validate_interrupted_run_is_legal() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate interrupted run (D9: legal resumable leaf)")
                .root_user(format!("Check the weather in Paris. {}", mock::native_tool(None)))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_sql"]),
        )
        .await;

    let tree = forest.first_tree();
    let conv_id = forest.first_conv_id();

    assert_eq!(tree.message_count(), 4, "the tool turn persists a 4-node chain");
    let r_id = tree.ctx.require_id("$root_tool_result_1");
    let a_id = tree.ctx.require_id("$root_assistant");

    let label_to_id = tree.ctx.label_to_id.clone();
    let mut dense_bvcv = serde_json::Map::new();
    for (label, variant) in &forest.branch_viewed_child_variant {
        let uuid = label_to_id.get(label).unwrap_or_else(|| {
            panic!(
                "tracked bvcv label '{}' has no registered UUID (known: {:?}) — testkit desync",
                label,
                label_to_id.keys().collect::<Vec<_>>()
            )
        });
        dense_bvcv.insert(uuid.clone(), serde_json::json!(*variant));
    }
    let del_body = serde_json::json!({
        "branch_viewed_child_variant": dense_bvcv,
        "delete_sibling_set": false,
    });
    let (del_status, _) = delete_json_status(
        &forest.client,
        &format!("{}/conversations/{}/messages/{}", forest.base_url, conv_id, a_id),
        &del_body,
    )
    .await;
    asserts::status(del_status, StatusCode::OK);

    let (status, value) = validate(&forest.client, &forest.base_url, &conv_id).await;
    asserts::status(status, StatusCode::OK);

    let arr = value["violations"].as_array().expect("violations is an array");
    assert_eq!(arr.len(), 0, "an interrupted run is a legal resumable leaf under D9 (zero violations), got: {value}");
    assert!(
        !arr.iter().any(|v| v["node_id"] == r_id),
        "the interrupted leaf {r_id} must not appear as a violation, got: {value}"
    );
}
