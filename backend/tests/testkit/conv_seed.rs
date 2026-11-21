//! Declarative conversation-state seeding (plan 0134 I5/D1).
//!
//! Absorbs the raw-SQL setup idioms previously scattered across the test
//! suite as local helper copies: `pre_create_conversation` (e.g.
//! `generation_guard/mod.rs`) and `seed_childless_u` (e.g.
//! `run_continuation/op_legality.rs`). Every test pre-creates its own
//! conversation / childless U so the id is known before any operation runs.
//!
//! Contract: `seed_conversation` RETURNS an armed `ConvGuard` (the caller
//! keeps it alive; teardown = the guard's Drop, which stops + deletes the
//! conversation) — the conversation is guarded from the instant it is seeded.
//! `seed_childless_u` returns a bare id (its conversation is the caller's
//! already-guarded one, so it arms no guard of its own). `model_id` is fixed
//! to `'mock-chat-v1'` (mock-only test DB). "Childless U" means a user node
//! with no children: role `'user'`, content_type `'text'`, no parent, variant
//! 0, no run (`run_id` NULL), bvcv 1, no stop reason.

use super::conv_guard::ConvGuard;

/// Pre-create a conversation with a fresh UUID and the mock chat model,
/// returning `(id, guard)`: the id and an armed `ConvGuard` (already tracking
/// the id) that the caller keeps alive — teardown is the guard's Drop. Same
/// convention as the absorbed local helpers: every test pre-creates its own
/// conversation so the id is known for cleanup even when a generation is in
/// flight.
///
/// The seed's INSERT does not set `updated_at`, so it stays at the migration
/// placeholder `'1970-01-01 00:00:00'` until the first content commit bumps it.
pub async fn seed_conversation(pool: &sqlx::sqlite::SqlitePool, title: &str) -> (String, ConvGuard) {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(r#"INSERT INTO conversations (id, title, model_id) VALUES (?, ?, 'mock-chat-v1')"#, &id, title)
        .execute(pool)
        .await
        .expect("seed the conversation");
    let mut guard = ConvGuard::new();
    guard.track(&id);
    (id, guard)
}

/// Seed a CHILDLESS U (a run that never started — the D4 leaf the run's phase
/// has not reached): a user node with no children, run_id NULL, variant 0. A
/// childless U is not reachable via a mid-run drop (whose earliest committed
/// leaf is a C), so it is seeded directly as the pre-existing state an op is
/// exercised against — the same as `seed_conversation` seeding the
/// conversation itself. Returns the U's id.
pub async fn seed_childless_u(pool: &sqlx::sqlite::SqlitePool, conv_id: &str, content: &str) -> String {
    let u_id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content, content_type, parent_message_id, variant, run_id, branch_viewed_child_variant, stop_reason)
         VALUES (?, ?, 'user', ?, 'text', NULL, 0, NULL, 1, NULL)",
        &u_id,
        &conv_id,
        &content
    )
    .execute(pool)
    .await
    .expect("seed the childless U");
    u_id
}

/// Encoded content of a childless U seeded to exercise the mock
/// continuation seam: a single text block `[MOCK_CONTINUATION]` (the wire
/// format the mock provider reads to resume a conversation). Baked as a
/// const so test bodies don't repeat the raw string.
pub const MOCK_CONTINUATION_CONTENT: &str = "[{\"type\":\"text\",\"text\":\"[MOCK_CONTINUATION]\"}]";

/// Encoded content for the `[MOCK_STALE]` seam: a single text block
/// `[MOCK_STALE:<app_id>:2]` — the application marker with 2 pauses (every
/// test using the seam pauses twice, so the `2` is baked in).
pub fn mock_stale_content(app_id: &str) -> String {
    format!(r#"[{{"type":"text","text":"{}"}}]"#, super::mock::stale(app_id, Some(2)))
}
