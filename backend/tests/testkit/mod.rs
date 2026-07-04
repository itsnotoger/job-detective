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

/// Load `.env` for tests.
///
/// `dotenvy::dotenv()` iterates from the current working directory upward
/// through parent directories until it finds a `.env` file.  When cargo
/// runs tests from `backend/` (the default), the first match is
/// `backend/.env`.
fn load_env() {
    let _ = dotenvy::dotenv();
}

/// Load `DATABASE_URL` from the environment.
///
/// Calls `load_env()` first to ensure `.env` is loaded, then reads the
/// `DATABASE_URL` variable.  Panics if the variable is unset — the test
/// environment must provide a valid database URL.
fn load_db_url() -> String {
    load_env();
    std::env::var(DATABASE_URL_ENV).expect(
        "DATABASE_URL must be set in backend/.env — run `setup.sh` to configure the environment",
    )
}

// ── get_backend_url ────────────────────────────────────────────────────

/// Build the backend URL from `BACKEND_PORT`.
///
/// Calls `load_env()` first to ensure `.env` is loaded, then reads the
/// `BACKEND_PORT` variable.  Panics if the variable is unset — the test
/// environment must provide a backend port.
pub fn get_backend_url() -> String {
    load_env();
    let port = std::env::var("BACKEND_PORT").expect(
        "BACKEND_PORT must be set in backend/.env — run `setup.sh` to configure the environment",
    );
    format!("http://localhost:{}", port)
}

// Re-export database helpers (some reserved for future tests)
#[allow(unused_imports)]
pub use db::{
    assert_test_conversation_absent, cleanup_test_conversation, get_db_pool, setup_test_conversation,
    TestGuard,
};

// Re-export HTTP helpers
#[allow(unused_imports)]
pub use http::{check_backend, json_body, post_json, put_json};
