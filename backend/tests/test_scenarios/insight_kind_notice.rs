use crate::testkit::mock;
use crate::testkit::{BranchOp, ChatOp, Forest, ForestAssert, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_insight_kind_notice_creation_and_persisted() {
    let forest = Forest::fresh().await;

    let second_msg = format!("second turn {}", mock::shape());
    let forest = forest
        .grow(
            TreeSpec::new("Insight Kind Notice")
                .root_user(format!("hi {}", mock::shape()))
                .root_assy("ignored — the mock decides the shape")
                .root_kind("insight")
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: &second_msg,
                    user: "$second_user",
                    assy: "$second_reply",
                    tools: Vec::new(),
                }),
        )
        .await;

    forest.assert_reply_eq("$root_assistant", "shape: S:t U:t N:t");

    forest.assert_reply_eq("$second_reply", "shape: S:t U:t N:t A:t U:t");

    let tree = forest.first_tree();
    tree.assert_role("$root_user", "user");
    tree.assert_role("$root_notice", "synthetic");
    tree.assert_role("$root_assistant", "assistant");
    tree.assert_parent("$root_notice", "$root_user");
    tree.assert_parent("$root_assistant", "$root_notice");
    forest.assert_persisted_bvcv(&[("$root_user", 1), ("$root_notice", 1), ("$second_user", 1)]);
}

#[tokio::test]
async fn test_insight_user_row_is_the_user_run_head() {
    let forest = Forest::fresh().await;

    let forest = forest
        .grow(
            TreeSpec::new("Insight User Run Head")
                .root_user(format!("hi {}", mock::shape()))
                .root_assy("ignored — the mock decides the shape")
                .root_kind("insight"),
        )
        .await;

    let tree = forest.first_tree();
    tree.assert_same_run("$root_user", &["$root_notice"]);
}

#[tokio::test]
async fn test_chat_conversation_has_no_kind_notice() {
    let forest = Forest::fresh().await;

    let forest = forest
        .grow(
            TreeSpec::new("Chat Kind Notice Absent")
                .root_user(format!("hi {}", mock::shape()))
                .root_assy("ignored — the mock decides the shape"),
        )
        .await;

    forest.assert_reply_eq("$root_assistant", "shape: S:t U:t");

    let tree = forest.first_tree();
    forest.assert_node_count(2);
    tree.assert_role("$root_user", "user");
    tree.assert_run_id_null("$root_user");
    tree.assert_role("$root_assistant", "assistant");
    tree.assert_parent("$root_assistant", "$root_user");
}

#[tokio::test]
async fn test_import_kind_notice_creation_and_persisted() {
    let forest = Forest::fresh().await;

    let second_msg = format!("second turn {}", mock::shape());
    let forest = forest
        .grow(
            TreeSpec::new("Import Kind Notice")
                .root_user(format!("hi {}", mock::shape()))
                .root_assy("ignored — the mock decides the shape")
                .root_kind("import")
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: &second_msg,
                    user: "$second_user",
                    assy: "$second_reply",
                    tools: Vec::new(),
                }),
        )
        .await;

    forest.assert_reply_eq("$root_assistant", "shape: S:t U:t N:t");

    forest.assert_reply_eq("$second_reply", "shape: S:t U:t N:t A:t U:t");

    let tree = forest.first_tree();
    tree.assert_role("$root_user", "user");
    tree.assert_role("$root_notice", "synthetic");
    tree.assert_role("$root_assistant", "assistant");
    tree.assert_parent("$root_notice", "$root_user");
    tree.assert_parent("$root_assistant", "$root_notice");
    tree.assert_content_eq(
        "$root_notice",
        "[System notice] This conversation was started to import existing job applications.",
    );
    forest.assert_persisted_bvcv(&[("$root_user", 1), ("$root_notice", 1), ("$second_user", 1)]);
}

#[tokio::test]
async fn test_onboarding_kind_notice_creation_and_persisted() {
    let forest = Forest::fresh().await;

    let second_msg = format!("second turn {}", mock::shape());
    let forest = forest
        .grow(
            TreeSpec::new("Onboarding Kind Notice")
                .root_user(format!("hi {}", mock::shape()))
                .root_assy("ignored — the mock decides the shape")
                .root_kind("onboarding")
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: &second_msg,
                    user: "$second_user",
                    assy: "$second_reply",
                    tools: Vec::new(),
                }),
        )
        .await;

    forest.assert_reply_eq("$root_assistant", "shape: S:t U:t N:t");

    forest.assert_reply_eq("$second_reply", "shape: S:t U:t N:t A:t U:t");

    let tree = forest.first_tree();
    tree.assert_role("$root_user", "user");
    tree.assert_role("$root_notice", "synthetic");
    tree.assert_role("$root_assistant", "assistant");
    tree.assert_parent("$root_notice", "$root_user");
    tree.assert_parent("$root_assistant", "$root_notice");
    tree.assert_content_eq("$root_notice", "[System notice] This conversation was started to onboard the user.");
    forest.assert_persisted_bvcv(&[("$root_user", 1), ("$root_notice", 1), ("$second_user", 1)]);
}

#[tokio::test]
async fn test_gated_kind_user_rows_are_their_user_run_heads() {
    for kind in ["import", "onboarding"] {
        let forest = Forest::fresh()
            .await
            .grow(
                TreeSpec::new(format!("Gated Run Head {kind}"))
                    .root_user(format!("hi {}", mock::shape()))
                    .root_assy("ignored — the mock decides the shape")
                    .root_kind(kind),
            )
            .await;

        let tree = forest.first_tree();
        tree.assert_same_run("$root_user", &["$root_notice"]);
        tree.assert_content_eq(
            "$root_notice",
            if kind == "import" {
                "[System notice] This conversation was started to import existing job applications."
            } else {
                "[System notice] This conversation was started to onboard the user."
            },
        );
    }
}

#[tokio::test]
async fn test_insight_branch_parents_under_notice() {
    let forest = Forest::fresh().await;

    let forest = forest
        .grow(
            TreeSpec::new("Insight Branch Pin")
                .root_user("hi")
                .root_assy("first take")
                .root_kind("insight")
                .branch(BranchOp { target: "$root_assistant", assy: "$branch_take", tools: vec![] }),
        )
        .await;

    let tree = forest.first_tree();
    tree.assert_role("$root_user", "user");
    tree.assert_role("$root_notice", "synthetic");
    tree.assert_role("$root_assistant", "assistant");
    tree.assert_parent("$root_notice", "$root_user");
    tree.assert_parent("$root_assistant", "$root_notice");
    tree.assert_role("$branch_take", "assistant");
    tree.assert_parent("$branch_take", "$root_notice");
    forest.assert_persisted_bvcv(&[("$root_user", 1), ("$root_notice", 2)]);
}
