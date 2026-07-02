//! Database utilities for integration tests.
//!
//! Provides test conversation lifecycle helpers: precondition checks,
//! setup, and automatic cleanup via [`TestGuard`].

use sqlx::SqlitePool;

use super::{TEST_CONVERSATION_ID, DATABASE_URL_ENV};

// ── TestGuard ──────────────────────────────────────────────────────────

/// Automatically cleans up the test conversation row on drop.
///
/// Ensures DB cleanup regardless of whether the test panics or returns normally.
/// Only created after setup succeeds, so setup failures skip cleanup.
///
/// Constructs its own tokio runtime in `drop()` because the test's runtime is
/// already shut down by the time `Drop` fires during test teardown.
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
pub async fn get_db_pool() -> SqlitePool {
    let database_url = std::env::var(DATABASE_URL_ENV).expect(
        format!(
            "{} must be set in backend/.env for integration tests",
            DATABASE_URL_ENV
        )
        .as_str(),
    );
    SqlitePool::connect(&database_url)
        .await
        .expect("failed to connect to production database for integration tests")
}

/// Precondition: the test conversation must NOT already exist in the database.
///
/// This prevents tests from silently passing on stale data from a previous run.
pub async fn assert_test_conversation_absent(pool: &SqlitePool) {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM conversations WHERE id = ?")
        .bind(TEST_CONVERSATION_ID)
        .fetch_one(pool)
        .await
        .expect("failed to count test conversation");

    if count > 0 {
        panic!(
            "Precondition failed: test conversation {} already exists in the database.\n\
             Clear it with:\n\
             DELETE FROM conversation_messages WHERE conversation_id = '{}';\n\
             DELETE FROM conversations WHERE id = '{}';",
            TEST_CONVERSATION_ID, TEST_CONVERSATION_ID, TEST_CONVERSATION_ID
        );
    }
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
