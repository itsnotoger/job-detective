//! Branch tool-node label uniqueness (plan 0072 G2).
//!
//! Two `.branch()` ops from the SAME target used to generate identical auto
//! labels for the branch runs' tool nodes: `run_labels` labeled them
//! `{target}_branch_tool_use_{round}` / `{target}_branch_tool_result_{round}`
//! where `round` is a per-RUN counter (both branch runs are single-round
//! `C → R → A` turns, so both get `round == 1`). The second branch's
//! `BranchCtx::register` then silently overwrote the first branch's
//! label→id mapping, leaving the first branch's tool node unresolvable by
//! its own label — a test asserting on the colliding label would silently
//! read the SECOND branch's node.
//!
//! The fix threads a per-target branch count (mirroring the `chat_counts`
//! idiom — 0-based, known at label-generation time, never derived from
//! backend-assigned variant numbers) into the auto labels:
//!
//!   - branch n's `tool_use`    → `{target}_branch_{n}_tool_use_{round}`
//!   - branch n's `tool_result` → `{target}_branch_{n}_tool_result_{round}`
//!
//! and `register` now fails loudly on a duplicate label (naming the label
//! and both node ids) instead of overwriting.
//!
//! This scenario branches TWICE from the same assistant target, each branch
//! re-firing the native tool (a fresh `C → R → A` run per branch — the mock
//! re-fires when the conversation's first user message carries
//! `[MOCK_NATIVE_TOOL]` and the enabled set is non-empty), and asserts:
//!
//! 1. the two branches' tool_use (and tool_result) labels are distinct and
//!    both resolvable — to DISTINCT node ids (no silent clobber);
//! 2. each branch's run is intact under its OWN labels — `assert_same_run`
//!    pins the head's id as the run_id namespace and checks every member
//!    shares it, so a clobbered label (one whose id is the OTHER branch's
//!    node) fails here;
//! 3. the U node owns three run heads (original + two branches) at variants
//!    1/2/3, and the persisted view ends at the last edit (branch 2).
//!
//! The re-view between the branches is required by the strict
//! switch_sibling source gate: after each branch the viewed child of the U
//! node is the just-created run head, so the original target is off the
//! active path until re-viewed — the switch source is that just-created head
//! (its auto-labeled tool_use node), variant 1 = the original run head.

use crate::testkit::mock;
use crate::testkit::{BranchOp, Forest, ForestAssert, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_branch_tool_labels_unique_per_branch() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Branch Tool Label Uniqueness")
                .root_user(format!("Check the weather in Paris. {}", mock::native_tool(None)))
                .root_assy("ignored — the mock decides")
                .root_tools(["query_sql"])
                // Branch 1 from $root_assistant: a fresh C → R → A tool run
                // under the same U node.
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$branch_one",
                    tools: vec!["query_sql".to_string()],
                })
                // Re-view the original run: source = the just-created sibling
                // (branch 1's run head — its auto-labeled tool_use node),
                // variant 1 = the original run head.
                .switch_sibling("$root_assistant_branch_0_tool_use_1", 1)
                // Branch 2 from the SAME target: a second fresh C → R → A run.
                // Pre-fix, this branch's tool nodes regenerated the exact
                // labels of branch 1's and clobbered their id mappings.
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$branch_two",
                    tools: vec!["query_sql".to_string()],
                }),
        )
        .await;

    let tree = forest.first_tree();

    // U → C → R → A (4) + branch 1's C → R → A (3) + branch 2's C → R → A (3).
    assert_eq!(tree.message_count(), 10, "root run + two branched tool runs");

    // The U node owns THREE run heads: original (v1), branch 1 (v2),
    // branch 2 (v3).
    tree.assert_child_count("$root_user", 3)
        .assert_variant("$root_assistant_branch_0_tool_use_1", 2)
        .assert_variant("$root_assistant_branch_1_tool_use_1", 3);

    // ── The G2 core: both branches' tool labels are DISTINCT and both
    //    RESOLVE — to distinct node ids (no silent clobber). ──────────────
    // Pre-fix these labels do not exist at all: both branches registered
    // under the colliding `$root_assistant_branch_tool_use_1` (last
    // registration won), so `require_id` panics with "label not found".
    let c1_id = tree.ctx.require_id("$root_assistant_branch_0_tool_use_1");
    let c2_id = tree.ctx.require_id("$root_assistant_branch_1_tool_use_1");
    assert_ne!(
        c1_id, c2_id,
        "the two branches' tool_use labels must resolve to distinct node ids — \
         a shared (colliding) label would have silently clobbered the first \
         branch's id mapping"
    );
    let r1_id = tree.ctx.require_id("$root_assistant_branch_0_tool_result_1");
    let r2_id = tree.ctx.require_id("$root_assistant_branch_1_tool_result_1");
    assert_ne!(r1_id, r2_id, "the two branches' tool_result labels must resolve to distinct node ids");

    // The FIRST branch's tool node resolves to the FIRST branch's node (not
    // the second's): each run is intact under its own labels. assert_same_run
    // pins run_id == "r_" + head id and that every member shares it — so a
    // clobbered label (one whose id is the other branch's node) fails here.
    tree.assert_same_run(
        "$root_assistant_branch_0_tool_use_1",
        &["$root_assistant_branch_0_tool_result_1", "$branch_one"],
    );
    tree.assert_same_run(
        "$root_assistant_branch_1_tool_use_1",
        &["$root_assistant_branch_1_tool_result_1", "$branch_two"],
    );

    // The original run is intact too (its head is the run_id namespace).
    tree.assert_same_run("$root_tool_use_1", &["$root_tool_result_1", "$root_assistant"]);

    // Both branches' final A texts are the mock's echo (the native branch
    // re-fires: marker in the first user message + non-empty enabled set).
    tree.assert_content_eq("$branch_one", "poc final: []");
    tree.assert_content_eq("$branch_two", "poc final: []");

    // The last edit (branch 2) is the persisted view: the U node's bvcv
    // points at branch 2's run head (variant 3).
    forest.assert_persisted_bvcv(&[("$root_user", 3)]);
    tree.assert_selected_path(&[0, 3, 0, 0]);
}
