use crate::testkit::get_db_pool;

#[tokio::test]
async fn test_fk_conversation_id_rejects_orphan_message() {
    let pool = get_db_pool().await;
    let mut tx = pool.begin().await.expect("begin tx");

    let orphan_insert = sqlx::query!(
        r#"INSERT INTO conversation_messages
               (id, conversation_id, role, parent_message_id, variant, stop_reason)
           VALUES (?, ?, 'user', NULL, 1, NULL)"#,
        uuid::Uuid::new_v4().to_string(),
        uuid::Uuid::new_v4().to_string(),
    )
    .execute(&mut *tx)
    .await;

    let err = orphan_insert.expect_err("insert with a nonexistent conversation_id must fail");
    assert!(err.to_string().contains("FOREIGN KEY constraint failed"), "expected a FOREIGN KEY failure, got: {err}");

    drop(tx);
}

#[tokio::test]
async fn test_unique_parent_variant_rejects_duplicate_sibling() {
    let pool = get_db_pool().await;
    let mut tx = pool.begin().await.expect("begin tx");

    let conv_id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        r#"INSERT INTO conversations (id, title, model_id)
           VALUES (?, 'unique pin', 'mock-chat-v1')"#,
        conv_id,
    )
    .execute(&mut *tx)
    .await
    .expect("insert pin conversation");

    let parent_id = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        r#"INSERT INTO conversation_messages
               (id, conversation_id, role, parent_message_id, variant, stop_reason)
           VALUES (?, ?, 'user', NULL, 1, NULL)"#,
        parent_id,
        conv_id,
    )
    .execute(&mut *tx)
    .await
    .expect("insert pin parent message");

    let first_child = uuid::Uuid::new_v4().to_string();
    sqlx::query!(
        r#"INSERT INTO conversation_messages
               (id, conversation_id, role, parent_message_id, variant)
           VALUES (?, ?, 'assistant', ?, 1)"#,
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
               (id, conversation_id, role, parent_message_id, variant)
           VALUES (?, ?, 'assistant', ?, 1)"#,
        dup_child,
        conv_id,
        parent_id,
    )
    .execute(&mut *tx)
    .await;

    let err = dup_insert.expect_err("second child with the same (parent, variant) must fail");
    assert!(err.to_string().contains("UNIQUE constraint failed"), "expected a UNIQUE failure, got: {err}");

    drop(tx);
}

#[tokio::test]
async fn test_kind_check_rejects_unknown_kind() {
    let pool = get_db_pool().await;
    let mut tx = pool.begin().await.expect("begin tx");

    let bad_insert = sqlx::query!(
        r#"INSERT INTO conversations (id, title, model_id, kind)
           VALUES (?, 'kind pin', 'mock-chat-v1', 'bogus')"#,
        uuid::Uuid::new_v4().to_string(),
    )
    .execute(&mut *tx)
    .await;

    let err = bad_insert.expect_err("insert with a kind outside ('chat','insight') must fail");
    assert!(err.to_string().contains("CHECK constraint failed"), "expected a CHECK failure, got: {err}");

    drop(tx);
}

#[tokio::test]
async fn test_negative_count_check_rejects_negative_applicants() {
    let pool = get_db_pool().await;
    let mut tx = pool.begin().await.expect("begin tx");

    let bad_insert = sqlx::query!(
        r#"INSERT INTO applications (id, company_name, job_title, action_state, revision, applicants)
           VALUES (?, 'count pin', 'count role', 'to_apply', 1, -1)"#,
        uuid::Uuid::new_v4().to_string(),
    )
    .execute(&mut *tx)
    .await;

    let err = bad_insert.expect_err("insert with a negative applicants count must fail");
    assert!(err.to_string().contains("CHECK constraint failed"), "expected a CHECK failure, got: {err}");

    drop(tx);
}
