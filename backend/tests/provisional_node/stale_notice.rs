use super::*;
use crate::testkit::seed_conversation;
use crate::testkit::Forest;

#[tokio::test]
async fn branch_status_line_carries_the_stale_provisional_notice_with_self_run_id() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "provisional_node").await;

    let mut mf = start_mid_flight_stale_branch(&client, &conv_id, &base_url).await;

    assert_eq!(
        mf.run_id,
        format!("r_{}", mf.node_id),
        "the provisional notice's run_id is SELF-REFERENCING (r_<own id>, plan 0123 Inc 5 S7), not a not-yet-born head: {run_id} vs {node_id}",
        run_id = mf.run_id,
        node_id = mf.node_id
    );

    let role: String = sqlx::query_scalar!("SELECT role FROM conversation_messages WHERE id = ?", &mf.node_id)
        .fetch_one(&pool)
        .await
        .expect("the provisional notice exists mid-flight");
    assert_eq!(
        role, "synthetic",
        "the STALE provisional node is the branch-flow NOTICE (synthetic), not the head (assistant): {role}"
    );
    let parent: Option<String> =
        sqlx::query_scalar!("SELECT parent_message_id FROM conversation_messages WHERE id = ?", &mf.node_id)
            .fetch_one(&pool)
            .await
            .expect("the provisional notice exists mid-flight");
    assert_eq!(
        parent.as_deref(),
        Some(mf.u_id.as_str()),
        "the provisional notice hangs off the U (the branch point): {parent:?}"
    );
    assert_eq!(
        mf.variant,
        2,
        "the provisional notice is the next variant under the U (2): {variant}",
        variant = mf.variant
    );

    let provisional_count: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ? AND provisional = 1", &mf.node_id)
            .fetch_one(&pool)
            .await
            .expect("the provisional count query runs");
    assert_eq!(provisional_count, 1, "the provisional notice is flagged mid-flight: {node_id}", node_id = mf.node_id);

    stop_mid_flight_branch(&client, &base_url, &conv_id, &mut mf).await;
}

#[tokio::test]
async fn branch_promotes_the_stale_notice_repointing_run_id_and_inserting_the_head() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;
    let (conv_id, _guard) = seed_conversation(&pool, "provisional_node").await;

    let mut mf = start_mid_flight_stale_branch(&forest.client, &conv_id, &forest.base_url).await;
    assert_eq!(
        mf.run_id,
        format!("r_{}", mf.node_id),
        "mid-flight the notice's run_id is SELF-REFERENCING: {run_id} vs {node_id}",
        run_id = mf.run_id,
        node_id = mf.node_id
    );

    let notice_line = next_line(&mut mf.resp, &mut mf.buf).await.expect("the re-pointed notice is relayed");
    assert_eq!(notice_line["type"], "message", "the promoted notice is a relayed message line: {notice_line}");
    assert_eq!(
        notice_line["message"]["id"],
        mf.node_id,
        "the relayed notice is the provisional notice: {notice_line} vs {node_id}",
        node_id = mf.node_id
    );
    assert_eq!(
        notice_line["message"]["provisional"], false,
        "promotion clears the notice's provisional flag: {notice_line}"
    );
    assert_eq!(notice_line["message"]["role"], "synthetic", "the promoted notice is still synthetic: {notice_line}");

    let head_line = next_line(&mut mf.resp, &mut mf.buf).await.expect("the head is relayed");
    assert_eq!(head_line["type"], "message", "the head is a relayed message line: {head_line}");
    assert_eq!(head_line["message"]["role"], "assistant", "the head is an assistant node: {head_line}");
    let head_id = head_line["message"]["id"].as_str().expect("the head's id: {head_line}").to_string();
    assert_eq!(
        head_line["message"]["parent_message_id"],
        mf.node_id,
        "the head hangs off the notice: {head_line} vs {node_id}",
        node_id = mf.node_id
    );
    assert_eq!(head_line["message"]["variant"], 1, "the head is variant 1 under the notice: {head_line}");
    assert_eq!(head_line["message"]["provisional"], false, "the head is not provisional: {head_line}");

    let final_line = next_line(&mut mf.resp, &mut mf.buf).await.expect("the final BranchResponse is relayed");
    assert!(final_line.get("type").is_none(), "the final line is type-less: {final_line}");
    assert_eq!(
        final_line["assistant_message_id"], head_id,
        "the final line carries the head id: {final_line} vs {head_id}"
    );
    assert!(next_line(&mut mf.resp, &mut mf.buf).await.is_none(), "the stream ends after the final line");

    let tree = Tree::from_api(&forest.client, &forest.base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    let notice = tree.messages.get(&mf.node_id).expect("the notice exists after promotion");
    assert_eq!(
        notice.run_id.as_deref(),
        Some(format!("r_{head_id}").as_str()),
        "the notice's run_id is RE-POINTED to r_<head id> (was SELF r_<own id>): {:?} vs expected r_{head_id}",
        notice.run_id
    );
    assert_eq!(notice.variant, 2, "the notice is variant 2 under the U");
    assert_eq!(notice.parent_message_id.as_deref(), Some(mf.u_id.as_str()), "the notice still hangs off the U");
    assert_eq!(notice.role, "synthetic", "the notice is still synthetic");
    assert!(!tree.provisional(&mf.node_id), "the notice's provisional flag is cleared after promotion");

    let head = tree.messages.get(&head_id).expect("the head exists after promotion");
    assert_eq!(
        head.run_id.as_deref(),
        Some(format!("r_{head_id}").as_str()),
        "the head's run_id is r_<head id>: {:?} vs expected r_{head_id}",
        head.run_id
    );
    assert_eq!(head.variant, 1, "the head is variant 1 under the notice");
    assert_eq!(head.parent_message_id.as_deref(), Some(mf.node_id.as_str()), "the head hangs off the notice");
    assert_eq!(head.role, "assistant", "the head is assistant");
    assert!(!tree.provisional(&head_id), "the head is not provisional");

    let u_bvcv =
        tree.branch_viewed_child_variant.get(&mf.u_id).copied().expect("the U carries a bvcv entry after the branch");
    assert_eq!(u_bvcv, 2, "the U's stored bvcv points at the notice (variant 2) after the branch");
}

#[tokio::test]
async fn branch_rolls_back_the_stale_provisional_notice_on_stop() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "provisional_node").await;

    let mut mf = start_mid_flight_stale_branch(&client, &conv_id, &base_url).await;

    let provisional_count: i64 = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM conversation_messages WHERE conversation_id = ? AND provisional = 1",
        conv_id
    )
    .fetch_one(&pool)
    .await
    .expect("the provisional count query runs");
    assert_eq!(
        provisional_count, 1,
        "the STALE shape persists exactly one provisional row (the notice) at run start: {conv_id}"
    );

    stop_mid_flight_branch(&client, &base_url, &conv_id, &mut mf).await;

    let remaining: i64 = sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ?", &mf.node_id)
        .fetch_one(&pool)
        .await
        .expect("the remaining-count query runs");
    assert_eq!(remaining, 0, "the provisional notice is deleted after the rollback: {node_id}", node_id = mf.node_id);

    let u_bvcv: i64 =
        sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?", &mf.u_id)
            .fetch_one(&pool)
            .await
            .expect("the U's bvcv query runs");
    assert_eq!(u_bvcv, 1, "the U's stored bvcv clamps to the max survivor (1) after the rollback: {u_bvcv}");

    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("user").len(), 1, "U is committed");
    assert_eq!(
        tree.ids_by_role("assistant").len(),
        1,
        "only the chat head A is committed (the notice was rolled back, the head was never inserted)"
    );
    assert_eq!(tree.ids_by_role("synthetic").len(), 0, "no synthetic row (the provisional notice was rolled back)");
}
