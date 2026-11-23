//! Shared test infrastructure for integration tests.
//!
//! Provides database helpers, HTTP utilities, and the test conversation ID
//! that every integration test uses.

// Planned surface for plan 0134 I7 (the test-module migration) and I10: not
// every item has a consumer yet, and the test crate compiles with
// `-D warnings`.
#[allow(dead_code)]
mod app;
pub mod asserts;
mod calibration;
mod conv_guard;
mod conv_seed;
mod db;
mod forest;
mod forest_assert;
mod forest_grow;
mod http;
// Full `[MOCK_*]` builder surface (plan 0134 I9): every builder is consumed by the
// test suite except `tools`/`tool_empty`/`tool_unknown` — their per-fn
// `#[allow(dead_code)]` is the sole dead-code exception (no consumer by design).
pub mod mock;
mod tree_model;
mod tree_spec;
mod tree_state;

pub use app::{bump_app, delete_app, linked_app_ids, seed_app, AppSeed};
pub use calibration::{
    cleanup_library, continue_with_answer, delete_row, find_row, list_library, list_questions, matching_rows,
    pause_ask_calibration, record_answer, record_question, record_question_as, render, row_flag, run_query_questions,
};
pub use conv_guard::ConvGuard;
pub use conv_seed::{mock_stale_content, seed_childless_u, seed_conversation, MOCK_CONTINUATION_CONTENT};
pub use forest::Forest;
pub use forest_assert::ForestAssert;
pub use forest_grow::ForestGrow;
// Plan 0136 I1 surface: `ContinueAnswer` / `ConvTarget` / `ROOT_NOTICE` have
// no test consumers yet (Batch B consumes them), and the test crate compiles
// with `-D warnings`.
#[allow(unused_imports)]
pub use tree_spec::{BranchCtx, BranchOp, ChatOp, ContinueAnswer, ConvTarget, DeleteMode, TreeSpec, ROOT_NOTICE};
pub use tree_state::Tree;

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
pub fn load_db_url() -> String {
    load_env();
    std::env::var(DATABASE_URL_ENV)
        .expect("DATABASE_URL must be set in backend/.env — run `setup.sh` to configure the environment")
}

// ── get_backend_url ────────────────────────────────────────────────────

/// Build the backend URL from `BACKEND_PORT`.
///
/// Calls `load_env()` first to ensure `.env` is loaded, then reads the
/// `BACKEND_PORT` variable.  Panics if the variable is unset — the test
/// environment must provide a backend port.
pub fn get_backend_url() -> String {
    load_env();
    let port = std::env::var("BACKEND_PORT")
        .expect("BACKEND_PORT must be set in backend/.env — run `setup.sh` to configure the environment");
    format!("http://localhost:{}", port)
}

// Re-export database helpers
pub use db::{cleanup_test_conversation, get_db_pool};

// Re-export HTTP helpers. `post_run` is the completing-run consumer: it reads
// the full NDJSON body and returns the final type-less line (the full
// ChatResponse/BranchResponse) deserialized as T, panicking on non-2xx.
pub use http::{
    check_backend, delete_json_status, get_json_status, get_parsed, next_line, patch_json_status, post_continue,
    post_json_status, post_run, post_run_abort_on_line, post_run_stream, put_json_status, validate,
};
