//! The DD5 shape (`U → N_user → N_stal → A'`) end to end, through the public API.
//!
//! Crux: `N_user` carries the user run's `run_id` (`'r_' || U.id`, the scheme
//! the branch gate verifies in branching.rs); `N_stal` becomes the run head
//! itself (`run_id = r_<notice_id>`) when it precedes the provisional.
//!
//! Test-only seam: `[MOCK_FORCE_STALENESS: <uuids>]` is Mock-gated in
//! staleness.rs (`compute_notice`); inert on the creation path because the
//! marker lives in the message being created and `parse_force_staleness`
//! scans history, which lacks it until the first branch.
//!
//! Consecutive synthetic notices coalesce on the wire: see
//! `coalesce_consecutive_synthetic` in llm/messages.rs.

use reqwest::StatusCode;
use serde_json::Value;

use crate::testkit::mock;
use crate::testkit::{asserts, get_parsed, AppSeed, BranchOp, ChatOp, Forest, ForestAssert, ForestGrow, TreeSpec};

fn find_message_by_text<'a>(messages: &'a [Value], needle: &str) -> &'a Value {
    messages
        .iter()
        .find(|m| {
            m["content"]
                .as_array()
                .map(|blocks| {
                    blocks.iter().any(|b| {
                        b["type"].as_str() == Some("text")
                            && b["text"].as_str().map(|t| t.contains(needle)).unwrap_or(false)
                    })
                })
                .unwrap_or(false)
        })
        .unwrap_or_else(|| panic!("no message with text content containing {needle:?}"))
}

fn message_text(m: &Value) -> String {
    m["content"]
        .as_array()
        .expect("content is a content-block array")
        .iter()
        .filter(|b| b["type"].as_str() == Some("text"))
        .filter_map(|b| b["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn test_dd5_consecutive_notices() {
    let mut forest = Forest::fresh().await;

    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;

    let shape_msg = format!("shape check {}", mock::shape());
    let forest = forest
        .grow(
            TreeSpec::new("DD5 Consecutive Notices")
                .root_user(format!("analyze this {}", mock::force_staleness(&[&app_id])))
                .root_assy("mock: I analyzed the application")
                .root_kind("insight")
                .branch(BranchOp { target: "$root_assistant", assy: "$branch_a2", tools: vec![] })
                .branch(BranchOp { target: "$branch_a2", assy: "$branch_a3", tools: vec![] })
                .chat(ChatOp {
                    target: "$branch_a3",
                    message: &shape_msg,
                    user: "$dd5_user",
                    assy: "$dd5_reply",
                    tools: vec![],
                })
                .fork("$branch_a3", "DD5 Fork"),
        )
        .await;

    forest.assert_reply_eq("$dd5_reply", "shape: S:t U:t N:t A:t U:t");

    // Round-trip line: `observed:` = max marker revision in history, `notified:`
    // = live DB revision at notice time, not a count (staleness.rs `decide_notices`).
    let conv_id = forest.first_conv_id();
    let (status, body) = get_parsed(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    asserts::status(status, StatusCode::OK);
    let messages = body["messages"].as_array().expect("messages is an array");
    let needle = format!("@@jd-app {app_id}");
    let staleness = find_message_by_text(messages, &needle);
    let text = message_text(staleness);
    assert!(
        text.contains(&format!("{needle} notice observed:0 notified:1")),
        "N_stal must carry the real notified round-trip line (observed:0 notified:1); got: {text}"
    );

    let fork_conv_id = forest.name_to_id.get("DD5 Fork").expect("DD5 Fork is registered").clone();
    let clone = forest.trees.get(&fork_conv_id).expect("DD5 Fork tree is present");
    let kind_notice = clone
        .messages
        .values()
        .find(|m| m.content.contains("This conversation was started from the Insights page"))
        .expect("the forked kind notice (N_user') is present");
    let staleness_notice = clone
        .messages
        .values()
        .find(|m| m.content.contains(&format!("@@jd-app {app_id}")))
        .expect("the forked staleness notice (N_stal') is present");
    assert_eq!(
        staleness_notice.parent_message_id.as_deref(),
        Some(kind_notice.id.as_str()),
        "N_stal' must hang under N_user' (the user-run-member kind notice)"
    );
    assert_eq!(
        staleness_notice.variant, 1,
        "N_stal' must be variant 1 (DD5: the branch point's selected variant, not a linear 0)"
    );
    for (key_id, variant) in &clone.branch_viewed_child_variant {
        let key = clone
            .messages
            .get(key_id)
            .unwrap_or_else(|| panic!("bvcv key {} is not a message — dangling bvcv", &key_id[..key_id.len().min(8)]));
        let child_count =
            clone.messages.values().filter(|m| m.parent_message_id.as_deref() == Some(key.id.as_str())).count();
        assert!(
            *variant >= 1 && *variant <= child_count as i64,
            "bvcv[{}] = {} dangles (the key has {child_count} children)",
            &key.id[..key.id.len().min(8)],
            variant
        );
    }
}
