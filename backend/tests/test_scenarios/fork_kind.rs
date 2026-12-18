use crate::testkit::{asserts, get_parsed, mock, BranchOp, Forest, ForestGrow, TreeSpec};

async fn kind_in_list(forest: &Forest, label: &str) -> String {
    let conv_id = forest.name_to_id.get(label).unwrap_or_else(|| {
        let known: Vec<&String> = forest.name_to_id.keys().collect();
        panic!("no conversation registered under the label '{label}' — known labels: {known:?}")
    });
    let (status, list) = get_parsed(&forest.client, &format!("{}/conversations", forest.base_url)).await;
    asserts::status(status, reqwest::StatusCode::OK);
    let items = list.as_array().expect("GET /conversations returned an array");
    let item = items
        .iter()
        .find(|item| item["id"].as_str() == Some(conv_id.as_str()))
        .unwrap_or_else(|| panic!("conversation {conv_id} (label '{label}') is missing from GET /conversations"));
    item["kind"].as_str().unwrap_or_else(|| panic!("list item for label '{label}' carries no kind: {item}")).to_string()
}

#[tokio::test]
async fn test_fork_preserves_gated_kind() {
    for kind in ["insight", "import", "onboarding"] {
        let forest = Forest::fresh()
            .await
            .grow(
                TreeSpec::new(format!("Fork Kind {kind} Source"))
                    .root_kind(kind)
                    .root_user(format!("hello {kind} {}", mock::shape()))
                    .root_assy("ignored — the mock decides the shape")
                    .branch(BranchOp { target: "$root_assistant", assy: "$beacon", tools: vec![] })
                    .fork("$beacon", format!("Fork Kind {kind} Clone")),
            )
            .await;

        assert_eq!(
            kind_in_list(&forest, &format!("Fork Kind {kind} Source")).await,
            kind,
            "the source conversation of kind '{kind}' must report that kind in the list endpoint"
        );
        assert_eq!(
            kind_in_list(&forest, &format!("Fork Kind {kind} Clone")).await,
            kind,
            "the fork clone of a '{kind}' conversation must preserve the kind"
        );
    }
}

#[tokio::test]
async fn test_chat_kind_fork_stays_chat() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Fork Kind Chat Source")
                .root_user(format!("hello chat {}", mock::shape()))
                .root_assy("ignored — the mock decides the shape")
                .branch(BranchOp { target: "$root_assistant", assy: "$beacon", tools: vec![] })
                .fork("$beacon", "Fork Kind Chat Clone"),
        )
        .await;

    assert_eq!(
        kind_in_list(&forest, "Fork Kind Chat Source").await,
        "chat",
        "a conversation created without a kind stays 'chat'"
    );
    assert_eq!(
        kind_in_list(&forest, "Fork Kind Chat Clone").await,
        "chat",
        "forking a chat conversation must not mutate its kind"
    );
}
