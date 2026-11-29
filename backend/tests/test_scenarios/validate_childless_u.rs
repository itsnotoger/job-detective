use reqwest::StatusCode;

use crate::testkit::{asserts, validate, ChatOp, DeleteMode, Forest, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_validate_childless_u_is_legal() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate childless U (D9: legal resumable leaf)")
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
        "a childless U is a legal resumable leaf under D9 (zero violations), got: {value}"
    );
}
