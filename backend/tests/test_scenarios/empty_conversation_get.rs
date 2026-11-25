use reqwest::StatusCode;

use crate::testkit::{asserts, get_json_status, DeleteMode, Forest, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_get_empty_conversation_returns_200_empty() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Empty Conversation GET")
                .root_user("What is the plan for this project?")
                .root_assy("Here is the plan: scope the MVP, pick the data source, build the scraper.")
                .delete("$root_assistant", DeleteMode::Single)
                .delete("$root_user", DeleteMode::Single),
        )
        .await;

    let conv_id = forest.first_conv_id();
    let (status, body) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    asserts::status(status, StatusCode::OK);

    let value: serde_json::Value = serde_json::from_str(&body).expect("empty-conversation GET body is valid JSON");
    assert_eq!(
        value["messages"].as_array().map(|a| a.len()),
        Some(0),
        "an empty conversation must return messages == [], got: {body}"
    );
}
