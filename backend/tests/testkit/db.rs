//! Database utilities for integration tests.
//!
//! Provides the sentinel-conversation lifecycle helper: idempotent cleanup
//! of `TEST_CONVERSATION_ID` rows. The live precondition is
//! [`Forest::assert_clean`](crate::testkit::ForestGrow::assert_clean) — it
//! counts the sentinel rows, panics terminal on stale data, and sweeps via
//! this helper only when the DB is already clean. [`Forest::Drop`] handles
//! post-test cleanup.

use std::str::FromStr;

use sqlx::{sqlite::SqliteConnectOptions, SqlitePool};

use super::TEST_CONVERSATION_ID;

// ── Helpers ────────────────────────────────────────────────────────────

/// Open a connection to the production database.
///
/// Reads `DATABASE_URL` from `backend/.env` (loaded via `dotenvy`).
/// Falls back to `sqlite:../data/job_detective.db` when the `.env`
/// is absent and the env var is unset.
pub async fn get_db_pool() -> SqlitePool {
    let database_url = super::load_db_url();
    SqlitePool::connect_with(
        SqliteConnectOptions::from_str(&database_url)
            .expect("invalid database URL")
            .foreign_keys(true),
    )
    .await
    .expect("failed to connect to production database for integration tests")
}

/// Idempotent cleanup: delete any existing test conversation rows.
///
/// The live precondition is [`assert_clean`](crate::testkit::ForestGrow::assert_clean),
/// which counts the sentinel `TEST_CONVERSATION_ID` rows and panics terminal
/// on stale data; it sweeps via this helper only when the DB is already clean.
pub async fn cleanup_test_conversation(pool: &SqlitePool) {
    // Delete any stale messages first (foreign key may prevent deleting
    // the conversation row while messages reference it).
    let _ = sqlx::query!(
        "DELETE FROM conversation_messages WHERE conversation_id = ?",
        TEST_CONVERSATION_ID
    )
    .execute(pool)
    .await;
    let _ = sqlx::query!(
        "DELETE FROM conversations WHERE id = ?",
        TEST_CONVERSATION_ID
    )
    .execute(pool)
    .await;
}

