//! Plan 0089 D1 v3: the insight kind notice is a PERSISTED DB row.
//!
//! An insight conversation (`conversations.kind == 'insight'`) gets a synthetic
//! notice message — role `synthetic`, the full rendered text `[System notice]
//! This conversation was started from the Insights page.` — stored in the DB
//! tree right after the FIRST user message. The shape is the 0043 chat-flow
//! notice: the notice hangs OFF the root U node (parent = root U, variant 1,
//! bvcv 0 — a run MEMBER of the user run, `run_id = 'r_' || U.id`), and the
//! first run head hangs OFF the notice (variant 1). It is inserted ONCE, at
//! conversation creation, in the write transaction after the LLM call succeeds
//! (divergence E — a failed generation writes zero rows).
//!
//! The creation REQUEST splices the notice transiently (the row does not exist
//! yet at request time); every SUBSEQUENT request (chat or branch) renders it
//! from the DB row via `build_messages`.
//!
//! Plan 0102 DD3: a branch re-derives a fresh run UNDER the user-run-member
//! kind notice (N) — the post-branch shape is `U → N → {A1, A2}` (the notice
//! is the common ancestor of every assistant run under the user turn, so the
//! insight notice stays on the visible path of every branch). The dense bvcv
//! keys BOTH branching-point nodes with a child: the U (→ the notice) and the
//! notice (→ the viewed run head).
//!
//! The `[MOCK_SHAPE]` marker (see backend/src/llm/mock.rs) makes the input's
//! per-message role:kind sequence observable, so the exact transcript the LLM
//! receives is pinned to the byte (S = System, U = User, A = Assistant,
//! N = Synthetic):
//!   - an insight conversation's CREATION echoes `shape: S:t U:t N:t` — the
//!     System prompt, the root user message, and the kind notice (N) spliced
//!     after the first user message;
//!   - the SECOND turn renders the notice FROM THE DB ROW — `shape: S:t U:t
//!     N:t A:t U:t` (the notice sits between the root user and the first
//!     assistant reply, now a real persisted row);
//!   - a regular chat conversation echoes `shape: S:t U:t` — no N entry, and no
//!     synthetic row in the persisted tree.
//!
//! The kind is set through the PUBLIC creation flow (the testkit's `root_kind`
//! seam sends `kind` with NO `conversation_id`, so the backend's creation path
//! assigns the kind and persists the kind-notice row) — the flow the frontend's
//! Insights launcher uses; no public API is bypassed (the root message is still
//! created through the public chat POST).

use crate::testkit::mock;
use crate::testkit::{BranchOp, ChatOp, Forest, ForestAssert, ForestGrow, TreeSpec};

/// 1. Insight creation + second turn: the creation request carries the kind
///    notice as a DISTINCT message (N = Synthetic) right after the first user
///    message — `shape: S:t U:t N:t` — and the notice is PERSISTED as a real DB
///    row between the root U and the first run head (role `synthetic`, parent =
///    root U, head parented under the notice, root U keyed bvcv 1 and the
///    notice a non-U run member — never a bvcv key). The SECOND turn
///    renders the notice FROM THE DB ROW: the transcript is `shape: S:t U:t
///    N:t A:t U:t` (the notice between the root user and the first assistant
///    reply). A missing row (no N entry on the second turn) or an ephemeral
///    splice (no synthetic node in the GET tree) would change the byte
///    sequence / the persisted shape.
#[tokio::test]
async fn test_insight_kind_notice_creation_and_persisted() {
    let forest = Forest::fresh().await;

    let second_msg = format!("second turn {}", mock::shape());
    let forest = forest
        .grow(
            TreeSpec::new("Insight Kind Notice")
                .root_user(format!("hi {}", mock::shape()))
                .root_assy("ignored — the mock decides the shape")
                .root_kind("insight")
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: &second_msg,
                    user: "$second_user",
                    assy: "$second_reply",
                    tools: Vec::new(),
                }),
        )
        .await;

    // The creation turn echoes the kind notice spliced after the first user
    // message (N = Synthetic): `shape: S:t U:t N:t`.
    forest.assert_reply_eq("$root_assistant", "shape: S:t U:t N:t");

    // The second turn renders the notice FROM THE DB ROW — it sits between the
    // root user and the first assistant reply: `shape: S:t U:t N:t A:t U:t`.
    // (The absence of the N entry here would mean the notice was not persisted.)
    forest.assert_reply_eq("$second_reply", "shape: S:t U:t N:t A:t U:t");

    let tree = forest.first_tree();
    // The persisted tree (the GET reads from the DB — a synthetic node here is
    // a REAL row, not an ephemeral splice): U0 → N → A0 → U1 → A1. The notice
    // is between the root U and the first run head.
    tree.assert_role("$root_user", "user");
    tree.assert_role("$root_notice", "synthetic");
    tree.assert_role("$root_assistant", "assistant");
    // The notice hangs off the root U; the first run head hangs off the notice.
    tree.assert_parent("$root_notice", "$root_user");
    tree.assert_parent("$root_assistant", "$root_notice");
    // bvcv (the dense navigation map, keyed exactly by the branching-point
    // nodes with a child): the root U keys → 1 (its viewed child is the
    // notice); the notice is a user-run member AND a branching point
    // (run_id 'r_'||U.id, the first run head hangs off it) — so it keys → 1
    // (its viewed child, the first run head); the second turn's U keys → 1.
    // The heads (assistant-run members) are non-branching-point nodes — never
    // bvcv keys (they store bvcv 0).
    forest.assert_persisted_bvcv(&[("$root_user", 1), ("$root_notice", 1), ("$second_user", 1)]);
}

/// 2. Regular chat conversation: NO kind notice anywhere — the creation model
///    input is exactly `shape: S:t U:t` (no N entry), and the persisted tree
///    carries NO synthetic row (exactly U0 → A0, the head parented directly
///    under the root U). The notice is insight-only, and the system prompt
///    itself is unchanged for every kind.
#[tokio::test]
async fn test_chat_conversation_has_no_kind_notice() {
    let forest = Forest::fresh().await;

    let forest = forest
        .grow(
            TreeSpec::new("Chat Kind Notice Absent")
                .root_user(format!("hi {}", mock::shape()))
                .root_assy("ignored — the mock decides the shape"),
        )
        .await;

    // No kind notice anywhere — the model input is exactly `shape: S:t U:t`.
    forest.assert_reply_eq("$root_assistant", "shape: S:t U:t");

    let tree = forest.first_tree();
    // No synthetic row in the persisted tree: exactly U0 → A0 (2 nodes), the
    // head parented directly under the root U (no notice between them).
    forest.assert_node_count(2);
    tree.assert_role("$root_user", "user");
    tree.assert_role("$root_assistant", "assistant");
    tree.assert_parent("$root_assistant", "$root_user");
}

/// 3. Branch pin (plan 0102 DD3): branching the insight conversation's run
///    re-derives a fresh run UNDER the user-run-member kind notice (N), not as
///    a sibling of it. The post-branch shape is `U → N → {A0, A0'}` — the
///    notice is the COMMON ANCESTOR of every assistant run under the user
///    turn (a parent shape, not a sibling shape), so the insight notice stays
///    on the visible path of every branch. The dense bvcv is `{U → 1, N → 2}`:
///    the U's viewed child is the notice (variant 1), and the notice's viewed
///    child is the NEW head (variant 2, repointed by the branch).
#[tokio::test]
async fn test_insight_branch_parents_under_notice() {
    let forest = Forest::fresh().await;

    let forest = forest
        .grow(
            TreeSpec::new("Insight Branch Pin")
                .root_user("hi")
                .root_assy("first take")
                .root_kind("insight")
                .branch(BranchOp { target: "$root_assistant", assy: "$branch_take", tools: vec![] }),
        )
        .await;

    let tree = forest.first_tree();
    // The creation shape: U0 → N → A0 (the notice between the root U and the
    // first run head).
    tree.assert_role("$root_user", "user");
    tree.assert_role("$root_notice", "synthetic");
    tree.assert_role("$root_assistant", "assistant");
    tree.assert_parent("$root_notice", "$root_user");
    tree.assert_parent("$root_assistant", "$root_notice");
    // The pin (DD3): the branch re-derives a fresh run UNDER the user-run-member
    // notice. The new head (A0') hangs off N (a SIBLING of the first head under
    // N), NOT off the root U — N is the common ancestor of both runs.
    tree.assert_role("$branch_take", "assistant");
    tree.assert_parent("$branch_take", "$root_notice");
    // The dense bvcv (DD3): U → 1 (its viewed child is the notice), N → 2 (its
    // viewed child is the NEW head, repointed by the branch). Both are
    // branching-point nodes with a child.
    forest.assert_persisted_bvcv(&[("$root_user", 1), ("$root_notice", 2)]);
}
