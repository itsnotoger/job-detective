//! Database utilities for integration tests.
//!
//! Provides test conversation lifecycle helpers: idempotent cleanup
//! and setup. Pre-test assertions catch stale data; [`Forest::Drop`]
//! handles post-test cleanup.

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

/// Assert that no stale test conversation row exists in the database.
///
/// This is the **precondition** for every integration test: the DB must
/// be clean before a test starts. If a stale row is found the test **panics**
/// — silent cleanup would hide test pollution from earlier tests.
#[allow(dead_code)]
pub async fn assert_test_conversation_absent(pool: &SqlitePool) {
    let count = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM conversations WHERE id = ?",
        TEST_CONVERSATION_ID
    )
    .fetch_one(pool)
    .await
    .expect("read conversation count");

    if count > 0 {
        // Fetch message count for a more helpful panic message.
        let msg_count = sqlx::query_scalar!(
            "SELECT COUNT(*) FROM conversation_messages WHERE conversation_id = ?",
            TEST_CONVERSATION_ID
        )
        .fetch_one(pool)
        .await
        .expect("read message count") as i64;

        panic!(
            "precondition failed: stale test conversation found in DB ({} message{}).\n\
             A previous test did not clean up properly — check its Forest::Drop cleanup.\n\
             conversation_id: {}\n\
             messages in DB: {}",
            count,
            if msg_count == 1 { "" } else { "s" },
            TEST_CONVERSATION_ID,
            msg_count,
        );
    }
}

/// Idempotent cleanup: delete any existing test conversation rows.
///
/// Integration tests use [`assert_test_conversation_absent`] as their
/// precondition — cleanup is handled by [`Forest::drop`](crate::testkit::Forest::drop).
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

