//! Shared test infrastructure for integration tests.
//!
//! Provides database helpers, HTTP utilities, and the test conversation ID
//! that every integration test uses.

mod db;
mod forest;
mod http;
mod tree_spec;

#[allow(unused_imports)]
pub use forest::{BranchResult, Forest, Tree};
#[allow(unused_imports)]
pub use tree_spec::{resolve_label, BranchCtx, BranchBuilder, TreeSpec};

/// Fixed conversation ID shared by all integration tests.
///
/// Inspect results in `data/job_detective.db` after tests.
pub const TEST_CONVERSATION_ID: &str = "550e8400-e29b-41d4-a716-446655440000";

/// Environment variable name for the database URL.
pub const DATABASE_URL_ENV: &str = "DATABASE_URL";

// ── get_backend_url ────────────────────────────────────────────────────

/// Read backend URL from `BACKEND_PORT` env (loaded via `dotenvy`).
pub fn get_backend_url() -> String {
    dotenvy::dotenv().ok();
    let port = std::env::var("BACKEND_PORT").unwrap_or_else(|_| "3000".to_string());
    format!("http://localhost:{}", port)
}

// Re-export database helpers (some reserved for future tests)
#[allow(unused_imports)]
pub use db::{assert_test_conversation_absent, get_db_pool, setup_test_conversation, TestGuard};

// Re-export HTTP helpers
#[allow(unused_imports)]
pub use http::{check_backend, json_body, post_json, put_json};
