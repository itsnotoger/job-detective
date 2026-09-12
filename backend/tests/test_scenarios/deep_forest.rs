//! DeepForest: wide-deep conversation tree across two conversations.
//!
//! Branching creates siblings (same parent as target). Chats create children
//! (user message → assistant auto-reply).
//!
//! Variant = sibling position (1-indexed). First sibling = v1, second = v2, etc.
//! Variant is irrelevant on user messages.
//!
//! This test serves as the golden reference for correctness. The tree schema below has been manually validated to be correct.
//! Unlike other scenarios, you are not allowed to make changes to this one, without explicit user permission, such as through the `AskUserQuestion` tool.
//!
//! Final tree (Conversation A):
//!
//!   root_user — parent: NULL (User)
//!     "I'm tracking three applications: a senior SWE role at Google, a staff SWE role at Meta, and a principal SWE role at Apple. Which one should I focus on?"
//!     ├── root_assistant (v1) → parent: root_user
//!     │   "Let's look at all three before deciding — the Google role is the strongest cultural fit, but the level of the Apple role is worth more in the long run."
//!     ├── google (v2) — branch(root_assistant) → parent: root_user
//!     │   "Start with Google: the senior SWE role fits your distributed-systems background, and that team is actively interviewing this quarter."
//!     │     └── google_why_fit — chat(google) → parent: google (User)
//!     │         "Why does the distributed-systems fit matter so much for the Google role?"
//!     │           ├── google_why_fit_reply (v1) — auto-reply → parent: google_why_fit
//!     │           └── google_compare (v2) — branch(google_why_fit_reply) → parent: google_why_fit
//!     │               "It's the one fit all three roles share — but Google is the only one hiring for it at your level, which is what makes it the strongest offer."
//!     ├── meta (v3) — branch(root_assistant) → parent: root_user
//!     │   "Meta is the safer play: the staff SWE role rewards the team-lead experience you've been building, even if the title is a step down from what you want."
//!     │     └── meta_title — chat(meta) → parent: meta (User)
//!     │         "What do you mean the Meta title is a step down?"
//!     │           └── meta_title_reply (v1) — auto-reply → parent: meta_title
//!     ├── apple (v4) — branch(root_assistant) → parent: root_user
//!     │   "Apple's principal SWE role is the stretch: it's the hardest to land, but it's the only one that puts you at principal level."
//!     │     └── apple_hardest — chat(apple) → parent: apple (User)
//!     │         "Why is the Apple principal role the hardest to land?"
//!     │           ├── apple_hardest_reply (v1) — auto-reply → parent: apple_hardest
//!     │           │     └── apple_org_lead — chat(apple_hardest_reply) → parent: apple_hardest_reply (User)
//!     │           │         "So for Apple, should I lead with the org design I did at my current company?"
//!     │           │           ├── apple_org_lead_reply (v1) — auto-reply → parent: apple_org_lead
//!     │           │           └── apple_org_design (v2) — branch(apple_org_lead_reply) → parent: apple_org_lead
//!     │           │               "Lead with the org design — it's the closest thing you have to principal-level evidence, and it reframes the gap as a different kind of leverage."
//!     │           └── apple_principal_gap (v2) — branch(apple_hardest_reply) → parent: apple_hardest
//!     │               "Because Apple isn't hiring for your current level — the principal bar assumes an org you haven't led yet, so every interview probes that gap."
//!     └── verdict (v5) — branch(root_assistant) → parent: root_user
//!         "Honestly, all three are strong — I'd push Google hardest, keep Meta warm, and treat Apple as the long shot."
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
        .root_user("I'm tracking three applications: a senior SWE role at Google, a staff SWE role at Meta, and a principal SWE role at Apple. Which one should I focus on?")
        .root_assy("Let's look at all three before deciding — the Google role is the strongest cultural fit, but the level of the Apple role is worth more in the long run.")
        // First-level branches: all siblings under root_user.
        // Each branch moves the viewed child to the new sibling, so re-view
        // root_assistant (as a user would) before branching from it again.
        .branch(BranchOp {
            target: "$root_assistant",
            assy: "$google",
            content: "Start with Google: the senior SWE role fits your distributed-systems background, and that team is actively interviewing this quarter.",
        })
        .switch_sibling("$google", 1)
        .branch(BranchOp {
            target: "$root_assistant",
            assy: "$meta",
            content: "Meta is the safer play: the staff SWE role rewards the team-lead experience you've been building, even if the title is a step down from what you want.",
        })
        .switch_sibling("$meta", 1)
        .branch(BranchOp {
            target: "$root_assistant",
            assy: "$apple",
            content: "Apple's principal SWE role is the stretch: it's the hardest to land, but it's the only one that puts you at principal level.",
        })
        .switch_sibling("$apple", 1)
        .branch(BranchOp {
            target: "$root_assistant",
            assy: "$verdict",
            content: "Honestly, all three are strong — I'd push Google hardest, keep Meta warm, and treat Apple as the long shot.",
        })
        // Navigate to google, then chat and branch there.
        .switch_sibling("$verdict", 2)
        .chat(ChatOp {
            target: "$google",
            message: "Why does the distributed-systems fit matter so much for the Google role?",
            user: "$google_why_fit",
            assy: "$google_why_fit_reply",
            tools: Vec::new(),
        })
        .branch(BranchOp {
            target: "$google_why_fit_reply",
            assy: "$google_compare",
            content: "It's the one fit all three roles share — but Google is the only one hiring for it at your level, which is what makes it the strongest offer.",
        })
        // Navigate to meta, then chat there.
        .switch_sibling("$google", 3)
        .chat(ChatOp {
            target: "$meta",
            message: "What do you mean the Meta title is a step down?",
            user: "$meta_title",
            assy: "$meta_title_reply",
            tools: Vec::new(),
        })
        // Navigate to apple, then chat there to create apple_hardest_reply.
        .switch_sibling("$meta", 4)
        .chat(ChatOp {
            target: "$apple",
            message: "Why is the Apple principal role the hardest to land?",
            user: "$apple_hardest",
            assy: "$apple_hardest_reply",
            tools: Vec::new(),
        })
        // apple_hardest_reply is now the current leaf — branch from it.
        .branch(BranchOp {
            target: "$apple_hardest_reply",
            assy: "$apple_principal_gap",
            content: "Because Apple isn't hiring for your current level — the principal bar assumes an org you haven't led yet, so every interview probes that gap.",
        })
        // Navigate back to apple_hardest_reply to chat and branch deeper.
        .switch_sibling("$apple_principal_gap", 1)
        .chat(ChatOp {
            target: "$apple_hardest_reply",
            message: "So for Apple, should I lead with the org design I did at my current company?",
            user: "$apple_org_lead",
            assy: "$apple_org_lead_reply",
            tools: Vec::new(),
        })
        .branch(BranchOp {
            target: "$apple_org_lead_reply",
            assy: "$apple_org_design",
            content: "Lead with the org design — it's the closest thing you have to principal-level evidence, and it reframes the gap as a different kind of leverage.",
        })
        // Navigate back to root_assistant for the next phase of the test.
        .switch_sibling("$apple", 1);

    // ── Clone for conversation B ───────────────────────────────────────

    let spec_b = spec_a.clone().with_name("DeepForest B").application_id("app-002");

    // ── Grow ───────────────────────────────────────────────────────────

    let forest = forest.grow(spec_a.clone()).await.grow(spec_b.clone()).await;

    // ── Assert ─────────────────────────────────────────────────────────

    // 34 messages total (17 per conversation)
    forest.assert_node_count(34);

    // Variant numbers
    forest.assert_variant("$root_assistant", 1);
    forest.assert_variant("$google", 2);
    forest.assert_variant("$google_why_fit_reply", 1);
    forest.assert_variant("$google_compare", 2);
    forest.assert_variant("$meta", 3);
    forest.assert_variant("$meta_title_reply", 1);
    forest.assert_variant("$apple", 4);
    forest.assert_variant("$apple_hardest_reply", 1);
    forest.assert_variant("$apple_org_lead_reply", 1);
    forest.assert_variant("$apple_org_design", 2);
    forest.assert_variant("$apple_principal_gap", 2);

    // Parent relationships — branching creates siblings of the target
    // (same parent as target), not children of the target.
    // First-level branches are siblings of root_assistant under root_user.
    forest.assert_parent("$google", "$root_user");
    forest.assert_parent("$meta", "$root_user");
    forest.assert_parent("$apple", "$root_user");
    // Chat-created user messages have the branch as parent.
    forest.assert_parent("$google_why_fit", "$google");
    forest.assert_parent("$meta_title", "$meta");
    forest.assert_parent("$apple_hardest", "$apple");
    forest.assert_parent("$apple_org_lead", "$apple_hardest_reply");
    // Nested branches are siblings of their target under the target's parent.
    forest.assert_parent("$google_why_fit_reply", "$google_why_fit");
    forest.assert_parent("$google_compare", "$google_why_fit");
    forest.assert_parent("$meta_title_reply", "$meta_title");
    forest.assert_parent("$apple_hardest_reply", "$apple_hardest");
    forest.assert_parent("$apple_org_lead_reply", "$apple_org_lead");
    forest.assert_parent("$apple_org_design", "$apple_org_lead");
    forest.assert_parent("$apple_principal_gap", "$apple_hardest");

    // Child counts.
    forest.assert_child_count("$root_user", 5); // root_assistant + google + meta + apple + verdict
    forest.assert_child_count("$google_why_fit", 2); // google_why_fit_reply + google_compare
    forest.assert_child_count("$meta_title", 1); // meta_title_reply
    forest.assert_child_count("$apple_hardest", 2); // apple_hardest_reply + apple_principal_gap
    forest.assert_child_count("$apple_org_lead", 2); // apple_org_lead_reply + apple_org_design

    // Content assertions
    forest.assert_reply_contains("$google_why_fit_reply", "Google");
    forest.assert_reply_contains("$meta_title_reply", "Meta");
    forest.assert_reply_contains("$apple_org_lead_reply", "Apple");

    // Structure comparison between conversations
    forest.assert_same_structure(spec_a, spec_b);
}
