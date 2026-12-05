//! Drop guard: on every test exit path (success or panic) it first
//! signals `POST /conversations/:id/stop` to each tracked conversation
//! and only then deletes them — a generation OUTLIVES its client
//! connection, so an in-flight generation must be stopped first or it
//! re-commits rows after cleanup and leaks orphan conversations.

use std::str::FromStr;

pub struct ConvGuard {
    conversation_ids: Vec<String>,
}

impl ConvGuard {
    pub fn new() -> Self {
        Self { conversation_ids: Vec::new() }
    }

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
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() {
                rt.block_on(async {
                    let client = reqwest::Client::new();
                    for id in &ids {
                        let _ = client.post(format!("{backend_url}/conversations/{id}/stop")).send().await;
                    }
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
        let _ = rx.recv();
    }
}
