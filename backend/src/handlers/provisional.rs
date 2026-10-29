//! Plan 0123 Inc 4 (Option B) — the backend-owned provisional node.
//!
//! A branch run persists its not-yet-answered node at RUN START (see
//! `branching.rs`), flagged `provisional`: a quiet run stores the head slot
//! itself (a pre-generated head id, empty content, a known stop reason); a
//! stale run stores the branch-flow notice slot (final content, a
//! pre-generated notice id). The run's `persist_head` then PROMOTES the row
//! (clears the flag, fills the final fields); a failed or stopped run that
//! never promoted it is rolled back here: the row is deleted and the branch
//! point's stored bvcv re-packed, in one transaction.
//!
//! Rollback re-pack (the clamp rule, as in `apps::messages::delete_message`):
//! the provisional row is always the MAX variant under its branch point (it
//! was created at `max + 1`, and nothing else can create children under the
//! branch point while the run owns the node — a provisional row is a leaf
//! until promoted), so deleting it needs no renumbering: if the branch
//! point's stored bvcv points at the deleted variant, it is clamped to the
//! max surviving variant (0 = the key drops when no child survives). A stored
//! value pointing at a surviving child is left alone.
//!
//! Two rollback callers:
//! - the run task, on its stopped / error exit paths, BEFORE the terminal
//!   line (deterministic ordering: a post-terminal sync sees the rolled-back
//!   tree) — a no-op when the node was already promoted;
//! - [`GenerationGuard`]'s drop (`crate::generation`), as a backstop for
//!   exits the run task does not go through (panics).
//!
//! [`sweep_provisional_nodes`] runs at startup (main.rs): a backend crash
//! leaves provisional rows behind, each rolled back in its own transaction
//! (per-row failures are error-logged; the backend starts regardless).

use sqlx::sqlite::SqlitePool;
use std::sync::Arc;

use super::bvcv::BvcvRow;
use crate::content::{encode_content, ContentBlock};
use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::models::ApiConversationMessage;

/// Persist a branch run's provisional node at RUN START (see the module
/// docs): compute the next dense variant under `branch_point_id`, insert the
/// provisional row — quiet: the head slot itself (`provisional_node_id` is
/// the pre-generated head id, empty content, a known stop reason the
/// role-based CHECK requires); stale: the branch-flow notice slot (final
/// `notice` content, `provisional_node_id` a pre-generated notice id, a run
/// member carrying the new run's `run_id`) — repoint the branch point's
/// stored bvcv to it, bump the content markers, commit, then fetch the
/// committed row (the load shape — the status line's node payload). Returns
/// the variant and the committed row.
///
/// Caller contract (branching.rs): the generation is registered in the
/// registry BEFORE this call, so a 409 can never leave an unowned row; any
/// failure here MUST remove the registry entry (the caller does).
pub async fn persist_branch_provisional_node(
    state: &Arc<AppState>,
    branch_point_id: &str,
    conversation_id: &str,
    provisional_node_id: &str,
    run_id: &str,
    notice: Option<&Vec<ContentBlock>>,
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
        // Stale: the provisional row is the branch-flow notice (a run MEMBER,
        // plan 0078 F4 — final content and run_id from run start).
        let content = encode_content(nb)?;
        sqlx::query!(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason, provisional)
             VALUES (?, ?, 'synthetic', ?, 'text', ?, ?, ?, 0, NULL, 1)",
            provisional_node_id,
            conversation_id,
            content,
            branch_point_id,
            next_variant,
            run_id
        )
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;
    } else {
        // Quiet: the provisional row IS the head slot (an empty assistant row
        // with a known stop reason — promotion fills the real content).
        let content = encode_content(&[])?;
        sqlx::query!(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason, provisional)
             VALUES (?, ?, 'assistant', ?, 'text', ?, ?, ?, 0, 'end_turn', 1)",
            provisional_node_id,
            conversation_id,
            content,
            branch_point_id,
            next_variant,
            run_id
        )
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;
    }
    // Repoint the branch point's stored bvcv to the new branch's topmost
    // child (the provisional node) — the view follows the new branch from run
    // start (the frontend adopts the node from the status line).
    sqlx::query!(
        "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ? AND conversation_id = ?",
        next_variant,
        branch_point_id,
        conversation_id
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;
    // Content commit (plan 0111 Inc 3, D4).
    crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
    tx.commit().await.map_err(AppError::DatabaseError)?;
    // The committed row (the load shape), fetched AFTER the commit (D8).
    let row = super::tool_loop::fetch_relay_row(state, provisional_node_id).await?;
    Ok((next_variant, row))
}

/// Roll back one provisional node (see the module docs for the re-pack rule):
/// delete the row — iff it is still provisional — and re-pack its branch
/// point's stored bvcv, in one transaction. Idempotent no-ops: the row is
/// gone (already rolled back), or it was promoted (a normal exit).
pub async fn rollback_provisional_node(pool: &SqlitePool, conversation_id: &str, node_id: &str) -> AppResult<()> {
    let mut tx = pool.begin().await.map_err(AppError::DatabaseError)?;
    let row = sqlx::query!(
        "SELECT id, variant, parent_message_id, provisional FROM conversation_messages WHERE id = ? AND conversation_id = ?",
        node_id,
        conversation_id
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;
    match row {
        None => {
            // Already gone (a prior rollback) — nothing to do. Commit the
            // (read-only) transaction for a clean exit.
            tx.commit().await.map_err(AppError::DatabaseError)?;
            return Ok(());
        }
        Some(r) if !r.provisional => {
            // Promoted (the run's persist_head cleared the flag) — the normal
            // exit path; nothing to roll back.
            tx.commit().await.map_err(AppError::DatabaseError)?;
            return Ok(());
        }
        Some(r) => {
            let branch_point_id = r.parent_message_id.as_ref().ok_or_else(|| {
                AppError::InternalError(anyhow::anyhow!(
                    "provisional node {node_id} has no parent_message_id (corruption — a provisional row is always a branch-point child)"
                ))
            })?;
            sqlx::query!("DELETE FROM conversation_messages WHERE id = ?", node_id)
                .execute(&mut *tx)
                .await
                .map_err(AppError::DatabaseError)?;
            // Re-pack the branch point's stored bvcv (the clamp rule, module
            // docs): only when it points at the deleted variant.
            let max_surviving: i64 = sqlx::query_scalar!(
                "SELECT COALESCE(MAX(variant), 0) FROM conversation_messages WHERE parent_message_id = ?",
                branch_point_id
            )
            .fetch_one(&mut *tx)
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
                    max_surviving,
                    branch_point_id,
                    conversation_id
                )
                .execute(&mut *tx)
                .await
                .map_err(AppError::DatabaseError)?;
            }
            // Content commit: the deletion is a content change (plan 0111
            // Inc 3, D4).
            crate::db::bump_conversation_content(&mut tx, conversation_id).await?;
            tx.commit().await.map_err(AppError::DatabaseError)?;
        }
    }
    Ok(())
}

/// Startup sweep (main.rs): roll back every leftover provisional row — the
/// residue of a backend crash mid-branch-run. Each row is rolled back in its
/// OWN transaction (one crash must not wedge the others); a per-row failure
/// is error-logged and the sweep continues. Returns the number of rows
/// rolled back.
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

/// Op guard (plan 0123 Inc 4): the id of the provisional node among
/// `path_ids`, looked up in the validator's rows (bvcv.rs) — `None` when the
/// path touches no provisional node. A provisional row is ALWAYS a leaf until
/// promoted (nothing can hang below it, and it cannot be an ancestor), so
/// callers only need to check the ids they actually act on: branch checks the
/// target head + the viewed path (root→branch point); fork and continue
/// (form b) check the selected path; continue (form a) checks the head and
/// leaf rows directly (its own fetches).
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
                content_type TEXT NOT NULL,
                created_at TEXT,
                parent_message_id TEXT,
                variant INTEGER NOT NULL,
                run_id TEXT,
                stop_reason TEXT,
                provisional BOOLEAN NOT NULL DEFAULT 0,
                branch_viewed_child_variant INTEGER NOT NULL DEFAULT 1,
                UNIQUE (parent_message_id, variant)
            )",
        )
        .execute(&pool)
        .await
        .expect("conversation_messages table creates");
        pool
    }

    /// The M == 0 case: a provisional row is the branch point's ONLY child;
    /// the rollback deletes it and the branch point's bvcv drops to 0 (the
    /// key).
    #[tokio::test]
    async fn rollback_m_zero_drops_the_branch_point_key() {
        let pool = test_pool().await;
        sqlx::query("INSERT INTO conversations (id, title, model_id) VALUES ('c', 't', 'mock')")
            .execute(&pool)
            .await
            .expect("conversation inserts");
        // A U node (the branch point) at variant 0, and a provisional child
        // at variant 1 — the branch point's bvcv points at it (run start).
        sqlx::query(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, variant, branch_viewed_child_variant, provisional)
             VALUES ('u', 'c', 'user', '[]', 'text', 0, 1, 0)",
        )
        .execute(&pool)
        .await
        .expect("U inserts");
        sqlx::query(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, stop_reason, branch_viewed_child_variant, provisional)
             VALUES ('p', 'c', 'assistant', '[]', 'text', 'u', 1, 'r_p', 'end_turn', 0, 1)",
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
        assert_eq!(bvcv, 0, "the branch point's bvcv drops to 0 (the key) when no child survives");
    }

    /// The clamp case: a provisional row (variant 2, the max) is deleted
    /// alongside a surviving child (variant 1); the branch point's bvcv
    /// (pointing at the deleted variant) clamps to 1.
    #[tokio::test]
    async fn rollback_clamps_the_viewed_child_to_the_max_survivor() {
        let pool = test_pool().await;
        sqlx::query("INSERT INTO conversations (id, title, model_id) VALUES ('c', 't', 'mock')")
            .execute(&pool)
            .await
            .expect("conversation inserts");
        sqlx::query(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, variant, branch_viewed_child_variant, provisional)
             VALUES ('u', 'c', 'user', '[]', 'text', 0, 2, 0)",
        )
        .execute(&pool)
        .await
        .expect("U inserts");
        sqlx::query(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, stop_reason, branch_viewed_child_variant, provisional)
             VALUES ('a1', 'c', 'assistant', '[]', 'text', 'u', 1, 'r_a1', 'end_turn', 0, 0)",
        )
        .execute(&pool)
        .await
        .expect("surviving child inserts");
        sqlx::query(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, stop_reason, branch_viewed_child_variant, provisional)
             VALUES ('p', 'c', 'assistant', '[]', 'text', 'u', 2, 'r_p', 'end_turn', 0, 1)",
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
        assert_eq!(bvcv, 1, "the viewed child (deleted) clamps to the max survivor");
        let survivor: Option<String> = sqlx::query_scalar!("SELECT id FROM conversation_messages WHERE id = 'a1'")
            .fetch_optional(&pool)
            .await
            .expect("query runs");
        assert!(survivor.is_some(), "the surviving child is untouched");
    }

    /// A promoted row (flag cleared) is a no-op: nothing is deleted, the
    /// bvcv is untouched.
    #[tokio::test]
    async fn rollback_is_a_no_op_when_the_node_was_promoted() {
        let pool = test_pool().await;
        sqlx::query("INSERT INTO conversations (id, title, model_id) VALUES ('c', 't', 'mock')")
            .execute(&pool)
            .await
            .expect("conversation inserts");
        sqlx::query(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, variant, branch_viewed_child_variant, provisional)
             VALUES ('u', 'c', 'user', '[]', 'text', 0, 1, 0)",
        )
        .execute(&pool)
        .await
        .expect("U inserts");
        sqlx::query(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, stop_reason, branch_viewed_child_variant, provisional)
             VALUES ('p', 'c', 'assistant', '[\"hi\"]', 'text', 'u', 1, 'r_p', 'end_turn', 0, 0)",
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

    /// The startup sweep rolls back every leftover provisional row (one tx
    /// per row) and reports the count; a clean DB reports 0.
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
                "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, variant, branch_viewed_child_variant, provisional)
                 VALUES (?, ?, 'user', '[]', 'text', 0, 1, 0)",
            )
            .bind(format!("u{conv}"))
            .bind(conv)
            .execute(&pool)
            .await
            .expect("U inserts");
            sqlx::query(
                "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, stop_reason, branch_viewed_child_variant, provisional)
                 VALUES (?, ?, 'assistant', '[]', 'text', ?, 1, ?, 'end_turn', 0, 1)",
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
