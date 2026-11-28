//! Provisional node: a branch run's not-yet-answered node, persisted at run
//! start (see `branching.rs`) and flagged `provisional`. A quiet run stores
//! the head slot itself (a pre-generated head id, empty content, a known
//! stop reason); a stale run stores the branch-flow notice slot (final
//! content, a pre-generated notice id). The run's `persist_head` then
//! PROMOTES the row (clears the flag, fills the final fields); a failed or
//! stopped run that never promoted it is rolled back here: the row is
//! deleted and the branch point's stored bvcv re-packed, in one transaction.
//!
//! Rollback re-packs the branch point's bvcv to the SOURCE sibling — NOT the
//! max surviving sibling (deliberately unlike the clamp-to-max in
//! apps::messages::delete_message): the source is persisted on the
//! provisional row at run start (cleared at promotion) so rollback can run
//! from the DB alone. A stored value pointing at a surviving child is left
//! alone.
//!
//! Two rollback callers: the run task on its stopped/error exit paths,
//! BEFORE the terminal line (deterministic ordering: a post-terminal sync
//! sees the rolled-back tree), and [`GenerationGuard`]'s drop
//! (`crate::generation`) as a backstop for exits the run task does not go
//! through (panics).
//!
//! [`sweep_provisional_nodes`] runs at startup (main.rs): a backend crash
//! leaves provisional rows behind, each rolled back in its own transaction
//! (per-row failures are error-logged; the backend starts regardless).

use sqlx::sqlite::SqlitePool;
use std::collections::HashMap;
use std::sync::Arc;

use super::bvcv::BvcvRow;
use crate::content::ContentBlock;
use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::models::ApiConversationMessage;

/// Persist the branch run's provisional node at run start (quiet/stale split: see module docs).
///
/// `source_variant`: the source sibling the user viewed before the branch —
/// taken from the payload's bvcv (authoritative: the stored bvcv lags
/// client-only navigation). Persisted transiently so rollback can re-pack
/// from the DB alone.
///
/// `post_op`: the full payload bvcv (the client's dense navigation state).
/// Persisted at run start, matching the chat path (`persist_chat_unit0`):
/// edit ops persist the tracked navigation to the DB as a side effect (the
/// testkit relies on this). The branch point's entry here (the source
/// sibling) is overwritten by the re-point below (the new provisional
/// variant).
///
/// Caller contract (branching.rs): the generation is registered in the
/// registry BEFORE this call, so a 409 can never leave an unowned row; any
/// failure here MUST remove the registry entry (the caller does).
#[allow(clippy::too_many_arguments)]
pub async fn persist_branch_provisional_node(
    state: &Arc<AppState>,
    branch_point_id: &str,
    conversation_id: &str,
    provisional_node_id: &str,
    run_id: &str,
    notice: Option<&Vec<ContentBlock>>,
    source_variant: i64,
    post_op: &HashMap<String, i64>,
) -> AppResult<(i64, ApiConversationMessage)> {
    let mut tx = state.db.begin().await?;
    let max_variant: i64 = sqlx::query_scalar!(
        "SELECT COALESCE(MAX(variant), 0) FROM conversation_messages WHERE parent_message_id = ?",
        branch_point_id
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;
    let next_variant = max_variant + 1;
    if let Some(nb) = notice {
        sqlx::query!(
            "INSERT INTO conversation_messages (id, conversation_id, role, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason, provisional, source_variant)
             VALUES (?, ?, 'synthetic', ?, ?, ?, 0, NULL, 1, ?)",
            provisional_node_id,
            conversation_id,
            branch_point_id,
            next_variant,
            run_id,
            source_variant
        )
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;
        crate::content::insert_content_blocks(&mut tx, provisional_node_id, nb, None).await?;
    } else {
        // A quiet run stores the head slot with no content blocks yet — the
        // assistant node's blocks are written at promotion (persist_head).
        sqlx::query!(
            "INSERT INTO conversation_messages (id, conversation_id, role, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason, provisional, source_variant)
             VALUES (?, ?, 'assistant', ?, ?, ?, 0, 'end_turn', 1, ?)",
            provisional_node_id,
            conversation_id,
            branch_point_id,
            next_variant,
            run_id,
            source_variant
        )
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;
    }
    // Persist the full payload bvcv (the client's dense navigation state) at
    // run start, matching the chat path (persist_chat_unit0): edit ops persist
    // the tracked navigation as a side effect. The branch point's entry here
    // (the source sibling) is overwritten by the re-point below.
    for (id, variant) in post_op {
        sqlx::query!(
            "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ? AND conversation_id = ?",
            variant,
            id,
            conversation_id
        )
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;
    }
    // Repoint the branch point's bvcv to the provisional so the viewed child
    // is the new branch from run start (the frontend adopts it from the
    // status line).
    sqlx::query!(
        "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ? AND conversation_id = ?",
        next_variant,
        branch_point_id,
        conversation_id
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;
    crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
    // Bump the node revision too: the provisional node is a newly created
    // node committing here (a later promotion bumps it again; the rollback
    // path deletes it and must not bump).
    crate::db::bump_node_revision(&mut tx, provisional_node_id).await?;
    tx.commit().await.map_err(AppError::DatabaseError)?;
    // Fetch the committed row via fetch_relay_row AFTER the commit (it reads
    // from the pool, not this tx, so it needs the committed row).
    let row = super::tool_loop::fetch_relay_row(state, provisional_node_id).await?;
    Ok((next_variant, row))
}

/// Roll back one provisional node: delete it (iff still provisional) and
/// re-pack the branch point's bvcv (see module docs), in one transaction.
/// No-ops when already rolled back or already promoted.
pub async fn rollback_provisional_node(pool: &SqlitePool, conversation_id: &str, node_id: &str) -> AppResult<()> {
    let mut tx = pool.begin().await.map_err(AppError::DatabaseError)?;
    let row = sqlx::query!(
        "SELECT id, variant, parent_message_id, provisional, source_variant FROM conversation_messages WHERE id = ? AND conversation_id = ?",
        node_id,
        conversation_id
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;
    match row {
        None => {
            tx.commit().await.map_err(AppError::DatabaseError)?;
            return Ok(());
        }
        Some(r) if !r.provisional => {
            tx.commit().await.map_err(AppError::DatabaseError)?;
            return Ok(());
        }
        Some(r) => {
            let branch_point_id = r.parent_message_id.as_ref().ok_or_else(|| {
                AppError::InternalError(anyhow::anyhow!(
                    "provisional node {node_id} has no parent_message_id (corruption — a provisional row is always a branch-point child)"
                ))
            })?;
            // Re-pack to the SOURCE sibling (invariant: source_variant IS NOT
            // NULL ⟺ provisional = 1). A NULL is a loud violation, no fallback:
            // rollback runs from the DB alone (startup sweep, drop-guard
            // backstop) — no client state to fall back on.
            let source_variant = r.source_variant.ok_or_else(|| {
                AppError::InternalError(anyhow::anyhow!(
                    "provisional node {node_id} has source_variant NULL while provisional (invariant violation: source_variant IS NOT NULL ⟺ provisional = 1)"
                ))
            })?;
            sqlx::query!("DELETE FROM conversation_messages WHERE id = ?", node_id)
                .execute(&mut *tx)
                .await
                .map_err(AppError::DatabaseError)?;
            let stored: i64 = sqlx::query_scalar!(
                "SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ? AND conversation_id = ?",
                branch_point_id,
                conversation_id
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(AppError::DatabaseError)?;
            if stored == r.variant {
                sqlx::query!(
                    "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ? AND conversation_id = ?",
                    source_variant,
                    branch_point_id,
                    conversation_id
                )
                .execute(&mut *tx)
                .await
                .map_err(AppError::DatabaseError)?;
            }
            crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
            tx.commit().await.map_err(AppError::DatabaseError)?;
        }
    }
    Ok(())
}

/// Startup sweep (main.rs): a backend crash leaves provisional rows behind,
/// so roll each back in its OWN transaction (one crash must not wedge the
/// others); a per-row failure is error-logged and the sweep continues.
/// Returns the count rolled back.
pub async fn sweep_provisional_nodes(pool: &SqlitePool) -> AppResult<usize> {
    let rows = sqlx::query!("SELECT id, conversation_id FROM conversation_messages WHERE provisional = 1")
        .fetch_all(pool)
        .await
        .map_err(AppError::DatabaseError)?;
    let mut count = 0;
    for row in rows {
        match rollback_provisional_node(pool, &row.conversation_id, &row.id).await {
            Ok(()) => count += 1,
            Err(e) => tracing::error!(
                "provisional sweep: failed to roll back node {} (conversation {}): {e}",
                row.id,
                row.conversation_id
            ),
        }
    }
    Ok(count)
}

/// The id of the provisional node among `path_ids` (validator rows, bvcv.rs)
/// — `None` when the path touches none. A provisional row is ALWAYS a leaf
/// until promoted (nothing can hang below it), so callers check only the ids
/// they act on: branch — target head + viewed path; fork and continue (form
/// b) — the selected path; continue (form a) — the head/leaf directly.
pub fn find_provisional(rows: &[BvcvRow], path_ids: &[&str]) -> Option<String> {
    let set: std::collections::HashSet<&str> = path_ids.iter().copied().collect();
    rows.iter().find(|r| r.provisional && set.contains(r.id.as_str())).map(|r| r.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    async fn test_pool() -> SqlitePool {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("in-memory pool connects");
        sqlx::query(
            "CREATE TABLE conversations (id TEXT PRIMARY KEY, title TEXT NOT NULL, model_id TEXT, last_seen_revision INTEGER NOT NULL DEFAULT 0, revision INTEGER NOT NULL DEFAULT 0, updated_at TEXT)",
        )
        .execute(&pool)
        .await
        .expect("conversations table creates");
        sqlx::query(
            "CREATE TABLE conversation_messages (
                id TEXT PRIMARY KEY,
                conversation_id TEXT NOT NULL,
                role TEXT NOT NULL,
                content TEXT NOT NULL,
                created_at TEXT,
                parent_message_id TEXT,
                variant INTEGER NOT NULL,
                run_id TEXT,
                stop_reason TEXT,
                provisional BOOLEAN NOT NULL DEFAULT 0,
                branch_viewed_child_variant INTEGER NOT NULL DEFAULT 1,
                source_variant INTEGER NULL,
                UNIQUE (parent_message_id, variant)
            )",
        )
        .execute(&pool)
        .await
        .expect("conversation_messages table creates");
        pool
    }

    #[tokio::test]
    async fn rollback_m_zero_drops_the_branch_point_key() {
        let pool = test_pool().await;
        sqlx::query("INSERT INTO conversations (id, title, model_id) VALUES ('c', 't', 'mock')")
            .execute(&pool)
            .await
            .expect("conversation inserts");
        sqlx::query(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, variant, branch_viewed_child_variant, provisional)
             VALUES ('u', 'c', 'user', '[]', 0, 1, 0)",
        )
        .execute(&pool)
        .await
        .expect("U inserts");
        sqlx::query(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, parent_message_id, variant, run_id, stop_reason, branch_viewed_child_variant, provisional, source_variant)
             VALUES ('p', 'c', 'assistant', '[]', 'u', 1, 'r_p', 'end_turn', 0, 1, 0)",
        )
        .execute(&pool)
        .await
        .expect("provisional inserts");
        rollback_provisional_node(&pool, "c", "p").await.expect("the rollback succeeds");
        let gone: Option<String> = sqlx::query_scalar!("SELECT id FROM conversation_messages WHERE id = 'p'")
            .fetch_optional(&pool)
            .await
            .expect("query runs");
        assert!(gone.is_none(), "the provisional row is deleted");
        let bvcv: i64 =
            sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = 'u'")
                .fetch_one(&pool)
                .await
                .expect("query runs");
        assert_eq!(bvcv, 0, "the branch point's bvcv re-packs to the source (0 — a leaf before the branch)");
    }

    #[tokio::test]
    async fn rollback_repacks_to_the_source_not_the_max_survivor() {
        let pool = test_pool().await;
        sqlx::query("INSERT INTO conversations (id, title, model_id) VALUES ('c', 't', 'mock')")
            .execute(&pool)
            .await
            .expect("conversation inserts");
        sqlx::query(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, variant, branch_viewed_child_variant, provisional)
             VALUES ('u', 'c', 'user', '[]', 0, 3, 0)",
        )
        .execute(&pool)
        .await
        .expect("U inserts");
        sqlx::query(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, parent_message_id, variant, run_id, stop_reason, branch_viewed_child_variant, provisional)
             VALUES ('a1', 'c', 'assistant', '[]', 'u', 1, 'r_a1', 'end_turn', 0, 0)",
        )
        .execute(&pool)
        .await
        .expect("source child (a1) inserts");
        sqlx::query(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, parent_message_id, variant, run_id, stop_reason, branch_viewed_child_variant, provisional)
             VALUES ('a2', 'c', 'assistant', '[]', 'u', 2, 'r_a2', 'end_turn', 0, 0)",
        )
        .execute(&pool)
        .await
        .expect("max-survivor child (a2) inserts");
        sqlx::query(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, parent_message_id, variant, run_id, stop_reason, branch_viewed_child_variant, provisional, source_variant)
             VALUES ('p', 'c', 'assistant', '[]', 'u', 3, 'r_p', 'end_turn', 0, 1, 1)",
        )
        .execute(&pool)
        .await
        .expect("provisional inserts");
        rollback_provisional_node(&pool, "c", "p").await.expect("the rollback succeeds");
        let bvcv: i64 =
            sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = 'u'")
                .fetch_one(&pool)
                .await
                .expect("query runs");
        assert_eq!(bvcv, 1, "the viewed child (deleted) re-packs to the SOURCE (1), not the max survivor (2)");
        let a1: Option<String> = sqlx::query_scalar!("SELECT id FROM conversation_messages WHERE id = 'a1'")
            .fetch_optional(&pool)
            .await
            .expect("query runs");
        let a2: Option<String> = sqlx::query_scalar!("SELECT id FROM conversation_messages WHERE id = 'a2'")
            .fetch_optional(&pool)
            .await
            .expect("query runs");
        assert!(a1.is_some() && a2.is_some(), "both surviving children are untouched");
    }

    #[tokio::test]
    async fn rollback_is_a_no_op_when_the_node_was_promoted() {
        let pool = test_pool().await;
        sqlx::query("INSERT INTO conversations (id, title, model_id) VALUES ('c', 't', 'mock')")
            .execute(&pool)
            .await
            .expect("conversation inserts");
        sqlx::query(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, variant, branch_viewed_child_variant, provisional)
             VALUES ('u', 'c', 'user', '[]', 0, 1, 0)",
        )
        .execute(&pool)
        .await
        .expect("U inserts");
        sqlx::query(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, parent_message_id, variant, run_id, stop_reason, branch_viewed_child_variant, provisional)
             VALUES ('p', 'c', 'assistant', '[\"hi\"]', 'u', 1, 'r_p', 'end_turn', 0, 0)",
        )
        .execute(&pool)
        .await
        .expect("promoted row inserts (provisional cleared)");
        rollback_provisional_node(&pool, "c", "p").await.expect("the rollback succeeds");
        let row: Option<String> = sqlx::query_scalar!("SELECT id FROM conversation_messages WHERE id = 'p'")
            .fetch_optional(&pool)
            .await
            .expect("query runs");
        assert!(row.is_some(), "the promoted row survives the rollback");
        let bvcv: i64 =
            sqlx::query_scalar!("SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = 'u'")
                .fetch_one(&pool)
                .await
                .expect("query runs");
        assert_eq!(bvcv, 1, "the branch point's bvcv is untouched");
    }

    #[tokio::test]
    async fn sweep_rolls_back_every_leftover_row() {
        let pool = test_pool().await;
        assert_eq!(sweep_provisional_nodes(&pool).await.expect("sweep runs"), 0, "a clean DB rolls back nothing");
        for (id, conv) in [("p1", "c1"), ("p2", "c2")] {
            sqlx::query("INSERT INTO conversations (id, title, model_id) VALUES (?, 't', 'mock')")
                .bind(conv)
                .execute(&pool)
                .await
                .expect("conversation inserts");
            sqlx::query(
                "INSERT INTO conversation_messages (id, conversation_id, role, content, variant, branch_viewed_child_variant, provisional)
                 VALUES (?, ?, 'user', '[]', 0, 1, 0)",
            )
            .bind(format!("u{conv}"))
            .bind(conv)
            .execute(&pool)
            .await
            .expect("U inserts");
            sqlx::query(
                "INSERT INTO conversation_messages (id, conversation_id, role, content, parent_message_id, variant, run_id, stop_reason, branch_viewed_child_variant, provisional, source_variant)
                 VALUES (?, ?, 'assistant', '[]', ?, 1, ?, 'end_turn', 0, 1, 0)",
            )
            .bind(id)
            .bind(conv)
            .bind(format!("u{conv}"))
            .bind(format!("r_{id}"))
            .execute(&pool)
            .await
            .expect("provisional inserts");
        }
        assert_eq!(sweep_provisional_nodes(&pool).await.expect("sweep runs"), 2, "both leftovers are rolled back");
        let leftovers: i64 = sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE provisional = 1")
            .fetch_one(&pool)
            .await
            .expect("query runs");
        assert_eq!(leftovers, 0, "no provisional rows remain");
    }
}
