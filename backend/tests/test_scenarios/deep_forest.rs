//! This test is the golden reference for the tree DSL. Do not modify it
//! without explicit user permission (e.g. via AskUserQuestion).

use crate::testkit::{BranchOp, ChatOp, Forest, ForestAssert, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_deep_forest() {
    let forest = Forest::fresh().await;

    let spec_a = TreeSpec::new("DeepForest A")
        .application_id("app-001")
        .root_user("I'm tracking three applications: a senior SWE role at Google, a staff SWE role at Meta, and a principal SWE role at Apple. Which one should I focus on?")
        .root_assy("Let's look at all three before deciding — the Google role is the strongest cultural fit, but the level of the Apple role is worth more in the long run.")
        .branch(BranchOp {
            target: "$root_assistant",
            assy: "$google",
            tools: vec![],
        })
        .switch_sibling("$google", 1)
        .branch(BranchOp {
            target: "$root_assistant",
            assy: "$meta",
            tools: vec![],
        })
        .switch_sibling("$meta", 1)
        .branch(BranchOp {
            target: "$root_assistant",
            assy: "$apple",
            tools: vec![],
        })
        .switch_sibling("$apple", 1)
        .branch(BranchOp {
            target: "$root_assistant",
            assy: "$verdict",
            tools: vec![],
        })
        .switch_sibling("$verdict", 2)
        .chat(ChatOp {
            target: "$google",
            message: "Why does the distributed-systems fit matter so much for the Google role?",
            user: "$google_why_fit",
            assy: "$google_why_fit_reply",
            tools: Vec::new(),
        })
        .branch(BranchOp {
            target: "$google_why_fit_reply",
            assy: "$google_compare",
            tools: vec![],
        })
        .switch_sibling("$google", 3)
        .chat(ChatOp {
            target: "$meta",
            message: "What do you mean the Meta title is a step down?",
            user: "$meta_title",
            assy: "$meta_title_reply",
            tools: Vec::new(),
        })
        .switch_sibling("$meta", 4)
        .chat(ChatOp {
            target: "$apple",
            message: "Why is the Apple principal role the hardest to land?",
            user: "$apple_hardest",
            assy: "$apple_hardest_reply",
            tools: Vec::new(),
        })
        .branch(BranchOp {
            target: "$apple_hardest_reply",
            assy: "$apple_principal_gap",
            tools: vec![],
        })
        .switch_sibling("$apple_principal_gap", 1)
        .chat(ChatOp {
            target: "$apple_hardest_reply",
            message: "So for Apple, should I lead with the org design I did at my current company?",
            user: "$apple_org_lead",
            assy: "$apple_org_lead_reply",
            tools: Vec::new(),
        })
        .branch(BranchOp {
            target: "$apple_org_lead_reply",
            assy: "$apple_org_design",
            tools: vec![],
        })
        .switch_sibling("$apple", 1);

    let spec_b = spec_a.clone().with_name("DeepForest B").application_id("app-002");

    let forest = forest.grow(spec_a.clone()).await.grow(spec_b.clone()).await;

    forest.assert_node_count(34);

    forest.assert_variant("$root_assistant", 1);
    forest.assert_variant("$google", 2);
    forest.assert_variant("$google_why_fit_reply", 1);
    forest.assert_variant("$google_compare", 2);
    forest.assert_variant("$meta", 3);
    forest.assert_variant("$meta_title_reply", 1);
    forest.assert_variant("$apple", 4);
    forest.assert_variant("$apple_hardest_reply", 1);
    forest.assert_variant("$apple_org_lead_reply", 1);
    forest.assert_variant("$apple_org_design", 2);
    forest.assert_variant("$apple_principal_gap", 2);

    forest.assert_parent("$google", "$root_user");
    forest.assert_parent("$meta", "$root_user");
    forest.assert_parent("$apple", "$root_user");
    forest.assert_parent("$google_why_fit", "$google");
    forest.assert_parent("$meta_title", "$meta");
    forest.assert_parent("$apple_hardest", "$apple");
    forest.assert_parent("$apple_org_lead", "$apple_hardest_reply");
    forest.assert_parent("$google_why_fit_reply", "$google_why_fit");
    forest.assert_parent("$google_compare", "$google_why_fit");
    forest.assert_parent("$meta_title_reply", "$meta_title");
    forest.assert_parent("$apple_hardest_reply", "$apple_hardest");
    forest.assert_parent("$apple_org_lead_reply", "$apple_org_lead");
    forest.assert_parent("$apple_org_design", "$apple_org_lead");
    forest.assert_parent("$apple_principal_gap", "$apple_hardest");

    forest.assert_child_count("$root_user", 5);
    forest.assert_child_count("$google_why_fit", 2);
    forest.assert_child_count("$meta_title", 1);
    forest.assert_child_count("$apple_hardest", 2);
    forest.assert_child_count("$apple_org_lead", 2);

    forest.assert_reply_contains("$google_why_fit_reply", "Google");
    forest.assert_reply_contains("$meta_title_reply", "Meta");
    forest.assert_reply_contains("$apple_org_lead_reply", "Apple");

    forest.assert_same_structure(spec_a, spec_b);
}
