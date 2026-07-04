//! Forest orchestrator: bootstrap, grow, and assert conversation trees.
//!
//! Provides [`Forest`] for multi-conversation orchestration with RAII cleanup.
//! The `Forest` struct is defined here; its implementation is split across
//! companion modules:
//!
//! - [`forest_grow`] — bootstrap, tree growth, navigation simulation
//! - [`forest_assert`] — typed assertions against DB state

use std::collections::HashMap;

use reqwest::Client;

use super::tree_spec::BranchCtx;
use super::tree_state::Tree;
use super::TEST_CONVERSATION_ID;

// ── Forest ─────────────────────────────────────────────────────────────

/// Multi-conversation test orchestrator.
///
/// Phases:
/// 1. **Bootstrap**: `check_backend()`, `assert_clean().await`
/// 2. **Grow**: `grow(spec).await` — walks tree, emits HTTP, records IDs
/// 3. **Assert**: `assert_*()` — typed assertions against DB
pub struct Forest {
    pub client: Client,
    pub base_url: String,
    /// All grown trees keyed by conversation_id.
    pub trees: HashMap<String, Tree>,
    /// All branch contexts keyed by conversation_id.
    pub branches: HashMap<String, BranchCtx>,
    /// Mapping from spec name to conversation_id.
    pub name_to_id: HashMap<String, String>,
    /// Conversation IDs to clean up on drop.
    cleanup_ids: Vec<String>,
}

// Delegate to impl blocks in companion modules.

impl Forest {
    /// Create a new forest. Call `.check_backend().assert_clean().await` next.
    pub fn new() -> Self {
        Self {
            client: Client::new(),
            base_url: String::new(),
            trees: HashMap::new(),
            branches: HashMap::new(),
            name_to_id: HashMap::new(),
            cleanup_ids: vec![TEST_CONVERSATION_ID.to_string()],
        }
    }

    /// Register a conversation ID for cleanup on drop.
    #[allow(dead_code)]
    pub(super) fn push_cleanup(&mut self, id: String) {
        self.cleanup_ids.push(id);
    }
}

// ── Forest Drop ────────────────────────────────────────────────────────

impl Drop for Forest {
    fn drop(&mut self) {
        // Clean up any conversations we created so subsequent tests
        // don't hit stale data.
        //
        // We use a thread + mpsc channel (not a sleep) to guarantee
        // the cleanup finishes before Drop returns. A new runtime is
        // created in the thread because the test's runtime may be
        // shutting down and cannot nest a second runtime.
        let ids = std::mem::take(&mut self.cleanup_ids);
        if ids.is_empty() {
            return;
        }
        let database_url = super::load_db_url();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .expect("build tokio runtime for Forest cleanup");
            rt.block_on(async {
                let pool = sqlx::SqlitePool::connect(&database_url)
                    .await
                    .expect("connect to DB for Forest cleanup");
                for id in &ids {
                    let _ = sqlx::query!(
                        "DELETE FROM conversation_messages WHERE conversation_id = ?",
                        id
                    )
                    .execute(&pool)
                    .await;
                    let _ = sqlx::query!(
                        "DELETE FROM conversations WHERE id = ?",
                        id
                    )
                    .execute(&pool)
                    .await;
                }
            });
            let _ = tx.send(());
        });
        // Block until the cleanup thread finishes — guarantees the
        // database is clean before any subsequent test starts.
        let _ = rx.recv();
    }
}
