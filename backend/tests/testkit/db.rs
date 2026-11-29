use std::str::FromStr;

use sqlx::{sqlite::SqliteConnectOptions, SqlitePool};

use super::TEST_CONVERSATION_ID;

pub async fn get_db_pool() -> SqlitePool {
    let database_url = super::load_db_url();
    SqlitePool::connect_with(
        SqliteConnectOptions::from_str(&database_url).expect("invalid database URL").foreign_keys(true),
    )
    .await
    .expect("failed to connect to production database for integration tests")
}

pub async fn cleanup_test_conversation(pool: &SqlitePool) {
    let _ = sqlx::query!("DELETE FROM conversation_messages WHERE conversation_id = ?", TEST_CONVERSATION_ID)
        .execute(pool)
        .await;
    let _ = sqlx::query!("DELETE FROM conversations WHERE id = ?", TEST_CONVERSATION_ID).execute(pool).await;
}
