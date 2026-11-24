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
use super::tree_state::{Message, Tree};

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
    /// in-memory navigation state (the frontend's analog); its values are
    /// written only by the legal nav writers (edit ops' `sync_bvcv_to_labels`
    /// and `switch_sibling`), and it is persisted to the DB via edit ops
    /// (batched per op) or explicitly via `Forest::flush_bvcv`.
    ///
    /// The testkit must never call `PUT /conversations/:id/view` to *set*
    /// navigation state: a test navigates there (edit ops +
    /// `switch_sibling`), it never writes the state it wants. Persisting this
    /// tracked state — whose values the testkit only legally reached — via
    /// `Forest::flush_bvcv` IS the D13 seen/unseen surface (plan 0134 I10);
    /// the view endpoint is the public navigation surface (durable browser
    /// navigation, plan 0033) that the testkit now exercises, not a forbidden
    /// shortcut.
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

    // ── D13 seen/unseen surface (plan 0134 I10 / D13) ──────────────────
    // Public testkit surface (plan 0134 I10 / D13): `flush_bvcv` (the
    // persist-and-capture flush), `switch_sibling` (the post-grow legal nav
    // writer), and `unseen_in_list` (the list-level `unseen` read). Consumed
    // by the markers/mod.rs migration.

    /// The list-level `unseen` flag for the conversation registered under
    /// `conv_label` (`GET /conversations`) (plan 0134 I10 / D13) — the
    /// Forest-attached replacement for the hand-rolled `unseen_in_list` free
    /// helper (markers/mod.rs).
    ///
    /// `None` if the conversation is absent from the list (a bug in its own
    /// right — the caller decides how to treat it). Panics with the known
    /// labels listed if `conv_label` is not registered (an authoring error —
    /// labels are registered as conversations are grown/forked).
    pub async fn unseen_in_list(&self, conv_label: &str) -> Option<bool> {
        let conv_id = self.name_to_id.get(conv_label).unwrap_or_else(|| {
            let known: Vec<&String> = self.name_to_id.keys().collect();
            panic!("no conversation registered under the label '{conv_label}' — known labels: {known:?}")
        });
        let (_status, list) = super::http::get_parsed(&self.client, &format!("{}/conversations", self.base_url)).await;
        list.as_array()
            .expect("the conversation list is an array")
            .iter()
            .find(|item| item["id"].as_str() == Some(conv_id.as_str()))
            .map(|item| item["unseen"].as_bool().expect("the list item's unseen field is a bool"))
    }

    // ── D14 validate surface (plan 0135 I2 / D14) ────────────────────
    // Public testkit surface (plan 0135 I2 / D14): `validate` — the
    // Forest-attached wrapper over `http::validate` for the migrated
    // app_refetch tree family (validate_staleness_leaf, fork_and_delete).

    /// Validate the conversation registered under `conv_label`
    /// (`GET /conversations/:id/validate`) (plan 0135 I2 / D14) — the
    /// Forest-attached wrapper over [`http::validate`](super::http::validate):
    /// resolves the label to the grown/forked conversation's id, runs the
    /// public validate endpoint, records the response under the op auto-label
    /// `validate_{k}` (k is the 0-based execution order of the validate calls,
    /// reset by [`Self::clear_op_responses`]), and returns the `(status,
    /// body)` pair so the caller can assert directly.
    ///
    /// Panics with the known labels listed if `conv_label` is not registered
    /// (an authoring error — labels are registered as conversations are
    /// grown/forked).
    pub async fn validate(&mut self, conv_label: &str) -> (StatusCode, Value) {
        let conv_id = self.name_to_id.get(conv_label).unwrap_or_else(|| {
            let known: Vec<&String> = self.name_to_id.keys().collect();
            panic!("no conversation registered under the label '{conv_label}' — known labels: {known:?}")
        });
        let k = self.op_responses.keys().filter(|label| label.starts_with("validate_")).count();
        let (status, body) = super::http::validate(&self.client, &self.base_url, conv_id).await;
        self.record_op_response(format!("validate_{k}"), status, body.clone());
        (status, body)
    }

    /// The imperative persist-and-capture flush (plan 0134 I10 / D13):
    /// persist the testkit's tracked navigation state to the DB via the
    /// public navigation surface (`PUT /conversations/:id/view`) and return
    /// the response `(status, body)` directly.
    ///
    /// Named `flush_bvcv` (not `view`): `flush` signals plumbing and
    /// discourages casual use by tests that shouldn't be persisting bvcv;
    /// `bvcv` matches codebase idiom (`branch_viewed_child_variant`,
    /// `dense_bvcv_payload`). The op-response auto-label STAYS `view_{k}` (it
    /// names the wire op: PUT /view, not this method).
    ///
    /// Delegates to the shared [`persist_view`](super::forest_grow) helper,
    /// which builds the payload from the ALREADY-TRACKED state (whose values
    /// the testkit only legally reached via the nav writers) — the payload
    /// CANNOT carry nav state the testkit did not legally reach. This is the
    /// D13 seen/unseen surface, NOT a forbidden `PUT /view` state-setter (see
    /// the field doc on [`Self::branch_viewed_child_variant`]). The response
    /// is also recorded under the auto-label `view_{k}` (see
    /// [`Self::op_response`]).
    pub async fn flush_bvcv(&mut self) -> (StatusCode, Value) {
        self.persist_view(&self.first_conv_id()).await
    }

    /// Post-grow navigation (plan 0134 I10 / D13): navigate to view the node
    /// registered under `label`. NAV-ONLY — updates the tracked dense map via
    /// the legal nav writer; it does NOT persist (persisting the
    /// legally-reached state is `flush_bvcv`'s job; matches grow-time
    /// `switch_sibling` semantics: nav updates the map, persistence happens
    /// batched per edit op).
    ///
    /// Reuses the grow-time `navigate` invariants verbatim
    /// (forest_grow/run.rs): the labeled node's branching-point parent must be
    /// on the active (viewed) path (you can only switch among the siblings of
    /// a node you are looking at), the node's variant must exist among the
    /// parent's children, and the tracked dense map is updated through the
    /// SAME get-or-panic writer the grow-time `switch_sibling` uses (nav
    /// updates exactly one value and never creates entries). This is a legal
    /// nav writer, NOT a forbidden `PUT /view` state-setter: it only mutates
    /// the tracked map through the legal writer; persisting that
    /// legally-reached state is `flush_bvcv`'s job.
    ///
    /// `label` must carry the `$` prefix (a registered node label). Returns
    /// `&mut Self` for chaining.
    pub async fn switch_sibling(&mut self, label: &str) -> &mut Self {
        let conv_id = self.first_conv_id();
        // Read-only resolution into owned values, so no borrow of `self` is
        // held across the mutation below.
        let (parent_id, variant, parent_label, active_path, siblings) = {
            let tree = self.trees.get(&conv_id).unwrap_or_else(|| panic!("no tree for conversation {conv_id}"));
            let ctx =
                self.branches.get(&conv_id).unwrap_or_else(|| panic!("no branch context for conversation {conv_id}"));
            let node_id = ctx.require_id(label);
            let node = tree.messages.get(&node_id).unwrap_or_else(|| {
                panic!("switch_sibling: label '{label}' resolves to id {node_id} which is absent from the grown tree (stale label)")
            });
            let parent_id = node.parent_message_id.clone().unwrap_or_else(|| {
                panic!("switch_sibling: label '{label}' (id {node_id}) is the root — it has no branching-point parent to switch under")
            });
            let variant = node.variant;
            let parent_label = ctx.id_to_label.get(&parent_id).cloned().unwrap_or_else(|| {
                panic!(
                    "switch_sibling: the parent of '{label}' (id {parent_id}) is not a registered label — \
                     it must be a tracked branching point (a U node or user-run-member kind notice)"
                )
            });
            let active_path = post_grow_active_path(tree, &self.branch_viewed_child_variant, ctx);
            let siblings: Vec<i64> = tree
                .messages
                .values()
                .filter(|m| m.parent_message_id.as_deref() == Some(parent_id.as_str()))
                .map(|m| m.variant)
                .collect();
            (parent_id, variant, parent_label, active_path, siblings)
        };

        // Source gate (grow-time navigate invariant): the branching-point
        // parent must be on the active path — you can only switch among the
        // siblings of a node you are looking at.
        if !active_path.contains(&parent_id) {
            panic!(
                "switch_sibling: the branching point under '{label}' (parent {parent_label}, id {parent_id}) \
                 is not on the active path {active_path:?} — navigate to a sibling of it first"
            );
        }
        // Variant gate (grow-time navigate invariant): the node's variant must
        // exist among the parent's children.
        if !siblings.contains(&variant) {
            panic!(
                "switch_sibling: variant {variant} for '{label}' does not match a child of the \
                 branching point {parent_label} (available: {siblings:?})"
            );
        }

        // Writer (grow-time navigate invariant, verbatim): navigation updates
        // exactly one value in the dense map and never creates entries.
        match self.branch_viewed_child_variant.get_mut(&parent_label) {
            Some(entry) => *entry = variant,
            None => panic!(
                "switch_sibling: parent '{parent_label}' has no entry in the tracked dense map \
                 {:?} — every branching point with children must already be a key, and navigation \
                 never creates entries (testkit desync)",
                self.branch_viewed_child_variant
            ),
        }

        self
    }

    /// The next `view`-op auto-label index `k`: the count of captured
    /// `view_*` responses (0-based, reset by [`Self::clear_op_responses`]) —
    /// the k in the `view_{k}` response label (plan 0134 I10 / D13).
    pub(super) fn next_view_op_index(&self) -> usize {
        self.op_responses.keys().filter(|label| label.starts_with("view_")).count()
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
    /// - the k-th `view` persist (0-based, global — not per-target):
    ///   `view_{k}` (plan 0134 I10 / D13; k is the view-op execution order,
    ///   reset by `clear_op_responses`)
    /// - the k-th `validate` (0-based, global — not per-target):
    ///   `validate_{k}` (plan 0135 I2 / D14; k is the validate execution
    ///   order, reset by `clear_op_responses`)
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

// ── Post-grow navigation helpers (plan 0134 I10 / D13) ─────────────────
// Used only by `Forest::switch_sibling` (the post-grow nav writer).

/// Derive the viewed (active) path post-grow, walking the UUID-keyed grown
/// [`Tree`] root→leaf from the testkit's tracked (label-keyed) dense bvcv.
/// Mirrors [`CreatedTree::derive_active_path`](super::tree_model) over the
/// wire snapshot: at a branching-point node, follow the child whose variant
/// equals the tracked entry; at a non-branching-point non-leaf, follow the
/// single (forced linear) child. A branching point with children but no
/// tracked entry — or an entry matching no child — is a bvcv contract
/// violation (the dense contract / a stale navigation) — panic.
///
/// Private companion to `Forest::switch_sibling` (the post-grow nav writer) —
/// no test reaches it yet (plan 0134 I10), and the test crate compiles with
/// `-D warnings`.
#[allow(dead_code)]
fn post_grow_active_path(tree: &Tree, tracked: &HashMap<String, i64>, ctx: &BranchCtx) -> Vec<String> {
    // Translate the tracked label-keyed map to a UUID-keyed map.
    let bvcv: HashMap<String, i64> = tracked
        .iter()
        .filter_map(|(label, variant)| ctx.label_to_id.get(label).map(|id| (id.clone(), *variant)))
        .collect();
    let root = tree
        .messages
        .values()
        .find(|m| m.parent_message_id.is_none())
        .map(|m| m.id.clone())
        .unwrap_or_else(|| panic!("post_grow_active_path: the grown tree has no root (a node with no parent)"));
    // Index messages by parent id.
    let mut children: HashMap<&String, Vec<&Message>> = HashMap::new();
    for m in tree.messages.values() {
        if let Some(p) = &m.parent_message_id {
            children.entry(p).or_default().push(m);
        }
    }
    let mut path = vec![root.clone()];
    let mut current = root;
    while let Some(kids) = children.get(&current) {
        if kids.is_empty() {
            break;
        }
        let current_msg = &tree.messages[&current];
        if is_branching_point_msg(current_msg, tree) {
            let Some(&v) = bvcv.get(&current) else {
                let variants: Vec<i64> = kids.iter().map(|m| m.variant).collect();
                panic!(
                    "post_grow_active_path: branching point (id {current}) has children \
                     (variants: {variants:?}) but no tracked bvcv entry — the tracked map is \
                     dense over branching points, so a missing entry is a contract violation"
                );
            };
            match kids.iter().find(|m| m.variant == v) {
                Some(child) => {
                    current = child.id.clone();
                    path.push(current.clone());
                }
                None => {
                    let available: Vec<i64> = kids.iter().map(|m| m.variant).collect();
                    panic!(
                        "post_grow_active_path: bvcv entry (id {current}) = {v} matches no child \
                         (available variants: {available:?}) — stale navigation after a delete"
                    );
                }
            }
        } else {
            if kids.len() != 1 {
                let variants: Vec<i64> = kids.iter().map(|m| m.variant).collect();
                panic!(
                    "post_grow_active_path: non-branching-point node (id {current}) has {} children \
                     (variants: {variants:?}); a run-internal node must have exactly one child",
                    kids.len()
                );
            }
            current = kids[0].id.clone();
            path.push(current.clone());
        }
    }
    path
}

/// Whether a grown (wire) message is a **branching-point node** (plan 0102
/// DD3): a U node (role `user`, always), OR a synthetic user-run-member kind
/// notice — role `synthetic`, `run_id == "r_" + parent_id`, parent a U node.
/// Mirrors [`CreatedTree::is_branching_point`](super::tree_model) over the
/// wire fields.
///
/// Private companion to `post_grow_active_path` (plan 0134 I10) — no test
/// reaches it yet, and the test crate compiles with `-D warnings`.
#[allow(dead_code)]
fn is_branching_point_msg(msg: &Message, tree: &Tree) -> bool {
    if msg.role == "user" {
        return true;
    }
    if msg.role == "synthetic" {
        let Some(parent_id) = &msg.parent_message_id else { return false };
        let Some(parent) = tree.messages.get(parent_id) else { return false };
        let is_user_run_member = msg.run_id.as_deref() == Some(format!("r_{parent_id}").as_str());
        return is_user_run_member && parent.role == "user";
    }
    false
}
