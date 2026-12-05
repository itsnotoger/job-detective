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
pub mod mock;
mod tree_model;
mod tree_spec;
mod tree_state;

pub use app::{bump_app, delete_app, linked_app_ids, seed_app, AppSeed};
pub use calibration::{
    cleanup_library, delete_row, find_row, list_library, list_questions, matching_rows, record_answer, record_question,
    record_question_as, render, row_flag, run_query_questions,
};
pub use conv_guard::ConvGuard;
pub use conv_seed::{
    mock_stale_content, seed_childless_u, seed_content_blocks, seed_conversation, MOCK_CONTINUATION_CONTENT,
};
pub use forest::Forest;
pub use forest_assert::ForestAssert;
pub use forest_grow::ForestGrow;
#[allow(unused_imports)]
pub use tree_spec::{BranchCtx, BranchOp, ChatOp, ContinueAnswer, ConvTarget, DeleteMode, TreeSpec, ROOT_NOTICE};
pub use tree_state::Tree;

pub const TEST_CONVERSATION_ID: &str = "550e8400-e29b-41d4-a716-446655440000";

pub const DATABASE_URL_ENV: &str = "DATABASE_URL";

fn load_env() {
    let _ = dotenvy::dotenv();
}

pub fn load_db_url() -> String {
    load_env();
    std::env::var(DATABASE_URL_ENV)
        .expect("DATABASE_URL must be set in backend/.env — run `setup.sh` to configure the environment")
}

pub fn get_backend_url() -> String {
    load_env();
    let port = std::env::var("BACKEND_PORT")
        .expect("BACKEND_PORT must be set in backend/.env — run `setup.sh` to configure the environment");
    format!("http://localhost:{}", port)
}

pub use db::{cleanup_test_conversation, get_db_pool};

pub use http::{
    check_backend, delete_json_status, delete_status, get_json_status, get_parsed, next_line, patch_json_status,
    post_continue, post_json_status, post_run, post_run_stream, put_json_status, validate,
};
