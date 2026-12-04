use reqwest::StatusCode;

use crate::testkit::{asserts, delete_json_status, validate, ChatOp, DeleteMode, Forest, ForestGrow, TreeSpec};

#[tokio::test]
async fn validate_delete_resumable_leaf_stays_clean() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate childless U (D9: legal; delete stays clean)")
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

    let conv_id = forest.first_conv_id();

    let (status, value) = validate(&forest.client, &forest.base_url, &conv_id).await;
    asserts::status(status, StatusCode::OK);
    assert_eq!(
        value["violations"].as_array().map(|a| a.len()),
        Some(0),
        "step 1: a childless U is a legal resumable leaf under D9 (zero violations), got: {value}"
    );

    let node_id = forest.first_tree().ctx.require_id("$run_u");
    let label_to_id = forest.first_tree().ctx.label_to_id.clone();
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
        &format!("{}/conversations/{}/messages/{}", forest.base_url, conv_id, node_id),
        &del_body,
    )
    .await;
    asserts::status(del_status, StatusCode::OK);

    let (status2, value2) = validate(&forest.client, &forest.base_url, &conv_id).await;
    asserts::status(status2, StatusCode::OK);
    assert_eq!(
        value2["violations"].as_array().map(|a| a.len()),
        Some(0),
        "step 3: the conversation must be clean after the delete, got: {value2}"
    );
}
