use reqwest::Client;

use crate::testkit::{
    check_backend, get_backend_url, get_db_pool, post_run_stream, seed_conversation, BranchCtx, Tree,
};

#[tokio::test]
async fn unrecognized_mock_marker_terminates_with_error_not_quiet_echo() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let (conv_id, _guard) = seed_conversation(&pool, "unrecognized_mock_marker").await;

    let typo = "[MOCK_FORCE_STALNESS:11111111-2222-3333-4444-555555555555]";

    let lines = post_run_stream(
        &client,
        &format!("{base_url}/"),
        &serde_json::json!({
            "conversation_id": conv_id,
            "message": typo,
            "model_id": "mock-chat-v1",
            "generate_reasoning": true,
        }),
    )
    .await;

    assert_eq!(lines.len(), 3, "exactly 3 lines (U, status + error — no final, no quiet echo): {lines:?}");

    assert_eq!(lines[0]["type"], "message", "line 0 is a relayed message line: {lines:?}");
    assert_eq!(lines[0]["message"]["role"], "user", "line 0 is the U: {lines:?}");
    assert_eq!(lines[0]["seq"], 1, "the U is seq 1: {lines:?}");

    assert_eq!(lines[1]["type"], "status", "line 1 is the started ping: {lines:?}");
    assert_eq!(lines[1]["stage"], "started", "line 1 is the started stage: {lines:?}");
    assert_eq!(lines[1]["seq"], 2, "the started ping is seq 2: {lines:?}");

    assert_eq!(lines[2]["type"], "error", "line 2 is the terminal error line: {lines:?}");
    assert_eq!(lines[2]["seq"], 3, "the error line is seq 3: {lines:?}");
    let error_text = lines[2]["error"].as_str().expect("the error line carries the raw detail: {lines:?}");
    assert!(
        error_text.contains("unrecognized marker"),
        "the error is the unrecognized-[MOCK_*] rejection (never a generic message): {error_text}"
    );
    assert!(
        error_text.contains("[MOCK_FORCE_STALNESS:"),
        "the error names the offending token (raw detail, never obfuscated): {error_text}"
    );
    assert!(error_text.contains("stem `FORCE_STALNESS`"), "the error names the offending stem: {error_text}");

    assert!(
        !lines.iter().any(|l| l.get("type").is_none()),
        "no final line after the error (a quiet echo would have relayed an A + final): {lines:?}"
    );

    let tree = Tree::from_api(&client, &base_url, &conv_id, BranchCtx::new(conv_id.clone())).await;
    assert_eq!(tree.ids_by_role("user").len(), 1, "U (unit 0) is committed");
    assert_eq!(tree.ids_by_role("assistant").len(), 0, "no A committed (not the silent QUIET shape)");
    assert_eq!(tree.ids_by_role("tool_use").len(), 0, "no tool node committed");
}
