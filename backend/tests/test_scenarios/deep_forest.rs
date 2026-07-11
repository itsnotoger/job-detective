//! DeepForest: wide-deep conversation tree across two conversations.
//!
//! Branching creates siblings (same parent as target). Chats create children
//! (user message → assistant auto-reply, parent = target). Together they produce depth.
//!
//! Variant = sibling position (1-indexed). First sibling = v1, second = v2, etc.
//! Variant is irrelevant on user messages.
//!
//! Key invariant: to create depth, branch from the auto-reply that follows a user
//! message (e.g., branch("$alt_a1") creates alt_a2 under alt_a_user). Branching
//! from the user message itself would create a sibling of the parent assistant —
//! that's width, not depth. User messages have no siblings; they are created by
//! chat and always have exactly one auto-reply.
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
//!     └── unnamed (v5) — branch(root_assistant) → parent: root_user
//!
//!   Conversation B (application_id = "app-002"): identical structure
//!
//!   Total: 34 messages (17 per conversation), 5 depth levels at deepest.
//!
//! PRECONDITION: No stale test conversation in DB.

use crate::testkit::{Forest, ForestAssert, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_deep_forest() {
    // ── Bootstrap ──────────────────────────────────────────────────────

    let forest = Forest::new()
        .check_backend()
        .await
        .assert_clean()
        .await;

    // ── Declare spec A ─────────────────────────────────────────────────

    // Branches use `.name()` to set explicit labels on the assistant message.
    // Chats use `.name_user()` for the user message and `.name()` for the
    // auto-reply — same `.name()` convention as `.branch()`.
    let spec_a = TreeSpec::new("DeepForest A")
        .application_id("app-001")
        .root_user("Analyze these applications")
        .root_assy("Here are my findings.")
        // First-level branches: all siblings under root_user
        .branch("$root_assistant", |b| {
            b.name("alt_a").assy("Candidate 1: Google, senior engineer");
        })
        .branch("$root_assistant", |b| {
            b.name("mid_a").assy("Candidate 2: Meta, staff engineer");
        })
        .branch("$root_assistant", |b| {
            b.name("deep_a").assy("Candidate 3: Apple, principal engineer");
        })
        .branch("$root_assistant", |b| {
            b.assy("Both strong; candidate 1 has more experience.");
        })
        // Navigate to alt_a, then chat and branch there.
        .switch_sibling("$alt_a", 2)
        .chat("$alt_a", "Tell me more about the Google candidate", |c| {
            c.name_user("alt_a_user").name("alt_a1").take()
        })
        .branch("$alt_a1", |b| {
            b.name("alt_a2").assy("Comparison of candidate 1 vs others.");
        })
        // Navigate to mid_a, then chat there.
        .switch_sibling("$mid_a", 3)
        .chat("$mid_a", "Tell me more about the Meta candidate", |c| {
            c.name_user("mid_a_user").name("mid_a1").take()
        })
        // Navigate to deep_a, then chat there to create deep_a1.
        .switch_sibling("$deep_a", 4)
        .chat("$deep_a", "Tell me more about the Apple candidate", |c| {
            c.name_user("deep_a_user").name("deep_a1").take()
        })
        // deep_a1 is now the current leaf — branch from it.
        .branch("$deep_a1", |b| {
            b.name("deep_a2").assy("Secondary analysis of the Apple candidate.");
        })
        // Navigate back to deep_a1 to chat and branch deeper.
        .switch_sibling("$deep_a1", 1)
        .chat("$deep_a1", "Go deeper on the Apple candidate", |c| {
            c.name_user("deep_a1_user").name("deep_a11").take()
        })
        .branch("$deep_a11", |b| {
            b.name("deep_a12").assy("Alternative analysis of the Apple candidate.");
        });

    // ── Clone for conversation B ───────────────────────────────────────

    let spec_b = spec_a.clone().with_name("DeepForest B").application_id("app-002");

    // ── Grow ───────────────────────────────────────────────────────────

    let forest = forest.grow(&spec_a).await.grow(&spec_b).await;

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
    forest.assert_sibling_count("$root_user", 5); // root_assistant + alt_a + mid_a + deep_a + unnamed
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
