//! Migration pins (plan 0024): direct-SQL regression tests for the schema
//! invariants the handlers rely on —
//!
//! 1. FK: `conversation_messages.conversation_id` must reference an
//!    existing conversation. Enforcement is explicit in code
//!    (`foreign_keys(true)` on the pool) — this pins that a violation
//!    actually fails, so a library/URL change that disables the pragma
//!    breaks here.
//! 2. UNIQUE: `(parent_message_id, variant)` is unique (migration 0011) —
//!    the bvcv contract assumes siblings of the same parent carry distinct
//!    variants.
//! 3. CHECK: `conversations.kind` is restricted to `('chat','insight')`
//!    (migration 0019) — the sidebar and the Insights view filter on this
//!    literal set, so a value outside it must be rejected by the engine.
//!
//! Each test is self-contained in a transaction that is dropped without
//! committing: the rollback is the cleanup, so the dev DB is left
//! untouched (no pre-existing rows needed, no trace left).

use crate::testkit::get_db_pool;

/// FK pin: a `conversation_messages` row whose `conversation_id` references
/// a nonexistent conversation must be REJECTED — FK enforcement is on for
/// every pool connection (`foreign_keys(true)`), not riding on a library
/// default.
#[tokio::test]
async fn test_fk_conversation_id_rejects_orphan_message() {
    let pool = get_db_pool().await;
    let mut tx = pool.begin().await.expect("begin tx");

    let orphan_insert = sqlx::query!(
        r#"INSERT INTO conversation_messages
               (id, conversation_id, role, content, parent_message_id, variant)
           VALUES (?, ?, 'user', 'orphan pin', NULL, 1)"#,
        uuid::Uuid::new_v4().to_string(),
        uuid::Uuid::new_v4().to_string(),
    )
    .execute(&mut *tx)
    .await;

    let err = orphan_insert
        .expect_err("insert with a nonexistent conversation_id must fail");
    assert!(
        err.to_string().contains("FOREIGN KEY constraint failed"),
        "expected a FOREIGN KEY failure, got: {err}"
    );

    // Drop the tx without committing: the rollback is the cleanup.
    drop(tx);
}

/// UNIQUE pin: two messages with the same `(parent_message_id, variant)`
/// must be REJECTED — the sibling-uniqueness invariant (migration 0011) the
/// bvcv contract assumes. Self-contained: fresh conversation, fresh parent,
/// first child OK, second child with the same variant fails.
#[tokio::test]
async fn test_unique_parent_variant_rejects_duplicate_sibling() {
    let pool = get_db_pool().await;
    let mut tx = pool.begin().await.expect("begin tx");

    let conv_id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        r#"INSERT INTO conversations (id, title, model_id)
           VALUES (?, 'unique pin', 'test-model')"#,
        conv_id,
    )
    .execute(&mut *tx)
    .await
    .expect("insert pin conversation");

    let parent_id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        r#"INSERT INTO conversation_messages
               (id, conversation_id, role, content, parent_message_id, variant)
           VALUES (?, ?, 'user', 'pin parent', NULL, 1)"#,
        parent_id,
        conv_id,
    )
    .execute(&mut *tx)
    .await
    .expect("insert pin parent message");

    let first_child = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        r#"INSERT INTO conversation_messages
               (id, conversation_id, role, content, parent_message_id, variant)
           VALUES (?, ?, 'assistant', 'pin child 1', ?, 1)"#,
        first_child,
        conv_id,
        parent_id,
    )
    .execute(&mut *tx)
    .await
    .expect("insert first pin child");

    let dup_child = uuid::Uuid::new_v4().to_string();
    let dup_insert = sqlx::query!(
        r#"INSERT INTO conversation_messages
               (id, conversation_id, role, content, parent_message_id, variant)
           VALUES (?, ?, 'assistant', 'pin child 2', ?, 1)"#,
        dup_child,
        conv_id,
        parent_id,
    )
    .execute(&mut *tx)
    .await;

    let err = dup_insert
        .expect_err("second child with the same (parent, variant) must fail");
    assert!(
        err.to_string().contains("UNIQUE constraint failed"),
        "expected a UNIQUE failure, got: {err}"
    );

    // Drop the tx without committing: the rollback is the cleanup.
    drop(tx);
}

/// CHECK pin: a `conversations` row with a `kind` outside `('chat','insight')`
/// must be REJECTED (migration 0019) — the sidebar and the Insights view filter
/// on this literal set, so the engine (not app code) is the authority. The valid
/// literals `'chat'` and `'insight'` are exercised by the `kind` integration
/// tests (plan 0046 D3); this pin only guards the negative path.
#[tokio::test]
async fn test_kind_check_rejects_unknown_kind() {
    let pool = get_db_pool().await;
    let mut tx = pool.begin().await.expect("begin tx");

    let bad_insert = sqlx::query!(
        r#"INSERT INTO conversations (id, title, model_id, kind)
           VALUES (?, 'kind pin', 'test-model', 'bogus')"#,
        uuid::Uuid::new_v4().to_string(),
    )
    .execute(&mut *tx)
    .await;

    let err = bad_insert
        .expect_err("insert with a kind outside ('chat','insight') must fail");
    assert!(
        err.to_string().contains("CHECK constraint failed"),
        "expected a CHECK failure, got: {err}"
    );

    // Drop the tx without committing: the rollback is the cleanup.
    drop(tx);
}
