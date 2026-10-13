//! Forest orchestrator: bootstrap, grow, and assert conversation trees.
//!
//! Provides [`Forest`] for multi-conversation orchestration with RAII cleanup.
//! The `Forest` struct is defined here; its implementation is split across
//! companion modules:
//!
//! - [`forest_grow`] — bootstrap, tree growth, navigation simulation
//! - [`forest_assert`] — typed assertions against DB state

use std::collections::HashMap;
use std::str::FromStr;

use reqwest::Client;

use super::forest_grow::ForestGrow;
use super::tree_spec::BranchCtx;
use super::tree_state::Tree;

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
    /// Application IDs (created for the FK when a spec carries one) to clean
    /// up on drop, after their conversations.
    cleanup_app_ids: Vec<String>,
    /// ID of the first conversation grown (for tests that target "the" conversation).
    pub first_conv_id: Option<String>,
    /// The testkit's tracked navigation state — the first conversation's
    /// complete dense `branch_viewed_child_variant` map, label-keyed.
    ///
    /// Dense: every node with ≥1 child → the viewed child's variant,
    /// including `=1` entries; leaves carry no entry. This is what every
    /// edit op (chat/branch/edit/delete/fork) sends as the request's
    /// `branch_viewed_child_variant` payload (translated label→UUID), and
    /// it is wholesale-replaced from each edit op's response (including the
    /// conversation-creating chat); `switch_sibling` updates exactly one
    /// value and never creates entries.
    ///
    /// Tracked per first conversation: `grow()` clears it at the start of
    /// each conversation (a fresh conversation has no viewed-child state),
    /// then builds it up as ops are replayed. Fork clones' bvcv lives in
    /// their `Tree`, not here. This is the testkit's authoritative
    /// in-memory navigation state (the frontend's analog); it is persisted
    /// to the DB only via edit ops.
    ///
    /// `PUT /conversations/:id/view` is a FRONTEND-ONLY persistence surface
    /// (durable browser navigation, plan 0033) — do NOT add a testkit method
    /// that calls it to set navigation state: a test must navigate there
    /// (edit ops + `switch_sibling`), never write the state it wants.
    pub branch_viewed_child_variant: std::collections::HashMap<String, i64>,
}

// Delegate to impl blocks in companion modules.

impl Forest {
    /// Create a new forest. Call `.check_backend().assert_clean().await` next.
    pub fn new() -> Self {
        Self {
            // A per-request timeout (2026-10-13 diagnosis, component B): the
            // shared client previously had none, so a wedged request (stuck
            // keep-alive pool) hung the caller to the runner's 240s limit.
            // 60s is well under that and well above the slowest legitimate
            // local-mock request, so it cannot flake the suite.
            client: Client::builder()
                .timeout(std::time::Duration::from_secs(60))
                .build()
                .expect("build the testkit shared reqwest client"),
            base_url: String::new(),
            trees: HashMap::new(),
            branches: HashMap::new(),
            name_to_id: HashMap::new(),
            cleanup_ids: Vec::new(),
            cleanup_app_ids: Vec::new(),
            first_conv_id: None,
            branch_viewed_child_variant: std::collections::HashMap::new(),
        }
    }

    /// Create a forest with the backend checked and the DB verified clean
    /// (i.e. `new().check_backend().assert_clean()`).
    pub async fn fresh() -> Self {
        Self::new().check_backend().await.assert_clean().await
    }

    /// The tree for the first grown conversation.
    ///
    /// Panics if no conversation has been grown yet.
    pub fn first_tree(&self) -> &Tree {
        let conv_id = self.first_conv_id();
        self.trees.get(&conv_id).unwrap_or_else(|| panic!("no tree found for first conversation {conv_id}"))
    }

    /// The ID of the first grown conversation.
    ///
    /// Panics if no conversation has been grown yet.
    pub fn first_conv_id(&self) -> String {
        self.first_conv_id.clone().expect("no conversations grown")
    }

    /// Register a conversation ID for cleanup on drop.
    pub(super) fn push_cleanup(&mut self, id: String) {
        self.cleanup_ids.push(id);
    }

    /// Register an application ID for cleanup on drop — deleted after its
    /// conversations (which cascade to their messages).
    pub fn push_cleanup_app(&mut self, id: String) {
        self.cleanup_app_ids.push(id);
    }
}

// ── Forest Drop ────────────────────────────────────────────────────────

impl Drop for Forest {
    fn drop(&mut self) {
        // Clean up any conversations we created so subsequent tests
        // don't hit stale data.
        let ids = std::mem::take(&mut self.cleanup_ids);
        let app_ids = std::mem::take(&mut self.cleanup_app_ids);
        if ids.is_empty() && app_ids.is_empty() {
            return;
        }
        let database_url = super::load_db_url();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_time().build() {
                rt.block_on(async {
                    let options = sqlx::sqlite::SqliteConnectOptions::from_str(&database_url)
                        .expect("invalid database URL")
                        .foreign_keys(true);
                    // Drop cannot panic (it may run mid-unwind), so a failed
                    // cleanup is surfaced, not swallowed: the raw sqlx error
                    // text goes to stderr, where the test output shows it.
                    match sqlx::SqlitePool::connect_with(options).await {
                        Ok(pool) => {
                            for id in &ids {
                                if let Err(err) =
                                    sqlx::query!("DELETE FROM conversation_messages WHERE conversation_id = ?", id)
                                        .execute(&pool)
                                        .await
                                {
                                    eprintln!(
                                        "Forest::drop: failed to delete messages \
                                         for {id}: {err}"
                                    );
                                }
                                if let Err(err) =
                                    sqlx::query!("DELETE FROM conversations WHERE id = ?", id).execute(&pool).await
                                {
                                    eprintln!(
                                        "Forest::drop: failed to delete \
                                         conversation {id}: {err}"
                                    );
                                }
                            }
                            // Applications go last: their conversations (above)
                            // and the messages those conversations cascade to
                            // are gone, so the delete cannot hit an FK.
                            for id in &app_ids {
                                if let Err(err) =
                                    sqlx::query!("DELETE FROM applications WHERE id = ?", id).execute(&pool).await
                                {
                                    eprintln!(
                                        "Forest::drop: failed to delete \
                                         application {id}: {err}"
                                    );
                                }
                            }
                        }
                        Err(err) => {
                            eprintln!("Forest::drop: failed to connect for cleanup: {err}");
                        }
                    }
                });
            }
            let _ = tx.send(());
        });
        // Block until the cleanup thread finishes.
        let _ = rx.recv();
    }
}
