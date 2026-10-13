//! Plan 0103: the DD5 shape (`U → N_user → N_stal → A'`) end to end.
//!
//! The wire coalesce (0102 inc 2) was built for DD5 — two consecutive
//! synthetic notices (the user-run-member kind notice N_user and the
//! branch-flow staleness notice N_stal) merging to ONE N on the provider wire.
//! But DD5 was not producible via the public API. The test-only seam (change
//! 1, `[MOCK_FORCE_STALENESS: <uuids>]` in `staleness.rs`) forces the REAL
//! notice pipeline to fire when the branch point is a user-run-member N, so a
//! branch through the public API yields a genuine DD5 run. This test drives
//! that shape through the public API and pins:
//!
//! 1. the branch/re-branch gates accept a DD5 run (re-branch: the notice's
//!    parent is a verified user-run-member N — fix 3);
//! 2. the provider wire shows ONE coalesced notice, not two (the e2e coalesce
//!    pin — `shape: S:t U:t N:t A:t U:t`);
//! 3. the staleness notice carries the real `notified:` round-trip line;
//! 4. forking the DD5 path clones the notice at the branch point's selected
//!    variant (1) with no dangling bvcv (fix 5);
//! 5. testkit treats N_user as a branching point (fix 4, derive_active_path).
//!
//! RED-first: written for the GREEN state; on the pre-fix tree it fails at the
//! first step a DD5 run breaks. The application is created through the PUBLIC
//! `POST /applications` API (that part is unchanged — it is what the test
//! exercises), and cleaned through the testkit's registered direct-SQL cleanup
//! (`Forest::push_cleanup_app` — the same path the spec's `application_id`
//! uses; conversations are cleaned the same way; panic-safe because
//! `Forest::drop` always runs).

use serde_json::{json, Value};

use crate::testkit::{get_parsed, post_json_status, BranchOp, ChatOp, Forest, ForestAssert, ForestGrow, TreeSpec};

/// Find a persisted message whose text content contains `needle`, or panic.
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

/// The concatenated plain text of a message's text content blocks.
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

    // Step 1: create the app through the PUBLIC API (that is what the test
    // exercises), then register it for the testkit's registered direct-SQL
    // cleanup — the same path the spec's `application_id` uses. This happens
    // before any grow step that would panic (the RED state panics at the first
    // DD5 branch); `Forest::drop` always runs, so the app is cleaned no matter
    // how the test ends.
    let (status, body) = post_json_status(
        &forest.client,
        &format!("{}/applications", forest.base_url),
        &json!({ "company": "Acme", "job_title": "Backend Engineer" }),
    )
    .await;
    assert!(status.is_success(), "application creation failed: {status} {body}");
    let app_id = serde_json::from_str::<Value>(&body).expect("application body is valid JSON")["id"]
        .as_str()
        .expect("application id")
        .to_string();
    forest.push_cleanup_app(app_id.clone());

    // Steps 2-7: grow the DD5 shape through the public API.
    //   2. root insight conversation (creation is clean — the seam is inert on
    //      the creation path, so the base is U1 → N_user → A1).
    //   3. first branch: the seam fires on the scan path [N_user, U1] → DD5
    //      U1 → N_user → N_stal → A2 (N_stal is a run MEMBER of A2's run).
    //   4. re-branch on the DD5 run: N_stal2 at the next variant under N_user.
    //   5. chat on the DD5 head: the wire shows ONE coalesced notice.
    //   7. fork the DD5 path: N_stal' at variant 1 under N_user'.
    let forest = forest
        .grow(
            TreeSpec::new("DD5 Consecutive Notices")
                .root_user(format!("analyze this [MOCK_FORCE_STALENESS: {app_id}]"))
                .root_assy("mock: I analyzed the application")
                .root_kind("insight")
                .branch(BranchOp { target: "$root_assistant", assy: "$branch_a2", tools: vec![] })
                .branch(BranchOp { target: "$branch_a2", assy: "$branch_a3", tools: vec![] })
                .chat(ChatOp {
                    target: "$branch_a3",
                    message: "shape check [MOCK_SHAPE]",
                    user: "$dd5_user",
                    assy: "$dd5_reply",
                    tools: vec![],
                })
                .fork("$branch_a3", "DD5 Fork"),
        )
        .await;

    // Step 5: the e2e coalesce pin — the two consecutive synthetic notices
    // (N_user and N_stal2) merge to ONE N on the provider wire. Uncoalesced
    // the shape would read `S:t U:t N:t N:t A:t U:t`.
    forest.assert_reply_eq("$dd5_reply", "shape: S:t U:t N:t A:t U:t");

    // Step 6: the staleness notice carries the real `notified:` round-trip
    // line — the forced record is {observed:0, notified:0} with live revision
    // 1, so the line reads `notice observed:0 notified:1`.
    let conv_id = forest.first_conv_id();
    let (status, body) = get_parsed(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    assert!(status.is_success(), "GET conversation returned {status}");
    let messages = body["messages"].as_array().expect("messages is an array");
    let needle = format!("@@jd-app {app_id}");
    let staleness = find_message_by_text(messages, &needle);
    let text = message_text(staleness);
    assert!(
        text.contains(&format!("{needle} notice observed:0 notified:1")),
        "N_stal must carry the real notified round-trip line (observed:0 notified:1); got: {text}"
    );

    // Step 7: the forked conversation clones the DD5 chain with the staleness
    // notice at the branch point's SELECTED variant (1) under N_user', not a
    // linear pass-through (0) — and the clone's dense bvcv has no dangling
    // entry (fix 5).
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
    // No dangling bvcv: every key is a real message whose child count covers
    // the stored variant.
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

    // Step 8: the app is deleted by `Forest::drop` when `forest` is dropped at
    // test end (registered direct-SQL cleanup via `push_cleanup_app`).
}
