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

use sqlx::sqlite::SqlitePool;

use crate::testkit::mock;
use crate::testkit::{
    get_db_pool, seed_childless_u, seed_conversation, BranchOp, DeleteMode, Forest, ForestGrow, TreeSpec,
    MOCK_CONTINUATION_CONTENT,
};

// ── Local helpers ────────────────────────────────────────────────────────

/// Count the direct children of a node (nodes whose parent_message_id = id).
/// Used to prove a re-run produced a NEW sibling head (the U's child count
/// grows by one).
async fn count_children(pool: &SqlitePool, parent_id: &str) -> i64 {
    sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_messages WHERE parent_message_id = ?", parent_id)
        .fetch_one(pool)
        .await
        .expect("count the node's children")
}

// ── chat ─────────────────────────────────────────────────────────────────

/// chat under a CHILDLESS U (the run has not started) is rejected by the
/// generation gate, naming the ACTUAL leaf state (a childless U) and the op
/// that starts it (`continue`) — not a "truncated run" (D9: a childless U is a
/// legal, resumable state, not corruption). The rejection is pre-write: no new
/// nodes are inserted.
#[tokio::test]
async fn chat_rejects_childless_u_leaf() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;
    seed_childless_u(&pool, &conv_id, MOCK_CONTINUATION_CONTENT).await;

    let spec = TreeSpec::new("chat_rej_childless").pre_seeded_conv(&conv_id).expect_chat_rejected_with_tools(
        "$root_user",
        "hi",
        vec!["ask_calibration".to_string()],
        "childless U",
    );
    let forest = forest.grow(spec).await;

    // The rejection names the ACTUAL leaf state (a childless U), that the run
    // has not started, and the op that starts it (`continue`). The 400 + the
    // "childless U" substring are asserted at grow (the trailing expect_status
    // + the arm's substring check); the full error is re-checked post-grow.
    let resp = forest.op_response("$root_user_chat_rejected_0").expect("the rejected chat op response is recorded");
    let err = resp["error"].as_str().unwrap_or_default();
    assert!(err.contains("childless U"), "names the actual leaf state (a childless U): {resp}");
    assert!(err.contains("has not started"), "names that the run has not started: {resp}");
    assert!(err.contains("continue"), "names the op that starts it (`continue`): {resp}");

    // Pre-write: no new nodes were created.
    let tree = forest.first_tree();
    assert_eq!(tree.ids_by_role("user").len(), 1, "no new U was inserted");
    assert_eq!(tree.ids_by_role("tool_use").len(), 0, "no C was inserted");
}

/// chat under a C-leaf at a CONTINUATION pause is rejected, naming the state
/// (a C at a continuation pause) and the specific pending continuation
/// tool_use (mock_tu_1) — the answer comes via `continue`.
#[tokio::test]
async fn chat_rejects_continuation_pause_leaf() {
    let forest = Forest::fresh().await;

    // A C-leaf at a continuation pause (ask_calibration / mock_tu_1).
    let spec = TreeSpec::new("chat_rej_pause")
        .root_user(mock::continuation(None))
        .root_tools(["ask_calibration"])
        .root_assy("ignored — the mock decides the reply")
        .expect_chat_rejected_with_tools(
            "$root_assistant",
            "hi",
            vec!["ask_calibration".to_string()],
            "continuation pause",
        );
    let forest = forest.grow(spec).await;

    let resp =
        forest.op_response("$root_assistant_chat_rejected_0").expect("the rejected chat op response is recorded");
    let err = resp["error"].as_str().unwrap_or_default();
    assert!(err.contains("continuation pause"), "names the state (a C at a continuation pause): {resp}");
    assert!(err.contains("mock_tu_1"), "names the pending continuation tool_use (mock_tu_1): {resp}");
    assert!(err.contains("answer it with `continue`"), "names the op that answers it (`continue`): {resp}");
}

/// chat under a C-leaf with a pending NON-continuation tool is rejected,
/// naming the state (a C with pending non-continuation tool_use — a run
/// interrupted mid-round) — the tools are executed via `continue`.
#[tokio::test]
async fn chat_rejects_tools_pending_leaf() {
    let forest = Forest::fresh().await;

    // A C-leaf with a pending non-continuation tool (query_sql — the run was
    // interrupted mid-round, before the tool executed). 0111 D6: complete the
    // native-tool run [U, C, R, A], then delete its A and R nodes (a `stop`
    // cannot reach between the C commit and the R commit), leaving the head C
    // as the leaf.
    let spec = TreeSpec::new("chat_rej_tools")
        .root_user(mock::native_tool(None))
        .root_tools(["query_sql"])
        .root_assy("poc final: []")
        .delete("$root_assistant", DeleteMode::Message)
        .delete("$root_tool_result_1", DeleteMode::Message)
        .expect_chat_rejected_with_tools(
            "$root_tool_use_1",
            "hi",
            vec!["query_sql".to_string()],
            "non-continuation tool_use",
        );
    let forest = forest.grow(spec).await;

    // The rejection names the state (a C with a pending non-continuation
    // tool_use — a run interrupted mid-round) and the op that executes the
    // tools (`continue`). The 400 + the primary substring are asserted at grow;
    // the full error is re-checked post-grow.
    let resp =
        forest.op_response("$root_tool_use_1_chat_rejected_0").expect("the rejected chat op response is recorded");
    let err = resp["error"].as_str().unwrap_or_default();
    assert!(err.contains("non-continuation tool_use"), "names the state (pending non-continuation tool_use): {resp}");
    assert!(err.contains("mid-round"), "names that the run was interrupted mid-round: {resp}");
    assert!(err.contains("execute them with `continue`"), "names the op that executes them (`continue`): {resp}");
}

/// chat under an R-leaf (a run interrupted between rounds) is rejected, naming
/// the state (an R node) and the op that advances it to the next LLM round
/// (`continue`).
#[tokio::test]
async fn chat_rejects_r_node_leaf() {
    let forest = Forest::fresh().await;

    // An R-leaf (the run was interrupted between rounds): complete the
    // native-tool run [U, C, R, A], then delete the terminal A, leaving R as
    // the run's leaf.
    let spec = TreeSpec::new("chat_rej_r")
        .root_user(mock::native_tool(None))
        .root_tools(["query_sql"])
        .root_assy("poc final: []")
        .delete("$root_assistant", DeleteMode::Message)
        .expect_chat_rejected_with_tools("$root_tool_result_1", "hi", vec!["query_sql".to_string()], "R node");
    let forest = forest.grow(spec).await;

    // The rejection names the state (an R node) and the op that advances the
    // run to the next LLM round (`continue`). The 400 + the primary substring
    // are asserted at grow; the full error is re-checked post-grow.
    let resp =
        forest.op_response("$root_tool_result_1_chat_rejected_0").expect("the rejected chat op response is recorded");
    let err = resp["error"].as_str().unwrap_or_default();
    assert!(err.contains("R node"), "names the state (an R node): {resp}");
    assert!(err.contains("between rounds"), "names that the run was interrupted between rounds: {resp}");
    assert!(err.contains("next LLM round with `continue`"), "names the op that advances it (`continue`): {resp}");
}

// ── branch ───────────────────────────────────────────────────────────────

/// branch under a C-leaf at a continuation pause re-generates the whole run as
/// a new sibling under the U: the new head is a fresh variant (2) under the U,
/// so the U gains a second child. (The D7 cell: branch ✓ under C-cont —
/// "re-run the continuation as a variant".)
#[tokio::test]
async fn branch_under_continuation_pause_reruns_run() {
    let forest = Forest::fresh().await;
    let pool = get_db_pool().await;

    // A C-leaf at a continuation pause: the run is U → C (the head).
    let spec = TreeSpec::new("branch_pause")
        .root_user(mock::continuation(None))
        .root_tools(["ask_calibration"])
        .root_assy("ignored — the mock decides the reply")
        .branch(BranchOp { target: "$root_assistant", assy: "", tools: vec!["ask_calibration".to_string()] });
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    let u_id = tree.sole_id("user");

    // Pre-branch (at the pause): the root chat's relayed `new_messages` are
    // EXACTLY [U, C] — the U has exactly one child (the head C). Wire = DB at
    // the pause, so this is the faithful "pre-branch: the U has one child".
    let root_chat = forest.op_response("root_chat").expect("the root chat op response is recorded");
    let relayed = root_chat["new_messages"].as_array().expect("new_messages is an array: {root_chat}");
    assert_eq!(relayed.len(), 2, "pre-branch: exactly 2 relayed nodes (U, C) — the U has one child: {root_chat}");
    assert_eq!(relayed[0]["role"], "user", "line 0 is U: {root_chat}");
    assert_eq!(relayed[1]["role"], "tool_use", "line 1 is the continuation-pause C: {root_chat}");

    let branch_resp = forest.op_response("$root_assistant_branch_0").expect("the branch op response is recorded");
    assert_eq!(branch_resp["variant"], 2, "the new head is a fresh sibling variant (2) under the U: {branch_resp}");

    assert_eq!(
        count_children(&pool, &u_id).await,
        2,
        "post-branch: the U has two children (the old C + the re-run's C)"
    );
    assert_eq!(tree.ids_by_role("tool_use").len(), 2, "the re-run produced a new head C (two tool_use nodes total)");
}

/// branch under an R-leaf re-generates the whole run as a new sibling under the
/// U (the D7 cell: branch ✓ under R — "re-run next round onward as a variant"):
/// the U gains a second child (a new head at variant 2).
#[tokio::test]
async fn branch_under_r_leaf_reruns_run() {
    let forest = Forest::fresh().await;

    // An R-leaf (the run is U → C → R): complete the native-tool run
    // [U, C, R, A], then delete the terminal A, leaving R as the run's leaf.
    let spec = TreeSpec::new("branch_r")
        .root_user(mock::native_tool(None))
        .root_tools(["query_sql"])
        .root_assy("poc final: []")
        .delete("$root_assistant", DeleteMode::Message)
        .branch(BranchOp { target: "$root_tool_result_1", assy: "", tools: vec!["query_sql".to_string()] });
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    let branch_resp = forest.op_response("$root_tool_result_1_branch_0").expect("the branch op response is recorded");
    assert_eq!(branch_resp["variant"], 2, "the new head is a fresh sibling variant (2) under the U: {branch_resp}");
    tree.assert_child_count("$root_user", 2);
    assert_eq!(tree.ids_by_role("tool_use").len(), 2, "the re-run produced a new head C (two tool_use nodes total)");
}

/// branch under a CHILDLESS U has no target (the D7 cell: branch ✗ under U —
/// "no assistant node to vary"). Structurally: the childless U is not a run
/// member (run_id NULL) and has no head (0 children), so there is no run
/// (no `r_<head>` id) for a branch to re-generate.
#[tokio::test]
async fn branch_under_childless_u_has_no_run_to_target() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;
    seed_childless_u(&pool, &conv_id, MOCK_CONTINUATION_CONTENT).await;

    let spec = TreeSpec::new("branch_childless").pre_seeded_conv(&conv_id);
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    tree.assert_run_id_null("$root_user");
    tree.assert_child_count("$root_user", 0);
}

// ── fork ─────────────────────────────────────────────────────────────────

/// fork at a CHILDLESS U is rejected (the D7 nail-down: fork ✗ under a
/// childless U): a childless U is not a divergence point — forking at it would
/// clone a duplicate of the source's pre-run state (a conversation ending at a
/// childless U). The rejection names the state and the escape (continue to
/// start it, or delete the U and chat a new question).
#[tokio::test]
async fn fork_rejects_childless_u_forking_point() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;
    seed_childless_u(&pool, &conv_id, MOCK_CONTINUATION_CONTENT).await;

    let spec =
        TreeSpec::new("fork_rej_childless").pre_seeded_conv(&conv_id).expect_fork_rejected("$root_user", "childless U");
    let forest = forest.grow(spec).await;

    let resp = forest.op_response("$root_user_fork_rejected_0").expect("the rejected fork op response is recorded");
    let err = resp["error"].as_str().unwrap_or_default();
    assert!(err.contains("childless U"), "names the actual leaf state (a childless U): {resp}");
    assert!(
        err.contains("not a divergence point"),
        "names why it is not a legal forking point (not a divergence point): {resp}"
    );
    assert!(err.contains("continue"), "names the escape hatch (`continue` to start it): {resp}");
}

/// fork under a C-leaf at a continuation pause clones the pending run (the D7
/// cell: fork ✓ under C-cont — "pending cloned, still resumable"): the clone is
/// U' → C', and the cloned C' carries the cloned run's run_id, so it is
/// resumable in the fork.
#[tokio::test]
async fn fork_under_continuation_pause_clones_pending() {
    let forest = Forest::fresh().await;
    let pool = get_db_pool().await;

    // A C-leaf at a continuation pause: the run is U → C (the head).
    let spec = TreeSpec::new("fork_pause")
        .root_user(mock::continuation(None))
        .root_tools(["ask_calibration"])
        .root_assy("ignored — the mock decides the reply")
        .fork("$root_assistant", "fork_pause_clone");
    let forest = forest.grow(spec).await;

    let fork_resp = forest.op_response("$root_assistant_fork_0").expect("the fork op response is recorded");
    let new_conv_id = fork_resp["id"].as_str().expect("the fork response has an id: {fork_resp}").to_string();
    // The forest owns the forked conversation's cleanup (push_cleanup at grow
    // time) — the original's manual `guard.track(&new_conv_id)` is subsumed.

    // The clone is U' → C' (one user + one tool_use node).
    let tree = forest.trees.get(&new_conv_id).expect("the forked conversation's tree is grown");
    assert_eq!(tree.ids_by_role("user").len(), 1, "the clone has one U node");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "the clone has one C node (the pending head)");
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
    let forest = Forest::fresh().await;

    // An R-leaf (the run is U → C → R): complete the native-tool run
    // [U, C, R, A], then delete the terminal A, leaving R as the run's leaf.
    let spec = TreeSpec::new("fork_r")
        .root_user(mock::native_tool(None))
        .root_tools(["query_sql"])
        .root_assy("poc final: []")
        .delete("$root_assistant", DeleteMode::Message)
        .fork("$root_tool_result_1", "fork_r_clone");
    let forest = forest.grow(spec).await;

    let fork_resp = forest.op_response("$root_tool_result_1_fork_0").expect("the fork op response is recorded");
    let new_conv_id = fork_resp["id"].as_str().expect("the fork response has an id: {fork_resp}").to_string();
    // The forest owns the forked conversation's cleanup (push_cleanup at grow
    // time) — no manual `guard.track(&new_conv_id)` is needed.

    // The clone is U' → C' → R' (one user + one tool_use + one tool_result).
    let tree = forest.trees.get(&new_conv_id).expect("the forked conversation's tree is grown");
    assert_eq!(tree.ids_by_role("user").len(), 1, "the clone has one U node");
    assert_eq!(tree.ids_by_role("tool_use").len(), 1, "the clone has one C node");
    assert_eq!(tree.ids_by_role("tool_result").len(), 1, "the clone has one R node (the pending round)");
    // The cloned R' carries the cloned run's run_id (still resumable).
    let cloned_r = tree.messages.get(&tree.sole_id("tool_result")).expect("the cloned R node exists");
    assert!(
        cloned_r.run_id.is_some(),
        "the cloned R node carries the cloned run's run_id (resumable): {:?}",
        cloned_r.run_id
    );
}

// ── delete ───────────────────────────────────────────────────────────────

/// delete_run under a C-leaf at a continuation pause deletes the run subtree
/// (the D7 cell: delete ✓ under C-cont — "run subtree"): the head C is removed,
/// leaving the U as a childless leaf.
#[tokio::test]
async fn delete_run_under_continuation_pause() {
    let forest = Forest::fresh().await;

    // A C-leaf at a continuation pause: the run is U → C (the head).
    let spec = TreeSpec::new("del_pause")
        .root_user(mock::continuation(None))
        .root_tools(["ask_calibration"])
        .root_assy("ignored — the mock decides the reply")
        .delete("$root_assistant", DeleteMode::Single);
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    assert_eq!(tree.ids_by_role("tool_use").len(), 0, "the run subtree (the head C) is deleted");
    assert_eq!(tree.ids_by_role("user").len(), 1, "the U remains (now a childless leaf)");
}

/// delete_run under an R-leaf deletes the run subtree (the D7 cell: delete ✓
/// under R — "run subtree"): both the head C and its child R are removed,
/// leaving the U as a childless leaf.
#[tokio::test]
async fn delete_run_under_r_leaf() {
    let forest = Forest::fresh().await;

    // An R-leaf (the run is U → C → R): complete the native-tool run
    // [U, C, R, A], then delete the terminal A (a single-node delete, leaving
    // R as the run's leaf), then delete the whole run subtree (the head C and
    // its child R), leaving the U as a childless leaf.
    let spec = TreeSpec::new("del_r")
        .root_user(mock::native_tool(None))
        .root_tools(["query_sql"])
        .root_assy("poc final: []")
        .delete("$root_assistant", DeleteMode::Message)
        .delete("$root_tool_result_1", DeleteMode::Single);
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    assert_eq!(tree.ids_by_role("tool_use").len(), 0, "the run subtree's head C is deleted");
    assert_eq!(tree.ids_by_role("tool_result").len(), 0, "the run subtree's R node is deleted");
    assert_eq!(tree.ids_by_role("user").len(), 1, "the U remains (now a childless leaf)");
}

/// delete under a CHILDLESS U: a childless U has no run (no head, run_id NULL),
/// so `delete_run` has no target — but the U itself CAN be deleted via
/// `delete_message` (the D7 cell: delete ✓ under U — the plan's "delete + new
/// chat" escape hatch). Deleting the childless U empties the conversation.
#[tokio::test]
async fn delete_childless_u_via_delete_message() {
    let pool = get_db_pool().await;
    let forest = Forest::fresh().await;
    let (conv_id, _guard) = seed_conversation(&pool, "run_continuation").await;
    seed_childless_u(&pool, &conv_id, MOCK_CONTINUATION_CONTENT).await;

    // The childless U is a leaf → its dense map is empty ({}).
    let spec = TreeSpec::new("del_childless").pre_seeded_conv(&conv_id).delete("$root_user", DeleteMode::Single);
    let forest = forest.grow(spec).await;

    let tree = forest.first_tree();
    assert_eq!(tree.ids_by_role("user").len(), 0, "the childless U is deleted (the conversation is now empty)");
}
