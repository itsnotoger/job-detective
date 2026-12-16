//! User run (head = U, run_id = 'r_' || U.id, body [U, N]): regression guard for user-run addressability.

use reqwest::StatusCode;

use crate::testkit::{asserts, get_parsed, post_json_status, DeleteMode, Forest, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_user_run_continue_and_branch() {
    let forest = Forest::fresh().await;

    // Reduce the insight conversation to the childless `[U, N]` user run (N is the auto-inserted kind-notice; chat.rs:171-175).
    let forest = forest
        .grow(
            TreeSpec::new("User Run Continue And Branch")
                .root_user("hi")
                .root_assy("first take")
                .root_kind("insight")
                .delete("$root_assistant", DeleteMode::Single),
        )
        .await;

    let tree = forest.first_tree();
    let u_id = tree.ctx.require_id("$root_user");
    let user_run_id = format!("r_{}", u_id);

    let conv_id = forest.first_conv_id();

    let bvcv_before_continue = {
        let mut map = serde_json::Map::new();
        for (label, variant) in &forest.branch_viewed_child_variant {
            let uuid = tree.ctx.require_id(label);
            map.insert(uuid, serde_json::json!(*variant));
        }
        map
    };

    // (a) CONTINUE (form-B, `run_id = None`) from the childless `[U, N]` start; startable-leaf check at continuation.rs:324-359.
    let continue_url = format!("{}/conversations/{}/continue", forest.base_url, conv_id);
    let continue_body = serde_json::json!({
        "run_id": null,
        "tools": [],
        "generate_reasoning": true,
        "branch_viewed_child_variant": bvcv_before_continue,
    });
    let (status, _) = post_json_status(&forest.client, &continue_url, &continue_body).await;
    asserts::status(status, StatusCode::OK);

    // Re-GET to sync the dense bvcv: a raw continue does not update the testkit's tracked nav state (modify.rs:102,212 sync on DSL edit ops).
    let (get_status, get_body) =
        get_parsed(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    asserts::status(get_status, StatusCode::OK);
    let bvcv_after_continue = get_body["branch_viewed_child_variant"].clone();
    assert_eq!(
        bvcv_after_continue.as_object().map(|o| o.len()),
        Some(2),
        "after the continue the dense bvcv must key BOTH branch points (the U node and the now-child-bearing user-run N); got {:?}",
        bvcv_after_continue
    );

    // (b) BRANCH the user run (`run_id = 'r_' || U.id`); the U node's stored run_id is also 'r_' || U.id, and the branching predicate's fallback accepts it (branching.rs:50-58).
    let branch_url = format!("{}/conversations/{}/branch", forest.base_url, conv_id);
    let branch_body = serde_json::json!({
        "run_id": user_run_id,
        "tools": [],
        "generate_reasoning": true,
        "branch_viewed_child_variant": bvcv_after_continue,
    });
    let (status, _) = post_json_status(&forest.client, &branch_url, &branch_body).await;
    asserts::status(status, StatusCode::OK);
}
