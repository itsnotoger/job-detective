//! Database utilities for integration tests.
//!
//! Provides test conversation lifecycle helpers: idempotent cleanup,
//! setup, and automatic cleanup via [`TestGuard`].

use sqlx::SqlitePool;

use super::TEST_CONVERSATION_ID;

// ── TestGuard ──────────────────────────────────────────────────────────

/// Automatically cleans up the test conversation row on drop.
///
/// Ensures DB cleanup regardless of whether the test panics or returns normally.
/// Only created after setup succeeds, so setup failures skip cleanup.
///
/// Constructs its own tokio runtime in `drop()` because the test's runtime is
/// already shut down by the time `Drop` fires during test teardown.
///
/// Currently reserved for explicit per-test lifecycle management.
/// Forest::Drop handles cleanup for all tests today.
#[allow(dead_code)]
pub struct TestGuard {
    pub database_url: String,
}

impl Drop for TestGuard {
    fn drop(&mut self) {
        let url = self.database_url.clone();
        let id = TEST_CONVERSATION_ID.to_string();
        // Drop fires inside the test's tokio runtime. Use a fresh OS thread
        // (not spawn_blocking — its thread shares the runtime context) so we
        // can safely create a new runtime and run async cleanup.
        let handle = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .expect("build tokio runtime for cleanup");
            let _result = rt.block_on(async {
                let pool = SqlitePool::connect(&url)
                    .await
                    .expect("connect to DB for cleanup");
                let _ = sqlx::query!(
                    "DELETE FROM conversation_messages WHERE conversation_id = ?",
                    id
                )
                .execute(&pool)
                .await;
                let _ = sqlx::query!(
                    "DELETE FROM conversations WHERE id = ?",
                    id
                )
                .execute(&pool)
                .await;
                Ok::<_, sqlx::Error>(())
            });
        });
        let _ = handle.join().expect("cleanup thread panicked");
    }
}

// ── Helpers ────────────────────────────────────────────────────────────

/// Open a connection to the production database.
///
/// Reads `DATABASE_URL` from `backend/.env` (loaded via `dotenvy`).
/// Falls back to `sqlite:../data/job_detective.db` when the `.env`
/// is absent and the env var is unset.
pub async fn get_db_pool() -> SqlitePool {
    let database_url = super::load_db_url();
    SqlitePool::connect(&database_url)
        .await
        .expect("failed to connect to production database for integration tests")
}

/// Assert that no stale test conversation row exists in the database.
///
/// This is the **precondition** for every integration test: the DB must
/// be clean before a test starts. If a stale row is found the test **panics**
/// — silent cleanup would hide test pollution from earlier tests.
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
/// Use this only when you need to force a clean slate (e.g. in a setup
/// script). Integration tests use [`assert_test_conversation_absent`] as
/// their precondition — cleanup is handled by [`Forest::drop`](crate::testkit::Forest::drop).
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

/// Create the test conversation in the production database via raw SQL.
#[allow(dead_code)]
pub async fn setup_test_conversation(pool: &SqlitePool) {
    sqlx::query!(
        r#"INSERT INTO conversations (id, title, model_id, base_url, parent_id, selected_path)
           VALUES (?, 'Test Chat', 'test-model', 'http://localhost:1234', NULL, '[]')"#,
        TEST_CONVERSATION_ID,
    )
    .execute(pool)
    .await
    .expect("failed to create test conversation");
}
