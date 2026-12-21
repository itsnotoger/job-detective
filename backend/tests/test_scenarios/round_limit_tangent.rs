use reqwest::Client;

use crate::testkit::{
    check_backend, get_backend_url, get_db_pool, mock, post_run_stream, seed_childless_u, seed_conversation, BranchCtx,
    Tree,
};

const MAX_ROUNDS: usize = 10;

const EXTENDED_K: usize = 25;

fn started_count(lines: &[serde_json::Value]) -> usize {
    lines.iter().filter(|l| l["type"] == "status" && l["stage"] == "started").count()
}

async fn phantom_eval_rows(pool: &sqlx::SqlitePool, conv_id: &str) -> i64 {
    sqlx::query_scalar!(
        "SELECT COUNT(*) FROM content_blocks cb JOIN conversation_messages cm ON cb.message_id = cm.id
         WHERE cm.conversation_id = ? AND cb.payload LIKE '%tool-call limit was reached%'",
        conv_id
    )
    .fetch_one(pool)
    .await
    .expect("the phantom-eval count query runs")
}

#[tokio::test]
async fn round_limit_stop_chat_site_errors_in_stream() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "round_limit_stop_chat").await;

    let lines = post_run_stream(
        &client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": mock::tool_loop(MAX_ROUNDS, "false"),
            "model_id": "mock-chat-v1",
            "generate_reasoning": true,
            "tools": ["query_sql"],
        }),
    )
    .await;

    assert_eq!(
        started_count(&lines),
        MAX_ROUNDS + 1,
        "10 loop calls + 1 eval call; each mock call emits exactly one started \
         status line, so the 11th is the tangent eval firing: {lines:?}"
    );

    let errors: Vec<_> = lines.iter().filter(|l| l["type"] == "error").collect();
    assert_eq!(errors.len(), 1, "exactly one error line: {lines:?}");
    assert_eq!(
        errors[0]["error"].as_str(),
        Some("Internal error: tool loop exceeded 10 rounds without a final text reply"),
        "the round-limit error surfaces verbatim (raw detail, never obfuscated)"
    );
    assert!(!lines.iter().any(|l| l.get("type").is_none()), "no final line after the error: {lines:?}");

    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("user").len(), 1, "the stem U is committed");
    assert_eq!(tree.ids_by_role("assistant").len(), 0, "no A (the run errored at the budget limit)");
    assert_eq!(
        tree.ids_by_role("tool_use").len(),
        MAX_ROUNDS,
        "10 committed C nodes (the per-round tx survives the error)"
    );
    assert_eq!(tree.ids_by_role("tool_result").len(), MAX_ROUNDS, "10 committed R nodes");

    assert_eq!(phantom_eval_rows(&pool, &conv_id).await, 0, "the eval question leaves no persisted trace");
}

#[tokio::test]
async fn round_limit_eval_true_chat_site_extends_budget() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "round_limit_eval_true_chat").await;

    let lines = post_run_stream(
        &client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": mock::tool_loop(EXTENDED_K, "true"),
            "model_id": "mock-chat-v1",
            "generate_reasoning": true,
            "tools": ["query_sql"],
        }),
    )
    .await;

    assert_eq!(started_count(&lines), 28, "26 loop calls + 2 eval calls (budget 10 -> 20 -> 30): {lines:?}");

    let final_line =
        lines.iter().find(|l| l.get("type").is_none()).expect("a completed run has a type-less final line");
    assert_eq!(
        final_line["reply"].as_str(),
        Some("tool loop final: 25 tool results on the wire"),
        "the terminal reply is the mock's final Text turn"
    );
    assert_eq!(final_line["conversation_id"].as_str(), Some(conv_id.as_str()));

    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("user").len(), 1, "the stem U is committed");
    assert_eq!(tree.ids_by_role("assistant").len(), 1, "the terminal A is committed");
    assert_eq!(tree.ids_by_role("tool_use").len(), EXTENDED_K, "25 committed C nodes");
    assert_eq!(tree.ids_by_role("tool_result").len(), EXTENDED_K, "25 committed R nodes");

    assert_eq!(phantom_eval_rows(&pool, &conv_id).await, 0, "the eval question leaves no persisted trace");
}

#[tokio::test]
async fn round_limit_stop_continue_site_errors_in_stream() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "round_limit_stop_continue").await;
    let content = serde_json::json!([{"type": "text", "text": mock::tool_loop(MAX_ROUNDS, "false")}]).to_string();
    seed_childless_u(&pool, &conv_id, &content).await;

    let lines = post_run_stream(
        &client,
        &format!("{base_url}/conversations/{conv_id}/continue"),
        &serde_json::json!({
            "tools": ["query_sql"],
            "answers": [],
            "branch_viewed_child_variant": {},
            "generate_reasoning": true,
        }),
    )
    .await;

    assert_eq!(started_count(&lines), MAX_ROUNDS + 1, "10 loop calls + 1 eval call: {lines:?}");

    let errors: Vec<_> = lines.iter().filter(|l| l["type"] == "error").collect();
    assert_eq!(errors.len(), 1, "exactly one error line: {lines:?}");
    assert_eq!(
        errors[0]["error"].as_str(),
        Some("Internal error: continue advance exceeded 10 rounds without a terminal reply"),
        "the continue-site round-limit error surfaces verbatim"
    );
    assert!(!lines.iter().any(|l| l.get("type").is_none()), "no final line after the error: {lines:?}");

    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("user").len(), 1, "the seeded U is committed");
    assert_eq!(tree.ids_by_role("assistant").len(), 0, "no A (the run errored at the budget limit)");
    assert_eq!(tree.ids_by_role("tool_use").len(), MAX_ROUNDS, "10 committed C nodes");
    assert_eq!(tree.ids_by_role("tool_result").len(), MAX_ROUNDS, "10 committed R nodes");

    assert_eq!(phantom_eval_rows(&pool, &conv_id).await, 0, "the eval question leaves no persisted trace");
}

#[tokio::test]
async fn round_limit_eval_true_continue_site_extends_budget() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "round_limit_eval_true_continue").await;
    let content = serde_json::json!([{"type": "text", "text": mock::tool_loop(EXTENDED_K, "true")}]).to_string();
    seed_childless_u(&pool, &conv_id, &content).await;

    let lines = post_run_stream(
        &client,
        &format!("{base_url}/conversations/{conv_id}/continue"),
        &serde_json::json!({
            "tools": ["query_sql"],
            "answers": [],
            "branch_viewed_child_variant": {},
            "generate_reasoning": true,
        }),
    )
    .await;

    assert_eq!(started_count(&lines), 28, "26 loop calls + 2 eval calls (budget 10 -> 20 -> 30): {lines:?}");

    let final_line =
        lines.iter().find(|l| l.get("type").is_none()).expect("a completed run has a type-less final line");
    assert_eq!(final_line["completed"].as_bool(), Some(true), "the continue completed");
    assert_eq!(
        final_line["reply"].as_str(),
        Some("tool loop final: 25 tool results on the wire"),
        "the terminal reply is the mock's final Text turn"
    );
    assert_eq!(final_line["conversation_id"].as_str(), Some(conv_id.as_str()));

    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("user").len(), 1, "the seeded U is committed");
    assert_eq!(tree.ids_by_role("assistant").len(), 1, "the terminal A is committed");
    assert_eq!(tree.ids_by_role("tool_use").len(), EXTENDED_K, "25 committed C nodes");
    assert_eq!(tree.ids_by_role("tool_result").len(), EXTENDED_K, "25 committed R nodes");

    assert_eq!(phantom_eval_rows(&pool, &conv_id).await, 0, "the eval question leaves no persisted trace");
}
