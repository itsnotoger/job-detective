//! The STALE provisional shape (plan 0123 Inc 5, S7): the stale branch's
//! `status` line carries the branch-flow staleness notice flagged provisional
//! with a self-referencing `run_id`; promotion re-points the notice and
//! inserts the head; a stop rolls the notice back.
use super::*;
use crate::testkit::seed_conversation;

/// A STALE branch's `status`/`started` line carries the BRANCH-FLOW NOTICE (the
/// STALE provisional shape) — and, under plan 0123 Inc 5 (S7), the notice's
/// `run_id` is SELF-REFERENCING (`r_<its own id>`), not the not-yet-born
/// head's run id. The uniform invariant: a provisional node's `run_id` always
/// names an EXISTING row — itself. The final (post-promotion) data is
/// byte-identical to the pre-S7 shape (the head's row and the re-pointed
/// notice's row are the same); S7 changes only the provisional window's value.
#[tokio::test]
async fn branch_status_line_carries_the_stale_provisional_notice_with_self_run_id() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = seed_conversation(&pool, "provisional_node").await;
    let mut guard = ConvGuard::new();
    guard.track(&conv_id);

    // Mid-flight: the provisional node is the BRANCH-FLOW NOTICE (the STALE
    // shape), persisted at run start and carried on the status/started line.
    let mut mf = start_mid_flight_stale_branch(&client, &conv_id, &base_url).await;

    // The S7 invariant: the provisional notice's run_id is SELF-REFERENCING
    // (r_<its own id>), not a not-yet-born head's run id. (The quiet shape's
    // provisional head ALSO satisfies this — r_<own id> == r_<head id> there,
    // because the provisional node IS the head.)
    assert_eq!(
        mf.run_id,
        format!("r_{}", mf.node_id),
        "the provisional notice's run_id is SELF-REFERENCING (r_<own id>, plan 0123 Inc 5 S7), not a not-yet-born head: {run_id} vs {node_id}",
        run_id = mf.run_id,
        node_id = mf.node_id
    );

    // The STALE provisional node is the BRANCH-FLOW NOTICE (role synthetic),
    // hanging off the U (the branch point) at the next dense variant (2) —
    // distinct from the quiet shape (where the provisional node is the head,
    // role assistant, directly under the U).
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

    // The notice is provisional (flag set) mid-flight.
    let provisional_count: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ? AND provisional = 1", &mf.node_id)
            .fetch_one(&pool)
            .await
            .expect("the provisional count query runs");
    assert_eq!(provisional_count, 1, "the provisional notice is flagged mid-flight: {node_id}", node_id = mf.node_id);

    // Cleanup: stop the in-flight branch (rolls the provisional notice back).
    stop_mid_flight_branch(&client, &base_url, &conv_id, &mut mf).await;
}

/// A STALE branch's COMPLETION: the run's `persist_head` (STALE promotion arm,
/// same transaction) clears the provisional NOTICE's flag, RE-POINTS its
/// `run_id` from `r_<own id>` (the S7 self-referencing value) to `r_<head id>`,
/// and INSERTS the head under the notice at variant 1. The final shape is the
/// canonical STALE shape (byte-identical to pre-S7):
///
///   U (v0) → A_old (v1), notice (v2, run_id r_<head id>, provisional 0)
///   notice → A_new (v1, run_id r_<head id>).
///
/// The relayed lines (after the already-read status line): the re-pointed
/// notice (seq 2), the head (seq 3), the type-less final (seq 4) — 4 lines
/// total (the STALE relay carries the notice as a separate line, unlike the
/// quiet 3-line relay).
#[tokio::test]
async fn branch_promotes_the_stale_notice_repointing_run_id_and_inserting_the_head() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = seed_conversation(&pool, "provisional_node").await;
    let mut guard = ConvGuard::new();
    guard.track(&conv_id);

    // Mid-flight: the provisional NOTICE (the STALE shape), run_id SELF
    // (r_<own id>).
    let mut mf = start_mid_flight_stale_branch(&client, &conv_id, &base_url).await;
    assert_eq!(
        mf.run_id,
        format!("r_{}", mf.node_id),
        "mid-flight the notice's run_id is SELF-REFERENCING: {run_id} vs {node_id}",
        run_id = mf.run_id,
        node_id = mf.node_id
    );

    // Let the branch complete (the [MOCK_HANG] LLM window ends). The STALE
    // promotion arm (same tx) re-points the notice's run_id to r_<head id> and
    // inserts the head under the notice at variant 1. The relayed lines (after
    // the already-read status line): the re-pointed notice, the head, the
    // type-less final.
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

    // The canonical STALE shape (byte-identical to pre-S7):
    //   notice: run_id RE-POINTED to r_<head id> (was r_<own id>), provisional
    //     cleared, still under the U at variant 2, still synthetic.
    let notice_run_id: Option<String> =
        sqlx::query_scalar!("SELECT run_id FROM conversation_messages WHERE id = ?", &mf.node_id)
            .fetch_one(&pool)
            .await
            .expect("the notice exists after promotion");
    assert_eq!(
        notice_run_id.as_deref(),
        Some(format!("r_{head_id}").as_str()),
        "the notice's run_id is RE-POINTED to r_<head id> (was SELF r_<own id>): {run_id:?} vs expected r_{head_id}",
        run_id = notice_run_id
    );
    let notice_variant: i64 =
        sqlx::query_scalar!("SELECT variant FROM conversation_messages WHERE id = ?", &mf.node_id)
            .fetch_one(&pool)
            .await
            .expect("the notice exists after promotion");
    assert_eq!(notice_variant, 2, "the notice is variant 2 under the U: {notice_variant}");
    let notice_parent: Option<String> =
        sqlx::query_scalar!("SELECT parent_message_id FROM conversation_messages WHERE id = ?", &mf.node_id)
            .fetch_one(&pool)
            .await
            .expect("the notice exists after promotion");
    assert_eq!(notice_parent.as_deref(), Some(mf.u_id.as_str()), "the notice still hangs off the U: {notice_parent:?}");
    let notice_role: String = sqlx::query_scalar!("SELECT role FROM conversation_messages WHERE id = ?", &mf.node_id)
        .fetch_one(&pool)
        .await
        .expect("the notice exists after promotion");
    assert_eq!(notice_role, "synthetic", "the notice is still synthetic: {notice_role}");
    let notice_provisional: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ? AND provisional = 1", &mf.node_id)
            .fetch_one(&pool)
            .await
            .expect("the notice's provisional count query runs");
    assert_eq!(
        notice_provisional,
        0,
        "the notice's provisional flag is cleared after promotion: {node_id}",
        node_id = mf.node_id
    );

    // The head is a FRESH node under the notice at variant 1, sharing the
    // re-pointed run id (both are members of the new run r_<head id>).
    let head_run_id: Option<String> =
        sqlx::query_scalar!("SELECT run_id FROM conversation_messages WHERE id = ?", &head_id)
            .fetch_one(&pool)
            .await
            .expect("the head exists after promotion");
    assert_eq!(
        head_run_id.as_deref(),
        Some(format!("r_{head_id}").as_str()),
        "the head's run_id is r_<head id>: {head_run_id:?} vs expected r_{head_id}"
    );
    let head_variant: i64 = sqlx::query_scalar!("SELECT variant FROM conversation_messages WHERE id = ?", &head_id)
        .fetch_one(&pool)
        .await
        .expect("the head exists after promotion");
    assert_eq!(head_variant, 1, "the head is variant 1 under the notice: {head_variant}");
    let head_parent: Option<String> =
        sqlx::query_scalar!("SELECT parent_message_id FROM conversation_messages WHERE id = ?", &head_id)
            .fetch_one(&pool)
            .await
            .expect("the head exists after promotion");
    assert_eq!(
        head_parent.as_deref(),
        Some(mf.node_id.as_str()),
        "the head hangs off the notice: {head_parent:?} vs {node_id}",
        node_id = mf.node_id
    );
    let head_role: String = sqlx::query_scalar!("SELECT role FROM conversation_messages WHERE id = ?", &head_id)
        .fetch_one(&pool)
        .await
        .expect("the head exists after promotion");
    assert_eq!(head_role, "assistant", "the head is assistant: {head_role}");
    let head_provisional: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ? AND provisional = 1", &head_id)
            .fetch_one(&pool)
            .await
            .expect("the head's provisional count query runs");
    assert_eq!(head_provisional, 0, "the head is not provisional: {head_id}");

    // The U's stored bvcv is re-pointed to the notice's variant (2) — the new
    // branch's topmost child (the notice), so the view follows the new branch.
    let u_bvcv: i64 =
        sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?", &mf.u_id)
            .fetch_one(&pool)
            .await
            .expect("the U's bvcv query runs");
    assert_eq!(u_bvcv, 2, "the U's stored bvcv points at the notice (variant 2) after the branch: {u_bvcv}");
}

/// A stop landing in a STALE branch's mid-flight LLM window rolls the
/// provisional NOTICE back: the single row is DELETED (the head was never
/// inserted — it is a separate row, born only at promotion), the branch
/// point's (the U's) stored bvcv clamps to the max surviving child (the chat
/// head A at variant 1), and the net node count is unchanged — a provisional
/// that never promoted leaves no residue (the one-row rollback).
#[tokio::test]
async fn branch_rolls_back_the_stale_provisional_notice_on_stop() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = seed_conversation(&pool, "provisional_node").await;
    let mut guard = ConvGuard::new();
    guard.track(&conv_id);

    // Mid-flight: the provisional NOTICE (the STALE shape) is persisted but not
    // yet promoted (the branch's LLM is in its [MOCK_HANG] 3s window).
    let mut mf = start_mid_flight_stale_branch(&client, &conv_id, &base_url).await;

    // The provisional notice is the ONLY provisional row in the conversation
    // (the STALE shape persists just the notice at run start; the head is a
    // separate row, not yet inserted).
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

    // Stop the in-flight branch: the run task's Stopped arm rolls the
    // provisional NOTICE back (deletes the single row + re-packs the U's bvcv)
    // BEFORE the terminal `stopped` line.
    stop_mid_flight_branch(&client, &base_url, &conv_id, &mut mf).await;

    // The rollback DELETED the single provisional notice row (it never
    // promoted; the head was never inserted).
    let remaining: i64 = sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE id = ?", &mf.node_id)
        .fetch_one(&pool)
        .await
        .expect("the remaining-count query runs");
    assert_eq!(remaining, 0, "the provisional notice is deleted after the rollback: {node_id}", node_id = mf.node_id);

    // The branch point's (the U's) stored bvcv is CLAMPED to the max surviving
    // child: at run start it was re-pointed to the notice's variant (2); the
    // rollback re-packs it to the max survivor (the chat head A at 1).
    let u_bvcv: i64 =
        sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?", &mf.u_id)
            .fetch_one(&pool)
            .await
            .expect("the U's bvcv query runs");
    assert_eq!(u_bvcv, 1, "the U's stored bvcv clamps to the max survivor (1) after the rollback: {u_bvcv}");

    // The net node count is UNCHANGED by the stopped stale branch (the rollback
    // deletes the notice; the head was never inserted): U (v0) + the chat head
    // A (v1) = 2 nodes. No synthetic row (the notice was rolled back).
    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("user").len(), 1, "U is committed");
    assert_eq!(
        tree.ids_by_role("assistant").len(),
        1,
        "only the chat head A is committed (the notice was rolled back, the head was never inserted)"
    );
    assert_eq!(tree.ids_by_role("synthetic").len(), 0, "no synthetic row (the provisional notice was rolled back)");
}
