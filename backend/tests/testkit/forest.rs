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

use reqwest::{Client, StatusCode};
use serde_json::Value;

use super::app::AppSeed;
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
    /// The responses captured for every op executed by the most recent
    /// `grow()`, keyed by op auto-label (see [`Self::op_response`] for the
    /// label scheme and lifecycle).
    op_responses: HashMap<String, (StatusCode, Value)>,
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
            op_responses: HashMap::new(),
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

    /// Seed an application through the public `POST /applications` API and
    /// register it for cleanup on drop (deleted after its conversations).
    /// Returns the created id (the row starts at revision 1).
    pub async fn seed_app(&mut self, seed: AppSeed) -> String {
        let id = super::app::seed_app(&self.client, &self.base_url, seed).await;
        self.push_cleanup_app(id.clone());
        id
    }

    /// Delete an application through the public `DELETE /applications/:id`
    /// API (asserts 200 and `/status == "deleted"`). The response body is
    /// discarded; returns `&mut Self` for chaining.
    pub async fn delete_app(&mut self, app_id: &str) -> &mut Self {
        super::app::delete_app(&self.client, &self.base_url, app_id).await;
        self
    }

    /// The ids of the applications linked to the conversation registered
    /// under `conv_label` (`GET /conversations/:id/applications`, asserts 200).
    ///
    /// Panics with the known labels listed if `conv_label` is not registered
    /// (an authoring error — labels are registered as conversations are
    /// grown/forked).
    pub async fn linked_apps(&self, conv_label: &str) -> Vec<String> {
        let conv_id = self.name_to_id.get(conv_label).unwrap_or_else(|| {
            let known: Vec<&String> = self.name_to_id.keys().collect();
            panic!("no conversation registered under the label '{conv_label}' — known labels: {known:?}")
        });
        super::app::linked_app_ids(&self.client, &self.base_url, conv_id).await
    }

    /// The executed step's parsed response (final NDJSON line / JSON body).
    ///
    /// Op auto-labels (parallel to the node auto-labels
    /// `{T}_chat_{k}_user` / `{T}_chat_{k}_assy` / `{T}_branch_{k}` — the k is
    /// the same per-target counter value those node labels use, i.e. the
    /// count before this op):
    ///
    /// - the root chat (the conversation-creating `POST /`): `root_chat`
    /// - the k-th chat on target T (0-based): `{T}_chat_{k}` — the base of
    ///   the node labels `{T}_chat_{k}_user` / `{T}_chat_{k}_assy`
    /// - the k-th branch on T (0-based, the same k as the node label):
    ///   `{T}_branch_{k}`
    /// - the k-th edit on T (0-based): `{T}_edit_{k}`
    /// - the k-th delete on T (0-based): `{T}_delete_{k}`
    /// - the k-th fork on T (0-based): `{T}_fork_{k}`
    /// - the k-th rejected attempt on T (0-based per kind):
    ///   `{T}_chat_rejected_{k}`, `{T}_branch_rejected_{k}`,
    ///   `{T}_branch_rejected_run_{k}`, `{T}_edit_rejected_{k}`,
    ///   `{T}_delete_rejected_{k}`, `{T}_fork_rejected_{k}`
    ///
    /// Lifecycle: the map is cleared at the start of each `grow()` — the
    /// same lifecycle as [`Self::branch_viewed_child_variant`]: it reflects
    /// the most recently grown conversation's ops only (a
    /// `grow(a).grow(b)` chain must not leak a's captured responses into
    /// b's), including ops like `fork` executed during that grow.
    pub fn op_response(&self, op_label: &str) -> Option<&Value> {
        self.op_responses.get(op_label).map(|(_, body)| body)
    }

    /// The recorded response (status + body) for an op label, if any — the
    /// internal read used by the `expect_status` grow arm (which needs both
    /// halves; [`Self::op_response`] exposes only the body).
    pub(super) fn op_response_entry(&self, label: &str) -> Option<&(StatusCode, Value)> {
        self.op_responses.get(label)
    }

    /// Clear the captured op responses — called at the start of each `grow`
    /// (same lifecycle as the tracked navigation map, see
    /// [`Self::op_response`]).
    pub(super) fn clear_op_responses(&mut self) {
        self.op_responses.clear();
    }

    /// Record an executed op's response under its auto-label.
    ///
    /// Panics if the label is already recorded: the auto-labels are
    /// deterministic and unique within one grow, so a duplicate is a
    /// testkit bug.
    pub(super) fn record_op_response(&mut self, label: String, status: StatusCode, body: Value) {
        if self.op_responses.contains_key(&label) {
            panic!(
                "record_op_response: op label '{label}' is already recorded — \
                 deterministic op auto-labels are unique within one grow, so a \
                 duplicate is a testkit bug"
            );
        }
        self.op_responses.insert(label, (status, body));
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
