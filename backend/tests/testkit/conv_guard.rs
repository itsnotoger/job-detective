//! A drop guard that deterministically stops any in-flight generation a test
//! left running and deletes every conversation the test created — whether the
//! test succeeded or panicked.
//!
//! Why this exists (plan 0111 D6): a generation OUTLIVES its client
//! connection. A test that starts a generation (chat / continue / branch) and
//! then ends — especially one that aborts the client mid-flight via
//! `[MOCK_HANG]` — leaves the generation task running. The old end-of-test
//! `cleanup_conversation_and_apps` call is (a) skipped on panic and (b) races
//! the still-running generation, which re-commits rows after the cleanup has
//! already run. Together those leak orphan `conversations` rows into the
//! production DB the suite runs against.
//!
//! This guard fixes both: `Drop` runs on every path (success AND panic), and
//! it first signals the D5 `POST /conversations/:id/stop` to each tracked
//! conversation — aborting any in-flight generation so it commits no further
//! rows — before it deletes the conversation. A stopped generation discards
//! its in-progress unit and ends at its leaf, so the delete cannot race it.
//!
//! `Drop::drop` is synchronous, but the stop / deletes are async. A fresh
//! runtime cannot be `block_on`-ed on the test's own thread (the test already
//! runs inside a `#[tokio::test]` runtime, and starting a runtime from within
//! one panics), so they run on a fresh `std::thread` and `Drop` waits for it.
//! A failure is reported to stderr but never panics: a cleanup failure must
//! not mask the test's own result (and a panic in `drop` mid-unwind is
//! undefined behaviour).
//!
//! The pool is built FRESH on the fresh runtime (and the `reqwest::Client` is
//! created there too): tokio I/O resources are bound to the runtime that
//! created them, so a pool or client from the test's runtime driven from the
//! second runtime would hang. `.enable_all()` is required because the guard
//! does real HTTP (the `/stop` call) in addition to SQLite, unlike the
//! DB-only guards (e.g. `Forest::drop`).

use std::str::FromStr;

/// Registers conversation ids for stop + deletion at drop time.
///
/// Every conversation a test brings into existence (pre-created, forked, or
/// returned by a chat turn) should be registered through [`ConvGuard::track`];
/// the guard stops any in-flight generation for them and deletes the rows
/// (messages + the linked applications + the conversation) when it drops.
pub struct ConvGuard {
    conversation_ids: Vec<String>,
}

impl ConvGuard {
    pub fn new() -> Self {
        Self { conversation_ids: Vec::new() }
    }

    /// Register a conversation for stop + deletion at drop time. Idempotent in
    /// effect (deleting an already-deleted row is a no-op), so tracking the
    /// same id twice is harmless.
    pub fn track(&mut self, conversation_id: &str) {
        self.conversation_ids.push(conversation_id.to_string());
    }
}

impl Drop for ConvGuard {
    fn drop(&mut self) {
        if self.conversation_ids.is_empty() {
            return;
        }
        let ids = std::mem::take(&mut self.conversation_ids);
        let backend_url = crate::testkit::get_backend_url();
        let database_url = crate::testkit::load_db_url();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // `.enable_all()`: the guard does real HTTP (`/stop`) as well as
            // SQLite, so the I/O driver must be present (DB-only guards need
            // only `.enable_time()`).
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() {
                rt.block_on(async {
                    // (1) D6: stop each tracked conversation's in-flight
                    //     generation BEFORE deleting, so the task commits no
                    //     further rows and the delete does not race it.
                    //     Best-effort: a 409 (idle), 404 (unknown), or a
                    //     transport error (backend down) are all ignored — a
                    //     stop failure must neither mask the test result nor
                    //     block the delete.
                    let client = reqwest::Client::new();
                    for id in &ids {
                        let _ = client.post(format!("{backend_url}/conversations/{id}/stop")).send().await;
                    }
                    // (2) Delete the conversations + their messages + any
                    //     application linked via `conversation_applications`
                    //     (a separate table, not cascaded). Robust to a partial
                    //     run: it deletes whatever exists, leaving no orphans.
                    let options = match sqlx::sqlite::SqliteConnectOptions::from_str(&database_url) {
                        Ok(options) => options.foreign_keys(true),
                        Err(err) => {
                            eprintln!("ConvGuard::drop: invalid database URL: {err}");
                            return;
                        }
                    };
                    match sqlx::SqlitePool::connect_with(options).await {
                        Ok(pool) => {
                            for id in &ids {
                                let app_ids: Vec<String> = match sqlx::query_scalar!(
                                    "SELECT application_id FROM conversation_applications WHERE conversation_id = ?",
                                    id
                                )
                                .fetch_all(&pool)
                                .await
                                {
                                    Ok(app_ids) => app_ids,
                                    Err(err) => {
                                        eprintln!(
                                            "ConvGuard::drop: failed to query \
                                                 linked applications for {id}: {err}"
                                        );
                                        Vec::new()
                                    }
                                };
                                for app_id in &app_ids {
                                    if let Err(err) = sqlx::query!("DELETE FROM applications WHERE id = ?", app_id)
                                        .execute(&pool)
                                        .await
                                    {
                                        eprintln!("ConvGuard::drop: failed to delete application {app_id}: {err}");
                                    }
                                }
                                if let Err(err) =
                                    sqlx::query!("DELETE FROM conversation_messages WHERE conversation_id = ?", id)
                                        .execute(&pool)
                                        .await
                                {
                                    eprintln!(
                                        "ConvGuard::drop: failed to delete messages \
                                         for {id}: {err}"
                                    );
                                }
                                if let Err(err) =
                                    sqlx::query!("DELETE FROM conversations WHERE id = ?", id).execute(&pool).await
                                {
                                    eprintln!(
                                        "ConvGuard::drop: failed to delete \
                                         conversation {id}: {err}"
                                    );
                                }
                            }
                        }
                        Err(err) => {
                            eprintln!("ConvGuard::drop: failed to connect for cleanup: {err}");
                        }
                    }
                });
            } else {
                eprintln!(
                    "ConvGuard::drop: failed to build a tokio runtime — \
                     conversations not stopped/deleted: {ids:?}"
                );
            }
            let _ = tx.send(());
        });
        // Block until the stop + cleanup thread finishes, so the rows are gone
        // before the test is considered done (and before a "no leftover"
        // assertion can run).
        let _ = rx.recv();
    }
}
