//! Navigation-aware constraints for the integration test DSL.
//!
//! `switch_sibling` is strict about its source: param1 is the sibling
//! currently being viewed, which must be on the active path — you can only
//! switch among the siblings of a node you are currently viewing. Each
//! `branch` moves the viewed child to the newly created sibling, so to branch
//! from the same target again you must first re-view it, naming the
//! just-created sibling as the source.
//!
//! P1: a fresh GET reflects the last EDIT, not the last navigation. Trailing
//! navigations after the final edit are ephemeral testkit state, never
//! persisted to the DB, so the final GET walks the last-EDIT path.

use crate::testkit::{BranchOp, ChatOp, Forest, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_dsl_navigation() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Navigation Test")
                .root_user("Which framework should I use for a new internal dashboard?")
                .root_assy("That depends on what you're optimizing for — speed to ship, team fit, or runtime weight.")
                .branch(BranchOp { target: "$root_assistant", assy: "$rails", tools: vec![] })
                .switch_sibling("$rails", 1)
                .branch(BranchOp { target: "$root_assistant", assy: "$django", tools: vec![] })
                .switch_sibling("$django", 1)
                .branch(BranchOp { target: "$root_assistant", assy: "$svelte", tools: vec![] })
                .switch_sibling("$svelte", 2)
                .chat(ChatOp {
                    target: "$rails",
                    message: "Why is Rails fast to build for a dashboard?",
                    user: "$rails_why",
                    assy: "$rails_why_reply",
                    tools: Vec::new(),
                })
                .branch(BranchOp { target: "$rails_why_reply", assy: "$rails_conventions", tools: vec![] })
                .switch_sibling("$rails_conventions", 1)
                .branch(BranchOp { target: "$rails_why_reply", assy: "$rails_perf", tools: vec![] })
                .switch_sibling("$rails", 3)
                .switch_sibling("$django", 4)
                .chat(ChatOp {
                    target: "$svelte",
                    message: "How light is the Svelte dev loop, really?",
                    user: "$svelte_light",
                    assy: "$svelte_light_reply",
                    tools: Vec::new(),
                })
                // ← LAST EDIT
                .branch(BranchOp { target: "$svelte_light_reply", assy: "$svelte_no_runtime", tools: vec![] })
                // Trailing navigations never persist: the testkit never sets nav
                // state via PUT /view — nav state comes only from the public nav ops (P1).
                .switch_sibling("$svelte_no_runtime", 1)
                .switch_sibling("$svelte", 2),
        )
        .await;

    let tree = forest.first_tree();

    tree.assert_variant("$rails_perf", 3);
    tree.assert_variant("$rails_conventions", 2);
    tree.assert_variant("$svelte_no_runtime", 2);

    // ── Assert selected_path_variants ──────────────────────────────────────

    // P1: persisted bvcv = last EDIT, not last navigation. The trailing
    // navigations are ephemeral testkit state, never persisted, so this fresh
    // GET walks the last-EDIT path. Encoding: U nodes contribute v0; run heads
    // (assistant) contribute their variant — [0,4,0,2] = root_user (v0),
    // svelte (bvcv=4), svelte_light (v0), svelte_no_runtime (v2).
    tree.assert_selected_path(&[0, 4, 0, 2]);

    tree.assert_parent("$rails_perf", "$rails_why");
    tree.assert_parent("$rails_conventions", "$rails_why");
    tree.assert_parent("$svelte_no_runtime", "$svelte_light");
}

/// Shared prefix for the two off-path tests: leaves django off the active path; only the final op differs.
fn off_path_base(name: &str) -> TreeSpec {
    TreeSpec::new(name)
        .root_user("Which framework should I use for a new internal dashboard?")
        .root_assy("That depends on what you're optimizing for — speed to ship, team fit, or runtime weight.")
        .branch(BranchOp { target: "$root_assistant", assy: "$rails", tools: vec![] })
        .switch_sibling("$rails", 1)
        .branch(BranchOp { target: "$root_assistant", assy: "$django", tools: vec![] })
        .switch_sibling("$django", 2)
}

/// Test that switch_sibling panics when targeting an undeclared variant.
///
/// django is v2, the only sibling of root_assistant (v1). Requesting
/// variant 3 trips the sibling-count gate (2 children, variant 3 out of range).
/// param1 ($django) is the sibling currently viewed after the branch, so
/// the strict source gate passes and the sibling-count gate is reached.
#[tokio::test]
#[should_panic(expected = "does not match child's variant")]
async fn test_switch_sibling_undeclared_variant() {
    let _forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Undeclared Variant Test")
                .root_user("Which framework should I use for a new internal dashboard?")
                .root_assy("That depends on what you're optimizing for — speed to ship, team fit, or runtime weight.")
                .branch(BranchOp { target: "$root_assistant", assy: "$django", tools: vec![] })
                .switch_sibling("$django", 3),
        )
        .await;
}

/// Chat from django (off the active path after off_path_base) panics.
#[tokio::test]
#[should_panic(expected = "is not reachable from the active path")]
async fn test_chat_off_path_panics() {
    let _forest = Forest::fresh()
        .await
        .grow(
            off_path_base("Off-Path Chat Test")
                // off-path
                .chat(ChatOp {
                    target: "$django",
                    message: "What if we wanted to reuse our Python scripts?",
                    user: "$django_reuse",
                    assy: "$django_reuse_reply",
                    tools: Vec::new(),
                }),
        )
        .await;
}

/// Branch from django (off the active path after off_path_base) panics.
#[tokio::test]
#[should_panic(expected = "is not reachable from the active path")]
async fn test_branch_off_path_panics() {
    let _forest = Forest::fresh()
        .await
        .grow(
            off_path_base("Off-Path Branch Test")
                // off-path
                .branch(BranchOp { target: "$django", assy: "$django_orm", tools: vec![] }),
        )
        .await;
}
