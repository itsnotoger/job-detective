//! DeepForest: wide-deep conversation tree across two conversations.
//!
//! Branching creates siblings (same parent as target). Chats create children
//! (user message → assistant auto-reply).
//!
//! Variant = sibling position (1-indexed). First sibling = v1, second = v2, etc.
//! Variant is irrelevant on user messages.
//!
//! This test serves as the golden reference for correctness. The tree schema below as been manually validated to be correct.
//! Unlike other scenarios, you are not allowed to make changes to this one, without explicit user permission, such as through the `AskUserQuestion` tool.
//!
//! Final tree (Conversation A):
//!
//!   root_user — parent: NULL (User)
//!     ├── root_assistant (v1) → parent: root_user
//!     ├── alt_a (v2) — branch(root_assistant) → parent: root_user
//!     │     └── alt_a_user — chat(alt_a) → parent: alt_a (User)
//!     │           ├── alt_a1 (v1) — auto-reply → parent: alt_a_user
//!     │           └── alt_a2 (v2) — branch(alt_a1) → parent: alt_a_user
//!     ├── mid_a (v3) — branch(root_assistant) → parent: root_user
//!     │     └── mid_a_user — chat(mid_a) → parent: mid_a (User)
//!     │           └── mid_a1 (v1) — auto-reply → parent: mid_a_user
//!     ├── deep_a (v4) — branch(root_assistant) → parent: root_user
//!     │     └── deep_a_user — chat(deep_a) → parent: deep_a (User)
//!     │           ├── deep_a1 (v1) — auto-reply → parent: deep_a_user
//!     │           │     └── deep_a1_user — chat(deep_a1) → parent: deep_a1 (User)
//!     │           │           ├── deep_a11 (v1) — auto-reply → parent: deep_a1_user
//!     │           │           └── deep_a12 (v2) — branch(deep_a11) → parent: deep_a1_user
//!     │           └── deep_a2 (v2) — branch(deep_a1) → parent: deep_a_user
//!     └── alt_d (v5) — branch(root_assistant) → parent: root_user
//!
//!   Conversation B (application_id = "app-002"): identical structure
//!
//!   Total: 34 messages (17 per conversation), 5 depth levels at deepest.
//!
//! PRECONDITION: No stale test conversation in DB.

use crate::testkit::{BranchOp, ChatOp, Forest, ForestAssert, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_deep_forest() {
    // ── Bootstrap ──────────────────────────────────────────────────────

    let forest = Forest::fresh().await;

    // ── Declare spec A ─────────────────────────────────────────────────

    // `.branch(BranchOp {..})` and `.chat(ChatOp {..})` take named structs;
    // every label below is explicit (pass `""` to auto-label at grow time).
    let spec_a = TreeSpec::new("DeepForest A")
        .application_id("app-001")
        .root_user("Analyze these applications")
        .root_assy("Here are my findings.")
        // First-level branches: all siblings under root_user.
        // Each branch moves the viewed child to the new sibling, so re-view
        // root_assistant (as a user would) before branching from it again.
        .branch(BranchOp {
            target: "$root_assistant",
            assy: "$alt_a",
            content: "Candidate 1: Google, senior engineer",
        })
        .switch_sibling("$alt_a", 1)
        .branch(BranchOp {
            target: "$root_assistant",
            assy: "$mid_a",
            content: "Candidate 2: Meta, staff engineer",
        })
        .switch_sibling("$mid_a", 1)
        .branch(BranchOp {
            target: "$root_assistant",
            assy: "$deep_a",
            content: "Candidate 3: Apple, principal engineer",
        })
        .switch_sibling("$deep_a", 1)
        .branch(BranchOp {
            target: "$root_assistant",
            assy: "$alt_d",
            content: "Both strong; candidate 1 has more experience.",
        })
        // Navigate to alt_a, then chat and branch there.
        .switch_sibling("$alt_d", 2)
        .chat(ChatOp {
            target: "$alt_a",
            message: "Tell me more about the Google candidate",
            user: "$alt_a_user",
            assy: "$alt_a1",
        })
        .branch(BranchOp {
            target: "$alt_a1",
            assy: "$alt_a2",
            content: "Comparison of candidate 1 vs others.",
        })
        // Navigate to mid_a, then chat there.
        .switch_sibling("$alt_a", 3)
        .chat(ChatOp {
            target: "$mid_a",
            message: "Tell me more about the Meta candidate",
            user: "$mid_a_user",
            assy: "$mid_a1",
        })
        // Navigate to deep_a, then chat there to create deep_a1.
        .switch_sibling("$mid_a", 4)
        .chat(ChatOp {
            target: "$deep_a",
            message: "Tell me more about the Apple candidate",
            user: "$deep_a_user",
            assy: "$deep_a1",
        })
        // deep_a1 is now the current leaf — branch from it.
        .branch(BranchOp {
            target: "$deep_a1",
            assy: "$deep_a2",
            content: "Secondary analysis of the Apple candidate.",
        })
        // Navigate back to deep_a1 to chat and branch deeper.
        .switch_sibling("$deep_a2", 1)
        .chat(ChatOp {
            target: "$deep_a1",
            message: "Go deeper on the Apple candidate",
            user: "$deep_a1_user",
            assy: "$deep_a11",
        })
        .branch(BranchOp {
            target: "$deep_a11",
            assy: "$deep_a12",
            content: "Alternative analysis of the Apple candidate.",
        })
        // Navigate back to root_assistant for the next phase of the test.
        .switch_sibling("$deep_a", 1);

    // ── Clone for conversation B ───────────────────────────────────────

    let spec_b = spec_a.clone().with_name("DeepForest B").application_id("app-002");

    // ── Grow ───────────────────────────────────────────────────────────

    let forest = forest.grow(spec_a.clone()).await.grow(spec_b.clone()).await;

    // ── Assert ─────────────────────────────────────────────────────────

    // 34 messages total (17 per conversation)
    forest.assert_node_count(34);

    // Variant numbers
    forest.assert_variant("$root_assistant", 1);
    forest.assert_variant("$alt_a", 2);
    forest.assert_variant("$alt_a1", 1);
    forest.assert_variant("$alt_a2", 2);
    forest.assert_variant("$mid_a", 3);
    forest.assert_variant("$mid_a1", 1);
    forest.assert_variant("$deep_a", 4);
    forest.assert_variant("$deep_a1", 1);
    forest.assert_variant("$deep_a11", 1);
    forest.assert_variant("$deep_a12", 2);
    forest.assert_variant("$deep_a2", 2);

    // Parent relationships — branching creates siblings of the target
    // (same parent as target), not children of the target.
    // First-level branches are siblings of root_assistant under root_user.
    forest.assert_parent("$alt_a", "$root_user");
    forest.assert_parent("$mid_a", "$root_user");
    forest.assert_parent("$deep_a", "$root_user");
    // Chat-created user messages have the branch as parent.
    forest.assert_parent("$alt_a_user", "$alt_a");
    forest.assert_parent("$mid_a_user", "$mid_a");
    forest.assert_parent("$deep_a_user", "$deep_a");
    forest.assert_parent("$deep_a1_user", "$deep_a1");
    // Nested branches are siblings of their target under the target's parent.
    forest.assert_parent("$alt_a1", "$alt_a_user");
    forest.assert_parent("$alt_a2", "$alt_a_user");
    forest.assert_parent("$mid_a1", "$mid_a_user");
    forest.assert_parent("$deep_a1", "$deep_a_user");
    forest.assert_parent("$deep_a11", "$deep_a1_user");
    forest.assert_parent("$deep_a12", "$deep_a1_user");
    forest.assert_parent("$deep_a2", "$deep_a_user");

    // Sibling counts (children of each node).
    forest.assert_sibling_count("$root_user", 5); // root_assistant + alt_a + mid_a + deep_a + alt_d
    forest.assert_sibling_count("$alt_a_user", 2); // alt_a1 + alt_a2
    forest.assert_sibling_count("$mid_a_user", 1); // mid_a1
    forest.assert_sibling_count("$deep_a_user", 2); // deep_a1 + deep_a2
    forest.assert_sibling_count("$deep_a1_user", 2); // deep_a11 + deep_a12

    // Content assertions
    forest.assert_reply_contains("$alt_a1", "Google");
    forest.assert_reply_contains("$mid_a1", "Meta");
    forest.assert_reply_contains("$deep_a11", "Apple");

    // Structure comparison between conversations
    forest.assert_same_structure(spec_a, spec_b);
}
