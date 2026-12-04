use reqwest::StatusCode;

use crate::testkit::{asserts, validate, ChatOp, Forest, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_validate_clean_has_no_violations() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Validate clean")
                .root_user("What is the plan for this project?")
                .root_assy("Here is the plan: scope the MVP, pick the data source, build the scraper.")
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: "Can you elaborate on the first step?",
                    user: "$u2",
                    assy: "$a2",
                    tools: Vec::new(),
                }),
        )
        .await;

    let conv_id = forest.first_conv_id();
    let (status, value) = validate(&forest.client, &forest.base_url, &conv_id).await;

    asserts::status(status, StatusCode::OK);
    assert_eq!(
        value["violations"].as_array().map(|a| a.len()),
        Some(0),
        "a clean conversation must report zero violations, got: {value}"
    );
}
