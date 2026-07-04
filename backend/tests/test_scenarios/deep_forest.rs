//! DeepForest: wide-deep conversation tree across two conversations.
//!
//! SPEC:
//!   Conversation A (application_id = "app-001"):
//!     root_user → root_assistant (v1)
//!       ├── branch(root_assistant) → alt_a (v2)
//!       │     ├── branch(alt_a) → alt_a1 (v3)
//!       │     └── branch(alt_a) → alt_a2 (v3)
//!       ├── branch(root_assistant) → mid_a (v2)
//!       │     └── branch(mid_a) → mid_a1 (v3)
//!       ├── branch(root_assistant) → deep_a (v2)
//!       │     ├── branch(deep_a) → deep_a1 (v3)
//!       │     └── branch(deep_a1) → deep_a11 (v4)
//!       └── branch(root_assistant) → unnamed (v2)
//!
//!   Conversation B (application_id = "app-002"): same structure
//!
//!   Total: 22 messages (11 per conversation), 4 depth levels, 3 sibling groups.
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

    // Branches use `.name()` to set explicit labels (required for assertions).
    // The branch API creates only assistant messages, so no `.user()` calls.
    let spec_a = TreeSpec::new("DeepForest A")
        .application_id("app-001")
        .root_user("Analyze these applications")
        .root_assy("Here are my findings.")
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
        // Nested branches off alt_a
        .branch("$alt_a", |b| {
            b.name("alt_a1").assy("Deep dive on the Google candidate: senior engineer.");
        })
        .branch("$alt_a", |b| {
            b.name("alt_a2").assy("Comparison of candidate 1 vs others.");
        })
        // Nested branch off mid_a
        .branch("$mid_a", |b| {
            b.name("mid_a1").assy("Deep dive on the Meta candidate: staff engineer.");
        })
        // Nested branches (deep_a → deep_a1 → deep_a11)
        .branch("$deep_a", |b| {
            b.name("deep_a1").assy("Deep analysis of the Apple candidate: principal engineer.");
        })
        .branch("$deep_a1", |b| {
            b.name("deep_a11").assy("Apple: principal engineer, strong candidate.");
        });

    // ── Clone for conversation B ───────────────────────────────────────

    let spec_b = spec_a.clone().with_name("DeepForest B").application_id("app-002");

    // ── Grow ───────────────────────────────────────────────────────────

    let forest = forest.grow(&spec_a).await.grow(&spec_b).await;

    // ── Assert ─────────────────────────────────────────────────────────

    // 22 messages total (11 per conversation)
    forest.assert_node_count(22);

    // Variant numbers
    forest.assert_variant("$root_assistant", 1);
    forest.assert_variant("$alt_a", 2);
    forest.assert_variant("$alt_a1", 3);
    forest.assert_variant("$alt_a2", 3);
    forest.assert_variant("$mid_a", 2);
    forest.assert_variant("$mid_a1", 3);
    forest.assert_variant("$deep_a", 2);
    forest.assert_variant("$deep_a1", 3);
    forest.assert_variant("$deep_a11", 4);

    // Parent relationships
    forest.assert_parent("$alt_a", "$root_assistant");
    forest.assert_parent("$alt_a1", "$alt_a");
    forest.assert_parent("$alt_a2", "$alt_a");
    forest.assert_parent("$mid_a", "$root_assistant");
    forest.assert_parent("$mid_a1", "$mid_a");
    forest.assert_parent("$deep_a", "$root_assistant");
    forest.assert_parent("$deep_a1", "$deep_a");
    forest.assert_parent("$deep_a11", "$deep_a1");

    // Sibling counts
    forest.assert_sibling_count("$root_assistant", 4);
    forest.assert_sibling_count("$alt_a", 2);
    forest.assert_sibling_count("$mid_a", 1);
    forest.assert_sibling_count("$deep_a", 1);

    // Content assertions
    forest.assert_reply_contains("$alt_a1", "Google");
    forest.assert_reply_contains("$mid_a1", "Meta");
    forest.assert_reply_contains("$deep_a11", "Apple");

    // Structure comparison between conversations
    forest.assert_same_structure(spec_a, spec_b);
}
