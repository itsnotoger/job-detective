//! Declarative conversation-state seeding (plan 0134 I5/D1).
//!
//! Absorbs the raw-SQL setup idioms previously scattered across the test
//! suite as local helper copies: `pre_create_conversation` (e.g.
//! `generation_guard/mod.rs`) and `seed_childless_u` (e.g.
//! `run_continuation/op_legality.rs`). Every test pre-creates its own
//! conversation / childless U so the id is known before any operation runs.
//!
//! Contract: these functions only CREATE rows — callers are responsible for
//! teardown via `ConvGuard::track` (see `conv_guard.rs`), registering every
//! conversation a test brings into existence. `model_id` is fixed to
//! `'mock-chat-v1'` (mock-only test DB). "Childless U" means a user node
//! with no children: role `'user'`, content_type `'text'`, no parent,
//! variant 0, no run (`run_id` NULL), bvcv 1, no stop reason.

/// Pre-create a conversation with a fresh UUID and the mock chat model,
/// returning its id. Same convention as the absorbed local helpers: every
/// test pre-creates its own conversation so the id is known for cleanup even
/// when a generation is in flight.
pub async fn seed_conversation(pool: &sqlx::sqlite::SqlitePool, title: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(r#"INSERT INTO conversations (id, title, model_id) VALUES (?, ?, 'mock-chat-v1')"#, &id, title)
        .execute(pool)
        .await
        .expect("seed the conversation");
    id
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
