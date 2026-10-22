//! Plan 0099 inc 3 (part 1) — D7 op-legality for chat / branch / fork / delete
//! against the new D4 leaf states.
//!
//! The D7 table (plan 0099 lines 176-182) declares, for each current visible
//! leaf (U childless, C continuation-pending, C tools-pending, R, A), which
//! ops are legal. The `continue` column is increment 2's contract (covered by
//! `continue_endpoint`, untouched here). This module pins the chat / branch /
//! fork / delete columns against the non-terminal leaves:
//!
//! - **chat** is legal ONLY under a terminal A. Under U / C-cont / C-tools / R
//!   the generation gate (chat.rs) rejects, naming the ACTUAL D4 leaf state and
//!   the op that advances it (`continue`). The abolished "truncated run"
//!   category is gone (D9: every non-terminal leaf is a legal, resumable
//!   state — the rejection names the leaf, not a corruption).
//! - **branch** targets a run by run_id and re-generates the whole run as a new
//!   sibling under the run's U. It is legal under C-cont / R (re-run the run
//!   as a variant) and has no target under a childless U (there is no run —
//!   the U carries no run_id and no head).
//! - **fork** clones the viewed path truncated at the forking point. It is
//!   legal under C-cont / R (the pending run is cloned, still resumable — the
//!   cloned head carries the cloned run's run_id) and NOT under a childless U
//!   (a childless U is not a divergence point: forking at it clones a
//!   duplicate pre-run dead-end; the escape is `continue`).
//! - **delete** removes a subtree. It is legal under C-cont / R (delete the
//!   run subtree, leaving the U) and under a childless U (delete the U itself
//!   via `delete_message` — a childless U has no run, so `delete_run` has no
//!   target; this is the plan's "delete + new chat" escape hatch).
//!
//! The A-row cells (chat new-U+run, branch re-run, fork re-mint, delete the
//! run) are increment-1 / 0050 behavior covered by the existing suites; this
//! module covers only the non-terminal leaves. All four columns are exercised
//! through the PUBLIC API (HTTP + the DB).

use reqwest::Client;
use sqlx::sqlite::SqlitePool;

use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_db_pool, post_json_status, post_run_abort_on_line,
    post_run_stream,
};

use super::{count_nodes, pre_create_conversation};

// ── Local helpers ────────────────────────────────────────────────────────

/// The dense bvcv map (U-keys-only) for a single-run chain whose head hangs off
/// the (sole) U at variant 1: `{ U_id: 1 }`.
fn bvcv_map(u_id: &str) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    m.insert(u_id.to_string(), serde_json::json!(1));
    serde_json::Value::Object(m)
}

/// The (sole) U node id of a single-turn conversation.
async fn get_u_id(pool: &SqlitePool, conv_id: &str) -> String {
    sqlx::query_scalar!("SELECT id FROM conversation_messages WHERE conversation_id = ? AND role = 'user'", conv_id)
        .fetch_one(pool)
        .await
        .expect("the conversation's single U node exists")
}

/// The run's head id: the (sole) `tool_use` node at variant 1 (a head keeps
/// variant 1 under its U; run-internal members are variant 0).
async fn get_head_id(pool: &SqlitePool, conv_id: &str) -> String {
    sqlx::query_scalar!(
        "SELECT id FROM conversation_messages WHERE conversation_id = ? AND role = 'tool_use' AND variant = 1",
        conv_id
    )
    .fetch_one(pool)
    .await
    .expect("the run's head (the tool_use variant-1 node) exists")
}

/// The (sole) terminal A node id of a completing run.
async fn get_a_id(pool: &SqlitePool, conv_id: &str) -> String {
    sqlx::query_scalar!(
        "SELECT id FROM conversation_messages WHERE conversation_id = ? AND role = 'assistant'",
        conv_id
    )
    .fetch_one(pool)
    .await
    .expect("the conversation's terminal A node exists")
}

/// Count the direct children of a node (nodes whose parent_message_id = id).
/// Used to prove a re-run produced a NEW sibling head (the U's child count
/// grows by one).
async fn count_children(pool: &SqlitePool, parent_id: &str) -> i64 {
    sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE parent_message_id = ?", parent_id)
        .fetch_one(pool)
        .await
        .expect("count the node's children")
}

/// Seed a CHILDLESS U (a run that never started — the D4 leaf the run's phase
/// has not reached): a user node with no children, run_id NULL, variant 0. A
/// childless U is not reachable via a mid-run drop (whose earliest committed
/// leaf is a C), so it is seeded directly as the pre-existing state the op is
/// exercised against — the same as `pre_create_conversation` seeding the
/// conversation itself. Returns the U's id.
async fn seed_childless_u(pool: &SqlitePool, conv_id: &str) -> String {
    let u_id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason)
         VALUES (?, ?, 'user', ?, 'text', NULL, 0, NULL, 1, NULL)",
        &u_id,
        &conv_id,
        "[{\"type\":\"text\",\"text\":\"[MOCK_CONTINUATION]\"}]"
    )
    .execute(pool)
    .await
    .expect("insert the childless U");
    u_id
}

/// Drop a chat run right after the U node and wait for the C node (unit 1) to
/// commit. The `[MOCK_HANG]` 3s window makes the drop point deterministic: the
/// run halts at the post-C disconnect boundary, leaving U + C committed (the
/// C-leaf). Returns the U and head (C) ids. (Replicated from
/// `continue_endpoint::abort_after_u` — a private local there, not importable.)
async fn abort_after_u(
    client: &Client,
    base_url: &str,
    pool: &SqlitePool,
    conv_id: &str,
    message: &str,
    tools: &[&str],
) -> (String, String) {
    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": message,
        "model_id": "mock-chat-v1",
        "tools": tools,
    });
    let lines = post_run_abort_on_line(client, &format!("{base_url}/"), &body, |line| {
        line["type"] == "message" && line["message"]["role"] == "user"
    })
    .await;
    assert_eq!(lines.len(), 1, "the client read exactly the U line before dropping: {lines:?}");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if count_nodes(pool, conv_id, "tool_use", "tool_use").await == 1 {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "the C node was never committed after the drop");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    (get_u_id(pool, conv_id).await, get_head_id(pool, conv_id).await)
}

/// Complete a full run (U, C, R, A) with the native-tool seam, then delete the
/// terminal A leaf, leaving R as the run's leaf (a run interrupted between
/// rounds — the D4 R-leaf). Returns the U, head (C), and R ids.
async fn make_r_leaf(client: &Client, base_url: &str, pool: &SqlitePool, conv_id: &str) -> (String, String, String) {
    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "[MOCK_NATIVE_TOOL]",
        "model_id": "mock-chat-v1",
        "tools": ["query_sql"],
    });
    post_run_stream(client, &format!("{base_url}/"), &body).await;

    let u_id = get_u_id(pool, conv_id).await;
    let head_id = get_head_id(pool, conv_id).await;
    let a_id = get_a_id(pool, conv_id).await;
    let r_id: String = sqlx::query_scalar!(
        "SELECT id FROM conversation_messages WHERE conversation_id = ? AND role = 'tool_result'",
        conv_id
    )
    .fetch_one(pool)
    .await
    .expect("the run's R node exists");

    // Delete the terminal A leaf → the run's leaf is now R. The pre-op dense
    // map is {U: 1} (the viewed leaf is A under C under U).
    let delete_body = serde_json::json!({
        "branch_viewed_child_variant": bvcv_map(&u_id),
        "delete_sibling_set": false,
    });
    let (status, text) =
        delete_json_status(client, &format!("{base_url}/conversations/{conv_id}/messages/{a_id}"), &delete_body).await;
    assert!(status.is_success(), "deleting the terminal A leaf is allowed: {status}, {text}");
    assert_eq!(count_nodes(pool, conv_id, "assistant", "text").await, 0, "A is gone");
    (u_id, head_id, r_id)
}

/// Leave a C-leaf with a pending NON-continuation tool (query_sql): build an R-leaf
/// (complete a native-tool run, delete its A) then delete the R (public DELETE).
/// 0111 D6: a generation outlives its client connection, so a mid-run drop no
/// longer leaves a C-leaf (the run executes the tool and commits R, then A); a
/// `stop` cannot either (the unit-2 tx that commits R is atomic). Returns
/// `(u_id, head_id)` (head_id is the C).
async fn make_c_leaf(client: &Client, base_url: &str, pool: &SqlitePool, conv_id: &str) -> (String, String) {
    let (u_id, head_id, r_id) = make_r_leaf(client, base_url, pool, conv_id).await;
    let delete_body = serde_json::json!({
        "branch_viewed_child_variant": bvcv_map(&u_id),
        "delete_sibling_set": false,
    });
    let (status, text) =
        delete_json_status(client, &format!("{base_url}/conversations/{conv_id}/messages/{r_id}"), &delete_body).await;
    assert!(status.is_success(), "deleting the R leaf is allowed: {status}, {text}");
    assert_eq!(count_nodes(pool, conv_id, "tool_result", "tool_result").await, 0, "R is gone");
    (u_id, head_id)
}

// ── chat ─────────────────────────────────────────────────────────────────

/// chat under a CHILDLESS U (the run has not started) is rejected by the
/// generation gate, naming the ACTUAL leaf state (a childless U) and the op
/// that starts it (`continue`) — not a "truncated run" (D9: a childless U is a
/// legal, resumable state, not corruption). The rejection is pre-write: no new
/// nodes are inserted.
#[tokio::test]
async fn chat_rejects_childless_u_leaf() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);
    let u_id = seed_childless_u(&pool, &conv_id).await;

    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "hi",
        "model_id": "mock-chat-v1",
        "parent_id": u_id,
        "tools": ["ask_calibration"],
        "branch_viewed_child_variant": {},
    });
    let (status, text) = post_json_status(&client, &format!("{base_url}/"), &body).await;
    let resp: serde_json::Value = serde_json::from_str(&text).expect("the error body is valid JSON: {text}");
    assert_eq!(status.as_u16(), 400, "chat under a childless U is a 400: {status}, {text}");
    let err = resp["error"].as_str().unwrap_or_default();
    assert!(err.contains("childless U"), "names the actual leaf state (a childless U): {text}");
    assert!(err.contains("has not started"), "names that the run has not started: {text}");
    assert!(err.contains("continue"), "names the op that starts it (`continue`): {text}");

    // Pre-write: no new nodes were created.
    assert_eq!(count_nodes(&pool, &conv_id, "user", "text").await, 1, "no new U was inserted");
    assert_eq!(count_nodes(&pool, &conv_id, "tool_use", "tool_use").await, 0, "no C was inserted");
}

/// chat under a C-leaf at a CONTINUATION pause is rejected, naming the state
/// (a C at a continuation pause) and the specific pending continuation
/// tool_use (mock_tu_1) — the answer comes via `continue`.
#[tokio::test]
async fn chat_rejects_continuation_pause_leaf() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // A C-leaf at a continuation pause (ask_calibration / mock_tu_1).
    let (u_id, head_id) =
        abort_after_u(&client, &base_url, &pool, &conv_id, "[MOCK_HANG] [MOCK_CONTINUATION]", &["ask_calibration"])
            .await;

    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "hi",
        "model_id": "mock-chat-v1",
        "parent_id": head_id,
        "tools": ["ask_calibration"],
        "branch_viewed_child_variant": bvcv_map(&u_id),
    });
    let (status, text) = post_json_status(&client, &format!("{base_url}/"), &body).await;
    let resp: serde_json::Value = serde_json::from_str(&text).expect("the error body is valid JSON: {text}");
    assert_eq!(status.as_u16(), 400, "chat under a continuation-pause C is a 400: {status}, {text}");
    let err = resp["error"].as_str().unwrap_or_default();
    assert!(err.contains("continuation pause"), "names the state (a C at a continuation pause): {text}");
    assert!(err.contains("mock_tu_1"), "names the pending continuation tool_use (mock_tu_1): {text}");
    assert!(err.contains("answer it with `continue`"), "names the op that answers it (`continue`): {text}");
}

/// chat under a C-leaf with a pending NON-continuation tool is rejected,
/// naming the state (a C with pending non-continuation tool_use — a run
/// interrupted mid-round) — the tools are executed via `continue`.
#[tokio::test]
async fn chat_rejects_tools_pending_leaf() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // A C-leaf with a pending non-continuation tool (query_sql — the run was
    // interrupted mid-round, before the tool executed). 0111 D6: complete the
    // native-tool run then delete its A and R nodes (a `stop` cannot reach
    // between the C commit and the R commit).
    let (u_id, head_id) = make_c_leaf(&client, &base_url, &pool, &conv_id).await;

    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "hi",
        "model_id": "mock-chat-v1",
        "parent_id": head_id,
        "tools": ["query_sql"],
        "branch_viewed_child_variant": bvcv_map(&u_id),
    });
    let (status, text) = post_json_status(&client, &format!("{base_url}/"), &body).await;
    let resp: serde_json::Value = serde_json::from_str(&text).expect("the error body is valid JSON: {text}");
    assert_eq!(status.as_u16(), 400, "chat under a tools-pending C is a 400: {status}, {text}");
    let err = resp["error"].as_str().unwrap_or_default();
    assert!(err.contains("non-continuation tool_use"), "names the state (pending non-continuation tool_use): {text}");
    assert!(err.contains("mid-round"), "names that the run was interrupted mid-round: {text}");
    assert!(err.contains("execute them with `continue`"), "names the op that executes them (`continue`): {text}");
}

/// chat under an R-leaf (a run interrupted between rounds) is rejected, naming
/// the state (an R node) and the op that advances it to the next LLM round
/// (`continue`).
#[tokio::test]
async fn chat_rejects_r_node_leaf() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // An R-leaf (the run was interrupted between rounds).
    let (u_id, _head_id, r_id) = make_r_leaf(&client, &base_url, &pool, &conv_id).await;

    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "hi",
        "model_id": "mock-chat-v1",
        "parent_id": r_id,
        "tools": ["query_sql"],
        "branch_viewed_child_variant": bvcv_map(&u_id),
    });
    let (status, text) = post_json_status(&client, &format!("{base_url}/"), &body).await;
    let resp: serde_json::Value = serde_json::from_str(&text).expect("the error body is valid JSON: {text}");
    assert_eq!(status.as_u16(), 400, "chat under an R-leaf is a 400: {status}, {text}");
    let err = resp["error"].as_str().unwrap_or_default();
    assert!(err.contains("R node"), "names the state (an R node): {text}");
    assert!(err.contains("between rounds"), "names that the run was interrupted between rounds: {text}");
    assert!(err.contains("next LLM round with `continue`"), "names the op that advances it (`continue`): {text}");
}

// ── branch ───────────────────────────────────────────────────────────────

/// branch under a C-leaf at a continuation pause re-generates the whole run as
/// a new sibling under the U: the new head is a fresh variant (2) under the U,
/// so the U gains a second child. (The D7 cell: branch ✓ under C-cont —
/// "re-run the continuation as a variant".)
#[tokio::test]
async fn branch_under_continuation_pause_reruns_run() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // A C-leaf at a continuation pause: the run is U → C (the head).
    let (u_id, head_id) =
        abort_after_u(&client, &base_url, &pool, &conv_id, "[MOCK_HANG] [MOCK_CONTINUATION]", &["ask_calibration"])
            .await;
    let run_id = format!("r_{head_id}");
    assert_eq!(count_children(&pool, &u_id).await, 1, "pre-branch: the U has one child (the head C)");

    let body = serde_json::json!({
        "run_id": run_id,
        "tools": ["ask_calibration"],
        "branch_viewed_child_variant": bvcv_map(&u_id),
    });
    let lines = post_run_stream(&client, &format!("{base_url}/conversations/{conv_id}/branch"), &body).await;
    assert!(
        !lines.iter().any(|l| l.get("type").and_then(|t| t.as_str()) == Some("error")),
        "the branch did not error: {lines:?}"
    );
    let final_line = lines
        .iter()
        .find(|line| line.get("type").is_none())
        .unwrap_or_else(|| panic!("the branch completed (a type-less final line is present): {lines:?}"));
    assert_eq!(final_line["variant"], 2, "the new head is a fresh sibling variant (2) under the U: {final_line}");

    assert_eq!(
        count_children(&pool, &u_id).await,
        2,
        "post-branch: the U has two children (the old C + the re-run's C)"
    );
    assert_eq!(
        count_nodes(&pool, &conv_id, "tool_use", "tool_use").await,
        2,
        "the re-run produced a new head C (two tool_use nodes total)"
    );
}

/// branch under an R-leaf re-generates the whole run as a new sibling under the
/// U (the D7 cell: branch ✓ under R — "re-run next round onward as a variant"):
/// the U gains a second child (a new head at variant 2).
#[tokio::test]
async fn branch_under_r_leaf_reruns_run() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // An R-leaf: the run is U → C → R.
    let (u_id, head_id, _r_id) = make_r_leaf(&client, &base_url, &pool, &conv_id).await;
    let run_id = format!("r_{head_id}");
    assert_eq!(count_children(&pool, &u_id).await, 1, "pre-branch: the U has one child (the head C)");

    let body = serde_json::json!({
        "run_id": run_id,
        "tools": ["query_sql"],
        "branch_viewed_child_variant": bvcv_map(&u_id),
    });
    let lines = post_run_stream(&client, &format!("{base_url}/conversations/{conv_id}/branch"), &body).await;
    assert!(
        !lines.iter().any(|l| l.get("type").and_then(|t| t.as_str()) == Some("error")),
        "the branch did not error: {lines:?}"
    );
    let final_line = lines
        .iter()
        .find(|line| line.get("type").is_none())
        .unwrap_or_else(|| panic!("the branch completed (a type-less final line is present): {lines:?}"));
    assert_eq!(final_line["variant"], 2, "the new head is a fresh sibling variant (2) under the U: {final_line}");

    assert_eq!(
        count_children(&pool, &u_id).await,
        2,
        "post-branch: the U has two children (the old C + the re-run's C)"
    );
    assert_eq!(
        count_nodes(&pool, &conv_id, "tool_use", "tool_use").await,
        2,
        "the re-run produced a new head C (two tool_use nodes total)"
    );
}

/// branch under a CHILDLESS U has no target (the D7 cell: branch ✗ under U —
/// "no assistant node to vary"). Structurally: the childless U is not a run
/// member (run_id NULL) and has no head (0 children), so there is no run
/// (no `r_<head>` id) for a branch to re-generate.
#[tokio::test]
async fn branch_under_childless_u_has_no_run_to_target() {
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);
    let u_id = seed_childless_u(&pool, &conv_id).await;

    let run_id: Option<String> = sqlx::query_scalar!("SELECT run_id FROM conversation_messages WHERE id = ?", &u_id)
        .fetch_one(&pool)
        .await
        .expect("the U node exists");
    assert!(run_id.is_none(), "the childless U has no run_id (it is not a run member): {run_id:?}");
    assert_eq!(
        count_children(&pool, &u_id).await,
        0,
        "the childless U has no head (0 children) → there is no run a branch could re-generate"
    );
}

// ── fork ─────────────────────────────────────────────────────────────────

/// fork at a CHILDLESS U is rejected (the D7 nail-down: fork ✗ under a
/// childless U): a childless U is not a divergence point — forking at it would
/// clone a duplicate of the source's pre-run state (a conversation ending at a
/// childless U). The rejection names the state and the escape (continue to
/// start it, or delete the U and chat a new question).
#[tokio::test]
async fn fork_rejects_childless_u_forking_point() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);
    let u_id = seed_childless_u(&pool, &conv_id).await;

    let body = serde_json::json!({
        "forking_point_id": u_id,
        "branch_viewed_child_variant": {},
    });
    let (status, text) = post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/fork"), &body).await;
    let resp: serde_json::Value = serde_json::from_str(&text).expect("the error body is valid JSON: {text}");
    assert_eq!(status.as_u16(), 400, "fork at a childless U is a 400: {status}, {text}");
    let err = resp["error"].as_str().unwrap_or_default();
    assert!(err.contains("childless U"), "names the actual leaf state (a childless U): {text}");
    assert!(
        err.contains("not a divergence point"),
        "names why it is not a legal forking point (not a divergence point): {text}"
    );
    assert!(err.contains("continue"), "names the escape hatch (`continue` to start it): {text}");
}

/// fork under a C-leaf at a continuation pause clones the pending run (the D7
/// cell: fork ✓ under C-cont — "pending cloned, still resumable"): the clone is
/// U' → C', and the cloned C' carries the cloned run's run_id, so it is
/// resumable in the fork.
#[tokio::test]
async fn fork_under_continuation_pause_clones_pending() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // A C-leaf at a continuation pause: the run is U → C (the head).
    let (u_id, head_id) =
        abort_after_u(&client, &base_url, &pool, &conv_id, "[MOCK_HANG] [MOCK_CONTINUATION]", &["ask_calibration"])
            .await;

    // Fork at the head C (on the selected path U → C).
    let body = serde_json::json!({
        "forking_point_id": head_id,
        "branch_viewed_child_variant": bvcv_map(&u_id),
    });
    let (status, text) = post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/fork"), &body).await;
    assert!(status.is_success(), "fork under a continuation-pause C is legal: {status}, {text}");
    let fork: serde_json::Value = serde_json::from_str(&text).expect("the fork body is valid JSON: {text}");
    let new_conv_id = fork["id"].as_str().expect("the fork response has an id: {text}").to_string();
    guard.track(&new_conv_id);

    // The clone is U' → C' (one user + one tool_use node).
    assert_eq!(count_nodes(&pool, &new_conv_id, "user", "text").await, 1, "the clone has one U node");
    assert_eq!(
        count_nodes(&pool, &new_conv_id, "tool_use", "tool_use").await,
        1,
        "the clone has one C node (the pending head)"
    );
    // The cloned C' carries the cloned run's run_id (still resumable).
    let cloned_c_run_id: Option<String> = sqlx::query_scalar!(
        "SELECT run_id FROM conversation_messages WHERE conversation_id = ? AND role = 'tool_use'",
        &new_conv_id
    )
    .fetch_one(&pool)
    .await
    .expect("the cloned C node exists");
    assert!(
        cloned_c_run_id.is_some(),
        "the cloned C node carries the cloned run's run_id (resumable): {cloned_c_run_id:?}"
    );
}

/// fork under an R-leaf clones the pending run (the D7 cell: fork ✓ under R —
/// "pending cloned, still resumable"): the clone is U' → C' → R', and the
/// cloned R' carries the cloned run's run_id, so it is resumable in the fork.
#[tokio::test]
async fn fork_under_r_leaf_clones_pending() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // An R-leaf: the run is U → C → R.
    let (u_id, _head_id, r_id) = make_r_leaf(&client, &base_url, &pool, &conv_id).await;

    // Fork at R (on the selected path U → C → R).
    let body = serde_json::json!({
        "forking_point_id": r_id,
        "branch_viewed_child_variant": bvcv_map(&u_id),
    });
    let (status, text) = post_json_status(&client, &format!("{base_url}/conversations/{conv_id}/fork"), &body).await;
    assert!(status.is_success(), "fork under an R-leaf is legal: {status}, {text}");
    let fork: serde_json::Value = serde_json::from_str(&text).expect("the fork body is valid JSON: {text}");
    let new_conv_id = fork["id"].as_str().expect("the fork response has an id: {text}").to_string();
    guard.track(&new_conv_id);

    // The clone is U' → C' → R' (one user + one tool_use + one tool_result).
    assert_eq!(count_nodes(&pool, &new_conv_id, "user", "text").await, 1, "the clone has one U node");
    assert_eq!(count_nodes(&pool, &new_conv_id, "tool_use", "tool_use").await, 1, "the clone has one C node");
    assert_eq!(
        count_nodes(&pool, &new_conv_id, "tool_result", "tool_result").await,
        1,
        "the clone has one R node (the pending round)"
    );
    // The cloned R' carries the cloned run's run_id (still resumable).
    let cloned_r_run_id: Option<String> = sqlx::query_scalar!(
        "SELECT run_id FROM conversation_messages WHERE conversation_id = ? AND role = 'tool_result'",
        &new_conv_id
    )
    .fetch_one(&pool)
    .await
    .expect("the cloned R node exists");
    assert!(
        cloned_r_run_id.is_some(),
        "the cloned R node carries the cloned run's run_id (resumable): {cloned_r_run_id:?}"
    );
}

// ── delete ───────────────────────────────────────────────────────────────

/// delete_run under a C-leaf at a continuation pause deletes the run subtree
/// (the D7 cell: delete ✓ under C-cont — "run subtree"): the head C is removed,
/// leaving the U as a childless leaf.
#[tokio::test]
async fn delete_run_under_continuation_pause() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // A C-leaf at a continuation pause: the run is U → C (the head).
    let (u_id, head_id) =
        abort_after_u(&client, &base_url, &pool, &conv_id, "[MOCK_HANG] [MOCK_CONTINUATION]", &["ask_calibration"])
            .await;
    let run_id = format!("r_{head_id}");

    let body = serde_json::json!({
        "branch_viewed_child_variant": bvcv_map(&u_id),
        "delete_sibling_set": false,
    });
    let (status, text) =
        delete_json_status(&client, &format!("{base_url}/conversations/{conv_id}/runs/{run_id}"), &body).await;
    assert!(status.is_success(), "delete_run under a continuation-pause C is legal: {status}, {text}");

    assert_eq!(
        count_nodes(&pool, &conv_id, "tool_use", "tool_use").await,
        0,
        "the run subtree (the head C) is deleted"
    );
    assert_eq!(count_nodes(&pool, &conv_id, "user", "text").await, 1, "the U remains (now a childless leaf)");
}

/// delete_run under an R-leaf deletes the run subtree (the D7 cell: delete ✓
/// under R — "run subtree"): both the head C and its child R are removed,
/// leaving the U as a childless leaf.
#[tokio::test]
async fn delete_run_under_r_leaf() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // An R-leaf: the run is U → C → R.
    let (u_id, head_id, _r_id) = make_r_leaf(&client, &base_url, &pool, &conv_id).await;
    let run_id = format!("r_{head_id}");

    let body = serde_json::json!({
        "branch_viewed_child_variant": bvcv_map(&u_id),
        "delete_sibling_set": false,
    });
    let (status, text) =
        delete_json_status(&client, &format!("{base_url}/conversations/{conv_id}/runs/{run_id}"), &body).await;
    assert!(status.is_success(), "delete_run under an R-leaf is legal: {status}, {text}");

    assert_eq!(count_nodes(&pool, &conv_id, "tool_use", "tool_use").await, 0, "the run subtree's head C is deleted");
    assert_eq!(
        count_nodes(&pool, &conv_id, "tool_result", "tool_result").await,
        0,
        "the run subtree's R node is deleted"
    );
    assert_eq!(count_nodes(&pool, &conv_id, "user", "text").await, 1, "the U remains (now a childless leaf)");
}

/// delete under a CHILDLESS U: a childless U has no run (no head, run_id NULL),
/// so `delete_run` has no target — but the U itself CAN be deleted via
/// `delete_message` (the D7 cell: delete ✓ under U — the plan's "delete + new
/// chat" escape hatch). Deleting the childless U empties the conversation.
#[tokio::test]
async fn delete_childless_u_via_delete_message() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);
    let u_id = seed_childless_u(&pool, &conv_id).await;

    // The childless U is a leaf → its dense map is empty ({}).
    let body = serde_json::json!({
        "branch_viewed_child_variant": {},
        "delete_sibling_set": false,
    });
    let (status, text) =
        delete_json_status(&client, &format!("{base_url}/conversations/{conv_id}/messages/{u_id}"), &body).await;
    assert!(status.is_success(), "delete_message of the childless U is legal: {status}, {text}");

    assert_eq!(
        count_nodes(&pool, &conv_id, "user", "text").await,
        0,
        "the childless U is deleted (the conversation is now empty)"
    );
}
