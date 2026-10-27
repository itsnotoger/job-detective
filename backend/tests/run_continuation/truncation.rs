//! Plan 0099 inc 5 (D13) — `stop_reason` persistence + backend auto-continue.
//!
//! A token-limit-truncated assistant turn (a `max_tokens` reason) is persisted
//! verbatim on the A node's `stop_reason` column, and the backend AUTO-CONTINUES
//! the run in the same run (a fresh assistant node) up to a bounded cap
//! (`MAX_AUTO_CONTINUE_TURNS`): a synthetic truncation notice (a run-member) is
//! injected at the resume point, then the LLM is re-invoked. At the cap the run
//! STOPS at a truncated A leaf (a resumable state), which an EXPLICIT `continue`
//! then advances (not bounded by the cap).
//!
//! These four tests pin the contract through the PUBLIC API (HTTP + the DB),
//! using the `[MOCK_TRUNC:<N>]` mock seam (truncates `<N>` rounds, then
//! completes) and the `[MOCK_NATIVE_TOOL]` seam for the clean-run regression:
//!
//! - `single_truncation_auto_continues_to_terminal_a`: one truncation → the
//!   backend auto-continues (notice + fresh A) → terminal A, all in the same
//!   run (the same `run_id`).
//! - `truncation_exhausting_the_cap_stops_at_truncated_leaf`: truncation that
//!   exhausts the auto-continue cap → the run stops at a truncated A leaf
//!   (stop_reason `max_tokens`), not a terminal A.
//! - `continue_resumes_capped_truncated_leaf_to_terminal_a`: an explicit
//!   `continue` picks up the capped truncated A leaf (re-injecting the notice)
//!   → terminal A.
//! - `clean_run_stop_reason_invariants`: a clean (non-truncated) run is
//!   unchanged by D13 — the terminal A carries `end_turn`, every non-assistant
//!   node carries NULL, and the relayed lines remain byte-equivalent to
//!   `new_messages` (the O7-enrich contract now including `stop_reason`).

use reqwest::Client;
use sqlx::sqlite::SqlitePool;

use crate::testkit::{check_backend, get_backend_url, get_db_pool, post_continue, post_run_stream};

use super::{count_nodes, pre_create_conversation};

// ── Local helpers ────────────────────────────────────────────────────────

/// The dense bvcv map for a single-run chain whose head hangs off the (sole) U
/// at variant 1: `{ U_id: 1 }`. Every scenario here is a single turn with a
/// single head, so the U's only child is its head at variant 1.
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

/// The run's HEAD A node id: the (sole) `assistant` node at variant 1 (a head
/// keeps variant 1 under its U; run-internal members are variant 0). For a
/// truncated-run conversation the head is the first (truncated) A.
async fn get_a_head_id(pool: &SqlitePool, conv_id: &str) -> String {
    sqlx::query_scalar!(
        "SELECT id FROM conversation_messages WHERE conversation_id = ? AND role = 'assistant' AND variant = 1",
        conv_id
    )
    .fetch_one(pool)
    .await
    .expect("the run's head A (the assistant variant-1 node) exists")
}

/// The `stop_reason` of every node of a given role in the conversation
/// (insertion order). D13: an `assistant` row carries a non-NULL raw provider
/// reason; every other role carries NULL.
async fn stop_reasons_by_role(pool: &SqlitePool, conv_id: &str, role: &str) -> Vec<Option<String>> {
    sqlx::query_scalar!(
        "SELECT stop_reason FROM conversation_messages WHERE conversation_id = ? AND role = ?",
        conv_id,
        role
    )
    .fetch_all(pool)
    .await
    .expect("query the role's stop reasons")
}

// ── Tests ────────────────────────────────────────────────────────────────

/// (a) A single token-limit truncation auto-continues to a terminal A: the
/// truncated A head (stop_reason `max_tokens`) is resumed IN THE SAME RUN by the
/// backend's auto-continue — a synthetic truncation notice is injected as a run
/// member, then the LLM is re-invoked — and the run ends at a terminal A
/// (stop_reason `end_turn`). All run members share the run's `run_id`.
#[tokio::test]
async fn single_truncation_auto_continues_to_terminal_a() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "[MOCK_TRUNC:1]",
        "model_id": "mock-chat-v1",
        "tools": [],
    });

    let lines = post_run_stream(&client, &format!("{base_url}/"), &body).await;

    // 7 lines: U, st, A1 (truncated), N1 (notice), st, A2 (terminal), + final
    // (type-less) — one `status`/`started` line per LLM round (plan 0114).
    assert_eq!(lines.len(), 7, "exactly 7 lines (U, st, A1, N1, st, A2 + final): {lines:?}");
    for i in [0usize, 2, 3, 5] {
        assert_eq!(lines[i]["type"], "message", "line {i} is a relayed message line: {lines:?}");
    }
    for i in [1usize, 4] {
        assert_eq!(lines[i]["type"], "status", "line {i} is a status line: {lines:?}");
        assert_eq!(lines[i]["stage"], "started", "line {i} is the started stage: {lines:?}");
    }
    assert!(lines[6].get("type").is_none(), "line 6 is the final (type-less) line: {lines:?}");

    // The relayed nodes arrive in order: U, A1 (assistant), N1 (synthetic), A2 (assistant).
    assert_eq!(lines[0]["message"]["role"], "user", "line 0 is U: {lines:?}");
    assert_eq!(lines[2]["message"]["role"], "assistant", "line 2 is the truncated A1: {lines:?}");
    assert_eq!(lines[3]["message"]["role"], "synthetic", "line 3 is the truncation notice N1: {lines:?}");
    assert_eq!(lines[5]["message"]["role"], "assistant", "line 5 is the terminal A2: {lines:?}");

    let final_line = &lines[6];
    let new_messages = final_line["new_messages"].as_array().expect("new_messages is an array: {final_line}");
    assert_eq!(new_messages.len(), 4, "new_messages has 4 nodes (U, A1, N1, A2): {final_line}");

    // U (root, no run): stop_reason NULL.
    let u_id = new_messages[0]["id"].as_str().expect("U id is a string");
    assert_eq!(new_messages[0]["role"], "user");
    assert!(new_messages[0]["stop_reason"].is_null(), "U carries NULL stop_reason: {new_messages:?}");

    // A1 (the run head, variant 1 under U): TRUNCATED (stop_reason max_tokens).
    let a1_id = new_messages[1]["id"].as_str().expect("A1 id is a string");
    assert_eq!(new_messages[1]["role"], "assistant");
    assert_eq!(new_messages[1]["stop_reason"], "max_tokens", "A1 is truncated (max_tokens): {new_messages:?}");
    assert_eq!(new_messages[1]["parent_message_id"], *u_id, "A1's parent is U: {new_messages:?}");
    assert_eq!(new_messages[1]["variant"], 1, "A1 (the head) is variant 1 under U: {new_messages:?}");

    // N1 (the truncation notice, a run member): synthetic, stop_reason NULL,
    // hangs under the truncated A1 at variant 0.
    let n1_id = new_messages[2]["id"].as_str().expect("N1 id is a string");
    assert_eq!(new_messages[2]["role"], "synthetic");
    assert!(new_messages[2]["stop_reason"].is_null(), "N1 carries NULL stop_reason: {new_messages:?}");
    assert_eq!(new_messages[2]["parent_message_id"], *a1_id, "N1's parent is the truncated A1: {new_messages:?}");
    assert_eq!(new_messages[2]["variant"], 0, "N1 (run-internal) is variant 0: {new_messages:?}");

    // A2 (the terminal A, a run member): stop_reason end_turn, hangs under N1.
    assert_eq!(new_messages[3]["role"], "assistant");
    assert_eq!(new_messages[3]["stop_reason"], "end_turn", "A2 is terminal (end_turn): {new_messages:?}");
    assert_eq!(new_messages[3]["parent_message_id"], *n1_id, "A2's parent is the notice N1: {new_messages:?}");
    assert_eq!(new_messages[3]["variant"], 0, "A2 (run-internal) is variant 0: {new_messages:?}");

    // Every run member shares the run's run_id ('r_' || the head A1's id) — the
    // auto-continue is the SAME run (D5), not a new one.
    let run_id = format!("r_{a1_id}");
    for i in 1..4 {
        assert_eq!(new_messages[i]["run_id"], run_id, "run member {i} shares the run's run_id: {new_messages:?}");
    }

    // The relayed MESSAGE lines (the status lines carry no message) map onto
    // new_messages in order: line 0→U, line 2→A1, line 3→N1, line 5→A2 — the
    // O7-enrich contract, now including stop_reason.
    for (i, &line_i) in [0usize, 2, 3, 5].iter().enumerate() {
        assert_eq!(
            lines[line_i]["message"], new_messages[i],
            "relay line {line_i} is byte-equivalent to new_messages[{i}]"
        );
    }

    // The final leaf is the terminal A2; the reply is its complete text.
    assert_eq!(
        final_line["assistant_message_id"], new_messages[3]["id"],
        "the final leaf is the terminal A2: {final_line}"
    );
    assert_eq!(
        final_line["reply"], "mock truncation completed after 1 truncated turn(s)",
        "the reply is the complete turn's text: {final_line}"
    );

    // The truncation notice carries the shared body (system_notice-prefixed).
    let n1_content = new_messages[2]["content"].as_array().expect("N1 content is a block array: {new_messages:?}");
    assert_eq!(n1_content.len(), 1, "N1 carries exactly one text block: {n1_content:?}");
    assert_eq!(n1_content[0]["type"], "text");
    assert!(
        n1_content[0]["text"].as_str().unwrap_or_default().contains("truncated by the token limit"),
        "N1 carries the shared truncation-notice body: {n1_content:?}"
    );

    // The DB is the source of truth: two A nodes (truncated + terminal), one
    // synthetic notice; the A stop_reasons are max_tokens (head) + end_turn (terminal).
    assert_eq!(count_nodes(&pool, &conv_id, "assistant", "text").await, 2, "two A nodes (truncated + terminal)");
    assert_eq!(count_nodes(&pool, &conv_id, "synthetic", "text").await, 1, "one truncation notice");
    let a_reasons = stop_reasons_by_role(&pool, &conv_id, "assistant").await;
    assert_eq!(a_reasons.len(), 2, "two A stop_reasons");
    let a_reasons = a_reasons.iter().map(|r| r.as_deref().unwrap_or_default()).collect::<Vec<_>>();
    assert!(a_reasons.contains(&"max_tokens"), "the head A is max_tokens: {a_reasons:?}");
    assert!(a_reasons.contains(&"end_turn"), "the terminal A is end_turn: {a_reasons:?}");
}

/// (b) Truncation that exhausts the auto-continue cap: the backend auto-continues
/// up to `MAX_AUTO_CONTINUE_TURNS` (3) notices, then STOPS at a truncated A leaf
/// (stop_reason `max_tokens`) — NOT a terminal A. The run still returns a
/// completion (the HTTP run "completes"), but its final leaf is a truncated A
/// (a resumable state, advanced by an explicit `continue`).
#[tokio::test]
async fn truncation_exhausting_the_cap_stops_at_truncated_leaf() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // N=4 exceeds the cap (3): the mock would truncate a 4th time before
    // completing, but the backend stops at the cap on the 4th truncated turn.
    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "[MOCK_TRUNC:4]",
        "model_id": "mock-chat-v1",
        "tools": [],
    });

    let lines = post_run_stream(&client, &format!("{base_url}/"), &body).await;

    // 13 lines: U, st, A1, N1, st, A2, N2, st, A3, N3, st, A4 (capped
    // truncated), + final — one `status`/`started` line per LLM round
    // (plan 0114).
    assert_eq!(lines.len(), 13, "exactly 13 lines (U + 4 st + A1-N3 with notices + A4 + final): {lines:?}");
    for i in [0usize, 2, 3, 5, 6, 8, 9, 11] {
        assert_eq!(lines[i]["type"], "message", "line {i} is a relayed message line: {lines:?}");
    }
    for i in [1usize, 4, 7, 10] {
        assert_eq!(lines[i]["type"], "status", "line {i} is a status line: {lines:?}");
        assert_eq!(lines[i]["stage"], "started", "line {i} is the started stage: {lines:?}");
    }
    assert!(lines[12].get("type").is_none(), "line 12 is the final (type-less) line: {lines:?}");

    let final_line = &lines[12];
    let new_messages = final_line["new_messages"].as_array().expect("new_messages is an array: {final_line}");
    // new_messages = [U, A1, N1, A2, N2, A3, N3, A4] (8 nodes).
    assert_eq!(new_messages.len(), 8, "new_messages has 8 nodes (U + 4 A + 3 notices): {final_line}");

    // The node roles: U, then A/N alternating, ending on the capped A4.
    let roles: Vec<&str> = new_messages.iter().map(|m| m["role"].as_str().unwrap_or_default()).collect();
    assert_eq!(
        roles,
        vec!["user", "assistant", "synthetic", "assistant", "synthetic", "assistant", "synthetic", "assistant"],
        "the chain is U, A1, N1, A2, N2, A3, N3, A4: {new_messages:?}"
    );

    // The run capped at the truncated A4: its stop_reason is max_tokens (NOT
    // end_turn) — the run stopped at the auto-continue cap, not at a terminal A.
    let a4 = &new_messages[7];
    assert_eq!(a4["role"], "assistant");
    assert_eq!(
        a4["stop_reason"], "max_tokens",
        "the capped run stops at a truncated A leaf (max_tokens): {final_line}"
    );
    assert_eq!(final_line["assistant_message_id"], a4["id"], "the final leaf is the truncated A4: {final_line}");
    // The reply is the 4th (capped) truncated turn's partial text.
    assert_eq!(
        final_line["reply"], "mock truncated turn 3 (partial — the token limit ended it mid-thought)",
        "the reply is the capped truncated turn's partial text: {final_line}"
    );

    // All four A nodes are truncated (max_tokens); the three notices carry NULL.
    for i in [1usize, 3, 5, 7] {
        assert_eq!(new_messages[i]["stop_reason"], "max_tokens", "A node {i} is truncated: {new_messages:?}");
    }
    for i in [2usize, 4, 6] {
        assert!(new_messages[i]["stop_reason"].is_null(), "notice {i} carries NULL stop_reason: {new_messages:?}");
    }

    // The DB is the source of truth: four A nodes (all max_tokens), three
    // synthetic notices.
    assert_eq!(count_nodes(&pool, &conv_id, "assistant", "text").await, 4, "four A nodes");
    assert_eq!(count_nodes(&pool, &conv_id, "synthetic", "text").await, 3, "three truncation notices");
    let a_reasons = stop_reasons_by_role(&pool, &conv_id, "assistant").await;
    assert_eq!(a_reasons.len(), 4, "four A stop_reasons");
    assert!(
        a_reasons.iter().all(|r| r.as_deref() == Some("max_tokens")),
        "all four A nodes are truncated (max_tokens): {a_reasons:?}"
    );
}

/// (c) An explicit `continue` picks up the capped truncated A leaf (from (b))
/// and advances it to a terminal A. The continue re-injects the truncation
/// notice (a fresh run member under the leaf), and the advance's LLM round
/// completes (stop_reason `end_turn`) — the same run (the run_id is unchanged,
/// D5). new_messages is [N4 (the notice), A5 (the terminal A)].
#[tokio::test]
async fn continue_resumes_capped_truncated_leaf_to_terminal_a() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // Phase 1: a chat run that exhausts the cap → the leaf is a truncated A4.
    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "[MOCK_TRUNC:4]",
        "model_id": "mock-chat-v1",
        "tools": [],
    });
    let lines = post_run_stream(&client, &format!("{base_url}/"), &body).await;
    assert_eq!(lines.len(), 13, "the capped chat run yields 13 lines (9 message/final + 4 status): {lines:?}");
    assert_eq!(count_nodes(&pool, &conv_id, "assistant", "text").await, 4, "four capped A nodes after the chat run");
    assert_eq!(count_nodes(&pool, &conv_id, "synthetic", "text").await, 3, "three notices after the chat run");

    // The capped leaf is a truncated A (stop_reason max_tokens), resumable by an
    // explicit continue. The run's head is the first (truncated) A1.
    let u_id = get_u_id(&pool, &conv_id).await;
    let a_head_id = get_a_head_id(&pool, &conv_id).await;
    let run_id = format!("r_{a_head_id}");
    let bvcv = bvcv_map(&u_id);

    // Phase 2: continue the capped truncated A leaf (no answer — it is not a
    // continuation pause; its next step is a fresh LLM round). The continue
    // re-injects the notice (N4) and advances to the terminal A5.
    let continue_body = serde_json::json!({
        "run_id": run_id,
        "tools": [],
        "branch_viewed_child_variant": bvcv,
    });
    let resp = post_continue::<serde_json::Value>(
        &client,
        &format!("{base_url}/conversations/{conv_id}/continue"),
        &continue_body,
    )
    .await;

    assert_eq!(resp["completed"], true, "the continue completed (terminal A): {resp}");
    assert_eq!(resp["run_id"], run_id, "the run_id is unchanged (the same run advanced, D5): {resp}");
    assert_eq!(resp["conversation_id"], conv_id, "the conversation_id matches: {resp}");
    assert_eq!(
        resp["reply"], "mock truncation completed after 4 truncated turn(s)",
        "the reply is the complete turn's text: {resp}"
    );
    assert_eq!(resp["final_leaf"]["role"], "assistant", "the final leaf is a terminal A: {resp}");
    assert_eq!(resp["final_leaf"]["stop_reason"], "end_turn", "the terminal A5 is end_turn: {resp}");

    // new_messages = [N4 (the notice), A5 (the terminal A)].
    let new = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new.len(), 2, "new_messages has 2 nodes (N4, A5): {resp}");
    assert_eq!(new[0]["role"], "synthetic", "new[0] is the re-injected notice N4: {resp}");
    assert!(new[0]["stop_reason"].is_null(), "N4 carries NULL stop_reason: {resp}");
    assert_eq!(new[1]["role"], "assistant", "new[1] is the terminal A5: {resp}");
    assert_eq!(new[1]["stop_reason"], "end_turn", "A5 is end_turn: {resp}");
    assert_eq!(new[1]["id"], resp["final_leaf"]["id"], "the final leaf is the new A5: {resp}");

    // The DB is the source of truth: five A nodes (the capped four + A5) and
    // four notices (the capped three + N4). A5 is end_turn; the capped four are
    // still max_tokens.
    assert_eq!(count_nodes(&pool, &conv_id, "assistant", "text").await, 5, "five A nodes (capped four + terminal)");
    assert_eq!(count_nodes(&pool, &conv_id, "synthetic", "text").await, 4, "four notices (capped three + N4)");
    let a_reasons = stop_reasons_by_role(&pool, &conv_id, "assistant").await;
    assert_eq!(a_reasons.len(), 5, "five A stop_reasons");
    let end_turns = a_reasons.iter().filter(|r| r.as_deref() == Some("end_turn")).count();
    let max_tokens = a_reasons.iter().filter(|r| r.as_deref() == Some("max_tokens")).count();
    assert_eq!(end_turns, 1, "exactly one terminal A (end_turn): {a_reasons:?}");
    assert_eq!(max_tokens, 4, "the four capped A nodes remain max_tokens: {a_reasons:?}");
}

/// (c-len) The OpenAI `length` dialect of the (c) scenario: a run truncated at
/// the auto-continue cap whose truncated A leaf carries `stop_reason "length"`
/// (OpenAI's token-limit finish_reason, not Anthropic's `max_tokens`) is STILL
/// a resumable truncated A — an explicit `continue` must advance it to a
/// terminal A via the resume-notice path (re-injecting the truncation notice),
/// not reject it as a terminal A. Pins that every truncation decision goes
/// through `StopReason::from_raw(...) == StopReason::MaxTokens` (both provider
/// values), not a hardcoded `"max_tokens"` comparison (plan 0099 D13).
#[tokio::test]
async fn continue_resumes_capped_length_truncated_leaf_to_terminal_a() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    // Phase 1: a chat run whose truncations carry the OpenAI `length` reason.
    // N=4 exceeds the cap (3): the mock would truncate a 4th time before
    // completing, but the backend stops at the cap on the 4th truncated turn.
    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "[MOCK_TRUNC_LEN:4]",
        "model_id": "mock-chat-v1",
        "tools": [],
    });
    let lines = post_run_stream(&client, &format!("{base_url}/"), &body).await;
    assert_eq!(lines.len(), 13, "the capped chat run yields 13 lines (9 message/final + 4 status): {lines:?}");
    assert_eq!(count_nodes(&pool, &conv_id, "assistant", "text").await, 4, "four capped A nodes after the chat run");
    assert_eq!(count_nodes(&pool, &conv_id, "synthetic", "text").await, 3, "three notices after the chat run");

    // The capped leaf is a truncated A (stop_reason length — the OpenAI
    // dialect), content_type text, and CHILDLESS (a leaf — no child hangs off
    // it), resumable by an explicit continue. The run's head is the first
    // (truncated) A1. The leaf is identified structurally (the childless
    // assistant node), not by created_at, which need not be strictly monotonic.
    let leaf_id: String = sqlx::query_scalar!(
        "SELECT id FROM conversation_messages
         WHERE conversation_id = ? AND role = 'assistant'
           AND id NOT IN (SELECT parent_message_id FROM conversation_messages WHERE conversation_id = ? AND parent_message_id IS NOT NULL)
         LIMIT 1",
        conv_id,
        conv_id
    )
    .fetch_one(&pool)
    .await
    .expect("the conversation has a childless assistant leaf (the capped A)");
    assert_eq!(count_nodes(&pool, &conv_id, "assistant", "text").await, 4, "four capped A nodes");

    let leaf_stop_reason: Option<String> =
        sqlx::query_scalar!("SELECT stop_reason FROM conversation_messages WHERE id = ?", leaf_id)
            .fetch_one(&pool)
            .await
            .expect("the capped leaf row exists");
    assert_eq!(leaf_stop_reason.as_deref(), Some("length"), "the capped leaf is length-truncated");

    let leaf_content_type: String =
        sqlx::query_scalar!("SELECT content_type FROM conversation_messages WHERE id = ?", leaf_id)
            .fetch_one(&pool)
            .await
            .expect("the capped leaf row exists");
    assert_eq!(leaf_content_type, "text", "the truncated leaf is a text A");

    // CHILDLESS: no node in the conversation has the leaf as its parent.
    let child_count: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE parent_message_id = ?", leaf_id)
            .fetch_one(&pool)
            .await
            .expect("count the leaf's children");
    assert_eq!(child_count, 0, "the capped leaf is childless (a leaf, resumable)");

    let u_id = get_u_id(&pool, &conv_id).await;
    let a_head_id = get_a_head_id(&pool, &conv_id).await;
    let run_id = format!("r_{a_head_id}");
    let bvcv = bvcv_map(&u_id);

    // Phase 2: continue the capped length-truncated A leaf. The continue must
    // take the resume-notice path (re-inject the notice) and advance to a
    // terminal A — NOT reject the leaf as terminal-A (the pre-fix bug rejects
    // any non-`max_tokens` reason as completed).
    let continue_body = serde_json::json!({
        "run_id": run_id,
        "tools": [],
        "branch_viewed_child_variant": bvcv,
    });
    let resp = post_continue::<serde_json::Value>(
        &client,
        &format!("{base_url}/conversations/{conv_id}/continue"),
        &continue_body,
    )
    .await;

    assert_eq!(resp["completed"], true, "the continue completed (terminal A): {resp}");
    assert_eq!(resp["run_id"], run_id, "the run_id is unchanged (the same run advanced, D5): {resp}");
    assert_eq!(resp["conversation_id"], conv_id, "the conversation_id matches: {resp}");
    // The reply is the COMPLETING turn's text — proof the run RESUMED (notice
    // injected) rather than being rejected or re-run fresh.
    assert_eq!(
        resp["reply"], "mock truncation completed after 4 truncated turn(s)",
        "the reply is the complete turn's text (the resume-notice path was taken): {resp}"
    );
    assert_eq!(resp["final_leaf"]["role"], "assistant", "the final leaf is a terminal A: {resp}");
    assert_eq!(resp["final_leaf"]["stop_reason"], "end_turn", "the terminal A is end_turn: {resp}");

    // new_messages = [N4 (the notice), A5 (the terminal A)].
    let new = resp["new_messages"].as_array().expect("new_messages is an array: {resp}");
    assert_eq!(new.len(), 2, "new_messages has 2 nodes (N4, A5): {resp}");
    assert_eq!(new[0]["role"], "synthetic", "new[0] is the re-injected notice N4: {resp}");
    assert!(new[0]["stop_reason"].is_null(), "N4 carries NULL stop_reason: {resp}");
    assert_eq!(new[1]["role"], "assistant", "new[1] is the terminal A5: {resp}");
    assert_eq!(new[1]["stop_reason"], "end_turn", "A5 is end_turn: {resp}");
    assert_eq!(new[1]["id"], resp["final_leaf"]["id"], "the final leaf is the new A5: {resp}");

    // The DB is the source of truth: five A nodes (the capped four + A5) and
    // four notices (the capped three + N4). A5 is end_turn; the capped four are
    // still length.
    assert_eq!(count_nodes(&pool, &conv_id, "assistant", "text").await, 5, "five A nodes (capped four + terminal)");
    assert_eq!(count_nodes(&pool, &conv_id, "synthetic", "text").await, 4, "four notices (capped three + N4)");
    let a_reasons = stop_reasons_by_role(&pool, &conv_id, "assistant").await;
    assert_eq!(a_reasons.len(), 5, "five A stop_reasons");
    let end_turns = a_reasons.iter().filter(|r| r.as_deref() == Some("end_turn")).count();
    let length = a_reasons.iter().filter(|r| r.as_deref() == Some("length")).count();
    assert_eq!(end_turns, 1, "exactly one terminal A (end_turn): {a_reasons:?}");
    assert_eq!(length, 4, "the four capped A nodes remain length: {a_reasons:?}");
}

/// (d) A clean (non-truncated) run is unchanged by D13: the terminal A carries
/// stop_reason `end_turn`, and every non-assistant node (U, C, R) carries NULL
/// (the role-based CHECK's invariant). The relayed lines remain byte-equivalent
/// to `new_messages` (the O7-enrich contract, now including `stop_reason`). A
/// regression guard that the D13 stop_reason plumbing does not alter a clean
/// run's wire shape.
#[tokio::test]
async fn clean_run_stop_reason_invariants() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;
    let conv_id = pre_create_conversation(&pool).await;
    let mut guard = crate::testkit::ConvGuard::new();
    guard.track(&conv_id);

    let body = serde_json::json!({
        "conversation_id": conv_id,
        "message": "[MOCK_NATIVE_TOOL]",
        "model_id": "mock-chat-v1",
        "tools": ["query_sql"],
    });

    let lines = post_run_stream(&client, &format!("{base_url}/"), &body).await;

    // 7 lines: U, st, C, R, st, A, + final (type-less) — one
    // `status`/`started` line per LLM round (plan 0114).
    assert_eq!(lines.len(), 7, "exactly 7 lines (U, st, C, R, st, A + final): {lines:?}");
    for i in [0usize, 2, 3, 5] {
        assert_eq!(lines[i]["type"], "message", "line {i} is a relayed message line: {lines:?}");
    }
    for i in [1usize, 4] {
        assert_eq!(lines[i]["type"], "status", "line {i} is a status line: {lines:?}");
        assert_eq!(lines[i]["stage"], "started", "line {i} is the started stage: {lines:?}");
    }
    assert!(lines[6].get("type").is_none(), "line 6 is the final (type-less) line: {lines:?}");

    let final_line = &lines[6];
    let new_messages = final_line["new_messages"].as_array().expect("new_messages is an array: {final_line}");
    assert_eq!(new_messages.len(), 4, "new_messages has 4 nodes (U, C, R, A): {final_line}");
    assert_eq!(new_messages[0]["role"], "user", "new_messages[0] is U: {final_line}");
    assert_eq!(new_messages[1]["role"], "tool_use", "new_messages[1] is C: {final_line}");
    assert_eq!(new_messages[2]["role"], "tool_result", "new_messages[2] is R: {final_line}");
    assert_eq!(new_messages[3]["role"], "assistant", "new_messages[3] is A: {final_line}");

    // The D13 stop_reason invariants: the terminal A carries end_turn; every
    // non-assistant node carries NULL (the role-based CHECK).
    assert_eq!(new_messages[3]["stop_reason"], "end_turn", "the terminal A carries end_turn: {final_line}");
    for (i, node) in new_messages.iter().enumerate().take(3) {
        assert!(node["stop_reason"].is_null(), "node {i} ({}) carries NULL stop_reason: {final_line}", node["role"]);
    }

    // The relayed MESSAGE lines (the status lines carry no message) map onto
    // new_messages in order: line 0→U, line 2→C, line 3→R, line 5→A — the
    // O7-enrich contract, now including the stop_reason field.
    for (i, &line_i) in [0usize, 2, 3, 5].iter().enumerate() {
        assert_eq!(
            lines[line_i]["message"], new_messages[i],
            "relay line {line_i} is byte-equivalent to new_messages[{i}]"
        );
    }

    // The DB is the source of truth: exactly one A, and it is end_turn.
    let a_reasons = stop_reasons_by_role(&pool, &conv_id, "assistant").await;
    assert_eq!(a_reasons.len(), 1, "one terminal A");
    assert_eq!(a_reasons[0].as_deref(), Some("end_turn"), "the terminal A is end_turn");
}
