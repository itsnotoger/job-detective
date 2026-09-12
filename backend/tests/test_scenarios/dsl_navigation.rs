//! Navigation-aware constraints for the integration test DSL.
//!
//! Verifies that the testkit correctly tracks active paths across multiple
//! branching points and that the strict switch_sibling source gate holds: the
//! SOURCE (param1, the sibling currently being viewed) must be on the active
//! path. You can only switch among the siblings of a node you are looking at.
//!
//! SPEC (tree structure):
//!
//!   root_user (no parent — User)
//!     "Which framework should I use for a new internal dashboard?"
//!     ├── root_assistant (v1, parent=root_user — Assistant)
//!     │     "That depends on what you're optimizing for — speed to ship, team fit, or runtime weight."
//!     ├── rails (v2, parent=root_user — Assistant)          ← sibling of root_assistant
//!     │     "Rails would be a solid choice — it's fast to build, and the ecosystem fits internal dashboards well."
//!     │     └── rails_why (v1, parent=rails — User)         ← from chat("$rails", ...)
//!     │           "Why is Rails fast to build for a dashboard?"
//!     │           ├── rails_why_reply (v1, parent=rails_why — Assistant)  ← auto-reply
//!     │           ├── rails_conventions (v2, parent=rails_why — Assistant)  ← branch("$rails_why_reply", ...)
//!     │           │     "It's the conventions — most of the plumbing is already decided, so you skip the setup debates."
//!     │           └── rails_perf (v3, parent=rails_why — Assistant)  ← branch("$rails_why_reply", ...)
//!     │                 "The tradeoff is performance — Rails is slower than a compiled frontend for heavy dashboards."
//!     ├── django (v3, parent=root_user — Assistant)          ← sibling of root_assistant
//!     │     "Django works too, if your team already knows Python and wants an ORM with batteries included."
//!     └── svelte (v4, parent=root_user — Assistant)          ← sibling of root_assistant
//!           "If the dashboard is frontend-heavy, Svelte keeps the bundle small and the dev loop light."
//!           └── svelte_light (v1, parent=svelte — User)      ← from chat("$svelte", ...)
//!                 "How light is the Svelte dev loop, really?"
//!                 ├── svelte_light_reply (v1, parent=svelte_light — Assistant)  ← auto-reply
//!                 └── svelte_no_runtime (v2, parent=svelte_light — Assistant)  ← branch("$svelte_light_reply", ...)
//!                       "Svelte compiles to vanilla JS, so there's no runtime cost at all in the browser."
//!
//! Branching point A (root_user): root_assistant's siblings → {root_assistant(v1), rails(v2), django(v3), svelte(v4)}
//! Branching point B (rails_why): children of rails_why_reply → {rails_why_reply(v1), rails_conventions(v2), rails_perf(v3)}
//! Branching point C (svelte_light): children of svelte_light_reply → {svelte_light_reply(v1), svelte_no_runtime(v2)}
//!
//! Note: └── = parent-child (user→assy pair). ├── = sibling (same parent, different variant).
//!       Branching creates siblings, never children. Chat creates user→assistant pairs.
//!
//! > **DISCLAIMER**: This tree construction and the branching/chat operations are
//! > very difficult to get right. The branching endpoint creates siblings (same
//! > parent), not children — it does NOT create nested pairs. Chat creates
//! > user→assistant pairs. The variant numbering, parent relationships, and
//! > tree path rendering all interact in non-obvious ways. If any confusion
//! > arises during implementation, create an agent to examine `deep_forest.rs`
//! > as a golden reference for the correct tree structure and operation semantics.
//!
//! switch_sibling contract (STRICT, design decision #2): param1 is the sibling
//! you are CURRENTLY viewing (it must be on the active path), and param2 is the
//! 1-indexed sibling to switch to among param1's siblings. Each `branch` moves
//! the viewed child to the newly created sibling, so to branch from the same
//! target again you must first re-view it — naming the just-created sibling as
//! the source, e.g. after `branch("$root_assistant") → rails`, re-view with
//! `switch_sibling("$rails", 1)`, NOT `switch_sibling("$root_assistant", 1)`.
//!
//! Intent: verify that grow() succeeds through a multi-branchpoint navigation
//! "dance" under the strict source gate, AND that per P1 a fresh GET reflects
//! the last EDIT, not the last navigation. The trailing navigations (steps 15-16)
//! are ephemeral testkit state, never persisted to the DB, so the final GET walks
//! the last-EDIT path (the svelte subtree), not the navigated-to path (rails).
//!
//! Flow (param1 = the sibling currently being viewed, always on the active path):
//!   1.  branch("$root_assistant") → rails (v2).        viewed: root_user → rails
//!   2.  switch_sibling("$rails", 1)  → re-view root_assistant.  viewed: root_user → root_assistant
//!   3.  branch("$root_assistant") → django (v3).        viewed: root_user → django
//!   4.  switch_sibling("$django", 1)  → re-view root_assistant.  viewed: root_user → root_assistant
//!   5.  branch("$root_assistant") → svelte (v4).        viewed: root_user → svelte
//!   6.  switch_sibling("$svelte", 2)  → navigate to rails.     viewed: root_user → rails
//!   7.  chat("$rails") → rails_why → rails_why_reply.  viewed: … → rails_why_reply
//!   8.  branch("$rails_why_reply") → rails_conventions (v2 under rails_why).  viewed: rails_why → rails_conventions
//!   9.  switch_sibling("$rails_conventions", 1) → re-view rails_why_reply.       viewed: rails_why → rails_why_reply
//!   10. branch("$rails_why_reply") → rails_perf (v3 under rails_why). viewed: rails_why → rails_perf
//!   11. switch_sibling("$rails", 3)   → navigate to django.      viewed: root_user → django
//!   12. switch_sibling("$django", 4)   → navigate to svelte.      viewed: root_user → svelte
//!   13. chat("$svelte") → svelte_light → svelte_light_reply.  viewed: … → svelte_light_reply
//!   14. branch("$svelte_light_reply") → svelte_no_runtime (v2 under svelte_light). ← LAST EDIT
//!   15. switch_sibling("$svelte_no_runtime", 1) → view svelte_light_reply.  viewed: svelte_light → svelte_light_reply
//!   16. switch_sibling("$svelte", 2)    → navigate to rails; re-derivation
//!       walks down to rails_perf (bvcv[rails_why] is already 3).    viewed: … → rails_perf

use crate::testkit::{BranchOp, ChatOp, Forest, ForestGrow, TreeSpec};

/// Comprehensive test for navigation-aware constraints: multi-branchpoint
/// consistency, the strict switch_sibling source gate, and variant tracking.
#[tokio::test]
async fn test_dsl_navigation() {
    // ── Grow tree with multiple branching points ────────────────────────

    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Navigation Test")
                .root_user("Which framework should I use for a new internal dashboard?")
                .root_assy("That depends on what you're optimizing for — speed to ship, team fit, or runtime weight.")
                // Three first-level branches (siblings of root_assistant, all
                // children of root_user). Each branch moves the viewed child to
                // the new sibling, so re-view root_assistant (naming the just-
                // created sibling as the source) before branching from it again.
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$rails",
                    content: "Rails would be a solid choice — it's fast to build, and the ecosystem fits internal dashboards well.",
                })
                .switch_sibling("$rails", 1)
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$django",
                    content: "Django works too, if your team already knows Python and wants an ORM with batteries included.",
                })
                .switch_sibling("$django", 1)
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$svelte",
                    content: "If the dashboard is frontend-heavy, Svelte keeps the bundle small and the dev loop light.",
                })
                // Navigate to rails (viewed child of root_user is svelte), then chat.
                .switch_sibling("$svelte", 2)
                .chat(ChatOp {
                    target: "$rails",
                    message: "Why is Rails fast to build for a dashboard?",
                    user: "$rails_why",
                    assy: "$rails_why_reply",
                    tools: Vec::new(),
                })
                // Branch under rails_why_reply (nested branching point). Re-view
                // rails_why_reply before the second branch (naming the just-created
                // sibling as the source).
                .branch(BranchOp {
                    target: "$rails_why_reply",
                    assy: "$rails_conventions",
                    content: "It's the conventions — most of the plumbing is already decided, so you skip the setup debates.",
                })
                .switch_sibling("$rails_conventions", 1)
                .branch(BranchOp {
                    target: "$rails_why_reply",
                    assy: "$rails_perf",
                    content: "The tradeoff is performance — Rails is slower than a compiled frontend for heavy dashboards.",
                })
                // Navigate to django, then svelte (siblings of root_assistant).
                // Viewed child of root_user is rails, so name it as the source.
                .switch_sibling("$rails", 3)
                .switch_sibling("$django", 4)
                // Chat on svelte, then branch under svelte_light_reply. ← LAST EDIT
                .chat(ChatOp {
                    target: "$svelte",
                    message: "How light is the Svelte dev loop, really?",
                    user: "$svelte_light",
                    assy: "$svelte_light_reply",
                    tools: Vec::new(),
                })
                .branch(BranchOp {
                    target: "$svelte_light_reply",
                    assy: "$svelte_no_runtime",
                    content: "Svelte compiles to vanilla JS, so there's no runtime cost at all in the browser.",
                })
                // Ephemeral navigation "dance": switch among svelte_light's
                // siblings (view svelte_light_reply), then across root_user's siblings
                // (navigate to rails, which re-derives down to rails_perf).
                // These never persist to the DB (no navigate endpoint, P1).
                .switch_sibling("$svelte_no_runtime", 1)
                .switch_sibling("$svelte", 2),
        )
        .await;

    // ── Assert tree structure ──────────────────────────────────────────

    let tree = forest.first_tree();

    // Verify all expected nodes exist with correct variants.
    tree.assert_variant("$rails_perf", 3);
    tree.assert_variant("$rails_conventions", 2);
    tree.assert_variant("$svelte_no_runtime", 2);

    // ── Assert selected_path_variants (final GET = last-EDIT path) ──────

    // P1: persisted bvcv = last EDIT, not last navigation. The last edit was
    // the branch that created svelte_no_runtime (step 14); steps 15-16 are
    // navigations only (ephemeral testkit state, never persisted). The final
    // GET therefore walks the last-EDIT path:
    //   root_user (bvcv=4 → svelte) → svelte → svelte_light (bvcv=2 →
    //   svelte_no_runtime)
    tree.assert_selected_path(&[1, 4, 1, 2]);

    // Verify parent relationships.
    tree.assert_parent("$rails_perf", "$rails_why");
    tree.assert_parent("$rails_conventions", "$rails_why");
    tree.assert_parent("$svelte_no_runtime", "$svelte_light");
}

/// The shared prefix of the two off-path tests below: rails and django are
/// created, then the view navigates back to rails — leaving django OFF the
/// active path. Only the final (off-path) operation differs between the two.
fn off_path_base(name: &str) -> TreeSpec {
    TreeSpec::new(name)
        .root_user("Which framework should I use for a new internal dashboard?")
        .root_assy("That depends on what you're optimizing for — speed to ship, team fit, or runtime weight.")
        .branch(BranchOp {
            target: "$root_assistant",
            assy: "$rails",
            content: "Rails would be a solid choice — it's fast to build, and the ecosystem fits internal dashboards well.",
        })
        // Re-view root_assistant so the second branch can target it
        // (source = the just-created sibling, rails).
        .switch_sibling("$rails", 1)
        .branch(BranchOp {
            target: "$root_assistant",
            assy: "$django",
            content: "Django works too, if your team already knows Python and wants an ORM with batteries included.",
        })
        // Navigate back to rails (source = the viewed child, django).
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
                .branch(BranchOp {
                    target: "$root_assistant",
                    assy: "$django",
                    content: "Django works too, if your team already knows Python and wants an ORM with batteries included.",
                })
                // Try to navigate to variant 3, but only variant 1 (original)
                // and variant 2 (django) exist — variant 3 is undeclared.
                .switch_sibling("$django", 3),
        )
        .await;
}

/// Test that chat off the active path panics during grow().
///
/// After navigating to rails (the viewed child of root_user), django is off
/// the active path, so chat("$django") must panic. The re-view and navigation
/// steps use the correct source (the sibling currently viewed).
#[tokio::test]
#[should_panic(expected = "is not reachable from the active path")]
async fn test_chat_off_path_panics() {
    let _forest = Forest::fresh()
        .await
        .grow(
            off_path_base("Off-Path Chat Test")
                // Try to chat from django without switching — should panic.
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

/// Test that branch off the active path panics during grow().
///
/// After navigating to rails (the viewed child of root_user), django is off
/// the active path, so branch("$django") must panic. The re-view and
/// navigation steps use the correct source (the sibling currently viewed).
#[tokio::test]
#[should_panic(expected = "is not reachable from the active path")]
async fn test_branch_off_path_panics() {
    let _forest = Forest::fresh()
        .await
        .grow(
            off_path_base("Off-Path Branch Test")
                // Try to branch from django without switching — should panic.
                .branch(BranchOp {
                    target: "$django",
                    assy: "$django_orm",
                    content: "Django's ORM would slot straight into your existing Python scripts.",
                }),
        )
        .await;
}
