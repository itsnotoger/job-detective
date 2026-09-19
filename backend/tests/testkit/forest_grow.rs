//! Forest bootstrap, tree growth, and navigation simulation.
//!
//! Contains the `ForestGrow` trait with methods for:
//! - `check_backend()` / `assert_clean()` — bootstrap
//! - `grow()` — walk the tree spec step by step (root, chat, branch, edit,
//!   delete, fork, navigate, and the expect-rejected variants), emit HTTP,
//!   record IDs
//!
//! Rejected attempts (backend 400s) are spec steps — `expect_edit_rejected`
//! / `expect_delete_rejected` / `expect_fork_rejected` — replayed over the
//! public API and asserted on the rejection body; the spec is the complete
//! operation history, positive and negative.
//!
//! Navigation is modeled faithfully: the spec-level `.switch_sibling()` updates
//! the testkit's internal `branch_viewed_child_variant` (frontend state, no DB
//! write), and only edit ops (chat/branch/edit/delete/fork)
//! persist that state to the DB — matching the backend, which has no
//! navigate endpoint.

use serde_json::json;
use std::collections::{BTreeSet, HashMap, HashSet};

use super::tree_spec::{BranchCtx, CreatedTree, TreeSpec, TreeStep, TreeNode, ROOT_USER, ROOT_ASSISTANT};
use super::tree_state::Tree;

use super::Forest;

/// Convert UUID-keyed bvcv entries from backend response to label keys.
///
/// Every created node is auto-labeled and registered during `grow()`, so any
/// response bvcv entry keyed by an unknown UUID is a testkit bug — a silent
/// skip here would hide a desync between the mirror and the backend.
fn sync_bvcv_to_labels(
    resp_bvcv: &HashMap<String, i64>,
    ctx: &BranchCtx,
) -> HashMap<String, i64> {
    let mut result = HashMap::new();
    for (uuid, variant) in resp_bvcv {
        let label = ctx
            .id_to_label
            .get(uuid)
            .unwrap_or_else(|| {
                panic!(
                    "sync_bvcv_to_labels: response bvcv references unknown UUID {} \
                     (known: {:?}) — every response entry must map to a registered \
                     label; this is a testkit bug",
                    uuid,
                    ctx.id_to_label.keys().collect::<Vec<_>>()
                )
            })
            .clone();
        result.insert(label, *variant);
    }
    result
}

/// Dense key-set oracle (plan 0026, Divergence B): after every edit-op
/// response sync, the response's label key set must equal exactly the set of
/// CreatedTree nodes with ≥1 child — the structural, role-free oracle. The
/// arm's structural step must have run BEFORE the sync, so `tree` is the
/// post-op mirror when this compares. On any mismatch: panic loudly with the
/// op name, the target label, and BOTH sets (sorted, as labels). No
/// fallbacks, no warnings, no partial comparison.
fn assert_dense_keyset(
    op: &str,
    target_label: &str,
    tracked: &HashMap<String, i64>,
    tree: &CreatedTree,
) {
    let response_keys: BTreeSet<&str> = tracked.keys().map(String::as_str).collect();
    let structural_keys: BTreeSet<&str> =
        tree.nodes_with_children().map(String::as_str).collect();
    if response_keys != structural_keys {
        panic!(
            "{op} of '{target_label}': response bvcv key set {:?} != created tree's \
             nodes with ≥1 child {:?} — dense contract: the response key set must be \
             exactly the post-op nodes with children",
            response_keys, structural_keys
        );
    }
}

/// Deterministic labels for the intermediate (tool) nodes of a chat response's
/// `new_messages` chain (plan 0041).
///
/// A chat POST returns its full persisted chain in `new_messages`: the first
/// node is the user message, the last is the final assistant text reply, and
/// every node in between is a tool node (`tool_use` / `tool_result`). The
/// first and last nodes keep their existing labels (`first_label`,
/// `last_label`); the intermediate nodes are auto-labeled from the op's base
/// label and their position in the tool round:
///
///   - the `i`-th `tool_use` node        → `{base}_tool_use_{round}`
///   - the `i`-th `tool_result` node     → `{base}_tool_result_{round}`
///
/// where `round` starts at 1 and increments once per `tool_use` (a `tool_use`
/// and its matching `tool_result` therefore share the same round number). This
/// keeps labels stable across runs so later spec steps and assertions can
/// target tool nodes by name. Any other `content_type` among the intermediate
/// nodes is a contract violation — the chain is a linear `user(text) →
/// assistant(tool_use) → user(tool_result) → assistant(text)` and no other
/// intermediate kind is legal — so this panics rather than guessing a label.
///
/// For the no-tool case (`content_types == ["text", "text"]`) this returns
/// exactly `[first_label, last_label]`, so the caller's chain adds reduce to
/// the same two `tree.add`s as the pre-tool path (byte-identical behavior).
fn chain_labels(
    content_types: &[String],
    first_label: &str,
    last_label: &str,
    base: &str,
) -> Vec<String> {
    let len = content_types.len();
    assert!(
        len >= 2,
        "chain_labels: a chat chain has at least 2 nodes (user + assistant), got {len}"
    );
    let mut labels = Vec::with_capacity(len);
    let mut round = 0usize;
    for i in 0..len {
        if i == 0 {
            labels.push(first_label.to_string());
        } else if i == len - 1 {
            labels.push(last_label.to_string());
        } else {
            match content_types[i].as_str() {
                "tool_use" => {
                    round += 1;
                    labels.push(format!("{}_tool_use_{}", base, round));
                }
                "tool_result" => {
                    assert!(
                        round >= 1,
                        "chain_labels: tool_result at position {i} precedes any tool_use — \
                         the chain is not a valid tool turn"
                    );
                    labels.push(format!("{}_tool_result_{}", base, round));
                }
                other => panic!(
                    "chain_labels: unexpected intermediate content_type '{other}' at position \
                     {i} (expected tool_use or tool_result) — the chain is not a valid tool turn"
                ),
            }
        }
    }
    labels
}

/// Deterministic labels for the nodes of a BRANCH run's `new_messages` chain
/// (plan 0050, Option B).
///
/// A branch POST returns the FULL new run in `new_messages`: the last node is
/// the final assistant text reply, and every node before it is a tool node
/// (`tool_use` / `tool_result`) — a single text A node when the branch was made
/// with no tools. The last node keeps the A label (`assy_label`); the other
/// nodes are auto-labeled from the op's base label (the branch target), the
/// branch's per-target index (`branch_n` — 0-based, the target's prior branch
/// count, so two branches from the SAME target never share a generated label),
/// and their position in the tool round:
///
///   - the `i`-th `tool_use` node    → `{base}_branch_{branch_n}_tool_use_{round}`
///   - the `i`-th `tool_result` node → `{base}_branch_{branch_n}_tool_result_{round}`
///
/// where `round` starts at 1 and increments once per `tool_use`. Any other
/// `content_type` among the non-final nodes is a contract violation — a run is
/// a linear `[C → R]* → A` tail — so this panics rather than guessing a label.
///
/// For the no-tool case (`content_types == ["text"]`) this returns exactly
/// `[assy_label]`, so the caller's adds reduce to a single `tree.add(assy, U)`.
fn run_labels(
    content_types: &[String],
    assy_label: &str,
    base: &str,
    branch_n: usize,
) -> Vec<String> {
    let len = content_types.len();
    assert!(
        len >= 1,
        "run_labels: a branch run has at least 1 node (the final A), got {len}"
    );
    let mut labels = Vec::with_capacity(len);
    let mut round = 0usize;
    for i in 0..len {
        if i == len - 1 {
            labels.push(assy_label.to_string());
        } else {
            match content_types[i].as_str() {
                "tool_use" => {
                    round += 1;
                    labels.push(format!("{base}_branch_{branch_n}_tool_use_{round}"));
                }
                "tool_result" => {
                    assert!(
                        round >= 1,
                        "run_labels: tool_result at position {i} precedes any tool_use — \
                         the run is not a valid tool turn"
                    );
                    labels.push(format!("{base}_branch_{branch_n}_tool_result_{round}"));
                }
                other => panic!(
                    "run_labels: unexpected non-final content_type '{other}' at position \
                     {i} (expected tool_use or tool_result) — the run is not a valid tool turn"
                ),
            }
        }
    }
    labels
}

/// Trait for Forest bootstrap and grow methods.
///
/// Implemented on `Forest` in this module.
pub trait ForestGrow {
    /// Check backend health, store URL in `base_url`.
    async fn check_backend(self) -> Self;

    /// Assert no stale test conversation, then clean up.
    async fn assert_clean(self) -> Self;

    /// Grow a tree spec: create conversation, replay every step (root,
    /// chat, branch, edit, delete, fork, navigate, and the expect-rejected
    /// variants) over the public API, and record IDs.
    async fn grow(self, spec: TreeSpec) -> Self;
}

/// Check if a label is on the current active path.
fn is_on_active_path(label: &str, active_path: &[String]) -> bool {
    active_path.contains(&label.to_string())
}

/// The single visibility gate for edit operations (branch/chat).
///
/// The backend validates the payload's path consistency by walking the
/// target's ancestors to root, rejecting an edit if the payload entry for any
/// chain parent ≠ the chain child's actual variant (dense in: the payload is
/// the complete map — there is no default to fall back on). So an edit to T
/// is valid ⟺ T is on the client's current viewed path. That is exactly
/// `is_on_active_path`; no ancestor walk or root special case is needed.
fn require_on_active_path(op: &str, target: &str, active_path: &[String]) {
    if !is_on_active_path(target, active_path) {
        panic!(
            "{op}: target '{target}' is not reachable from the active path {:?}\n\
             \x20 call switch_sibling() to navigate to '{target}' first",
            active_path,
        );
    }
}

/// The visibility gate for delete operations.
///
/// Broader than the edit gate: a frontend user can delete any message they
/// can SEE — one on the active (viewed) path, or a sibling of an active-path
/// node (the UI renders every sibling of every viewed node, and the backend
/// itself does no path check on the delete target — deleting a visible
/// non-viewed leaf is a 2xx, exercised by `test_delete_nonviewed_leaf`).
/// Deeper off-path nodes (children of an unviewed sibling) are not visible
/// and are rejected here — the spec must navigate to them first, exactly as
/// a user would.
fn require_visible(op: &str, target: &str, active_path: &[String], tree: &CreatedTree) {
    if is_on_active_path(target, active_path) {
        return;
    }
    match tree.parent_of(target) {
        Some(parent) if active_path.contains(parent) => {} // sibling of a viewed node
        _ => panic!(
            "{op}: target '{target}' is not visible: it is neither on the active path \
             {:?} nor a sibling of a node on it\n\
             \x20 call switch_sibling() to navigate to a sibling of its parent first",
            active_path,
        ),
    }
}

/// Resolve a run member's run anchor (plan 0050).
///
/// `label` is a member of a run (a non-U node). Walks up to the run's turn
/// user (U) node and returns `(u_label, head_label)`:
/// - `u_label` is the U node — the run's turn anchor, and the parent under
///   which a branch creates the new sibling run;
/// - `head_label` is the run head — the member directly below the U (the
///   first run member on the path to `label`). The source run's `run_id` is
///   `"r_" + the head's id` (the namespacing invariant, pinned in the DB).
///
/// No DB access: the head id is a registered label, so the testkit never
/// reads the (not-yet-migrated) `run_id` column at compile time.
fn run_anchor(tree: &CreatedTree, label: &str) -> (String, String) {
    let mut cur = label.to_string();
    loop {
        let p = tree
            .parent_of(&cur)
            .unwrap_or_else(|| {
                panic!(
                    "run member '{label}' has no parent in the created tree — cannot \
                     resolve its run anchor (a U node is not a branch target)"
                )
            })
            .clone();
        if tree.is_user(&p) {
            return (p, cur);
        }
        cur = p;
    }
}

impl ForestGrow for Forest {
    async fn check_backend(mut self) -> Self {
        let url = super::get_backend_url();
        super::check_backend(&self.client, &url).await;
        self.base_url = url;
        self
    }

    async fn assert_clean(self) -> Self {
        let pool = super::get_db_pool().await;
        // Real precondition (not a silent no-op): the suite's spec
        // (integration.rs) fixes one shared test conversation ID — it must be
        // absent before a test starts. A stale row means an earlier test's
        // Forest::Drop failed to clean up; deleting it here would hide that
        // pollution, so panic with the raw count instead.
        let row = sqlx::query!(
            "SELECT COUNT(*) AS count FROM conversations WHERE id = ?",
            super::TEST_CONVERSATION_ID
        )
        .fetch_one(&pool)
        .await
        .expect("assert_clean: failed to read conversation count");
        let count: i64 = row.count;
        if count > 0 {
            panic!(
                "assert_clean: stale test conversation found (count: {count}) — \
                 {} is still in the DB; an earlier test's cleanup failed, \
                 refusing to proceed",
                super::TEST_CONVERSATION_ID
            );
        }
        // Idempotent sweep of any stale rows so the next test starts clean.
        super::cleanup_test_conversation(&pool).await;
        self
    }

    async fn grow(mut self, spec: TreeSpec) -> Self {
        let mut conv_id = if spec.application_id.is_some() {
            // Create a new conversation with this application_id.
            let pool = super::get_db_pool().await;
            // Ensure the application record exists (FK constraint).
            if let Some(ref app_id) = spec.application_id {
                let company = format!("TestApp-{}", spec.name);
                sqlx::query!(
                    r#"INSERT OR IGNORE INTO applications (id, company) VALUES (?, ?)"#,
                    app_id, company,
                )
                .execute(&pool)
                .await
                .expect("failed to create application record");
                // Track the application so Forest::Drop removes it (after its
                // conversations) — stopping the TestApp-* leak.
                self.push_cleanup_app(app_id.clone());
            }
            let new_conv_id = uuid::Uuid::new_v4().to_string();
            sqlx::query!(
                r#"INSERT INTO conversations (id, title, model_id)
                   VALUES (?, ?, 'test-model')"#,
                new_conv_id,
                spec.name,
            )
            .execute(&pool)
            .await
            .expect("failed to create conversation");
            // Job link (plan 0044 Inc 2): the m2m row — conversations no
            // longer carries application_id.
            if let Some(ref app_id) = spec.application_id {
                sqlx::query!(
                    r#"INSERT INTO conversation_applications (conversation_id, application_id)
                       VALUES (?, ?)"#,
                    new_conv_id,
                    app_id,
                )
                .execute(&pool)
                .await
                .expect("failed to create conversation application link");
            }
            new_conv_id
        } else {
            // Generate a unique conversation ID per test to avoid stale data.
            let pool = super::get_db_pool().await;
            let new_conv_id = uuid::Uuid::new_v4().to_string();
            sqlx::query!(
                r#"INSERT INTO conversations (id, title, model_id)
                   VALUES (?, 'Test Chat', 'test-model')"#,
                new_conv_id,
            )
            .execute(&pool)
            .await
            .expect("failed to create test conversation");
            new_conv_id
        };

        self.push_cleanup(conv_id.clone());
        self.first_conv_id = Some(conv_id.clone());

        // A freshly grown conversation starts with NO navigation state — the
        // tracked dense map is empty until the conversation-creating chat's
        // response is synced wholesale (seeding {root user → 1}).
        // `branch_viewed_child_variant` is per-conversation navigation state
        // owned by the testkit; it must not leak from a previously grown
        // conversation on the same Forest (e.g. a `grow(a).grow(b)` chain), so
        // reset it here at the start of each grow.
        self.branch_viewed_child_variant.clear();

        let mut ctx = BranchCtx::new(conv_id.clone());
        if let Some(ref app_id) = spec.application_id {
            ctx.application_id = Some(app_id.clone());
        }

        let root_user = spec
            .root_messages
            .iter()
            .find(|n| matches!(n, TreeNode::User { .. }))
            .expect("root must contain a user message");

        let _root_assy = spec
            .root_messages
            .iter()
            .find(|n| matches!(n, TreeNode::Assy { .. }))
            .expect("root must contain an assistant message");

        let mut root_body = json!({
            "conversation_id": Some(conv_id.clone()),
            "message": match root_user {
                TreeNode::User { content, .. } => content.clone(),
                _ => panic!("root must contain a user message"),
            },
            "model_id": "test-model",
            // Always sent (empty `[]` when none) — mirrors the frontend's
            // global enabled tool set, which is dense-in on every chat request.
            // The mock provider's native tool-calling branch (plan 0041) fires
            // when this set is non-empty AND the root user message carries the
            // `[MOCK_NATIVE_TOOL]` marker.
            "tools": spec.root_tools.clone(),
        });
        // Reasoning-generation toggle (plan 0052): `None` → the key is
        // OMITTED (the backend applies its documented default `true`);
        // `Some(b)` → sent explicitly.
        if let Some(enabled) = spec.root_generate_reasoning {
            root_body["generate_reasoning"] = json!(enabled);
        }

        let resp: serde_json::Value = super::http::post_json(
            &self.client,
            &self.base_url,
            &root_body,
        )
        .await;

        if let Some(ref actual_conv_id) = resp["conversation_id"].as_str() {
            ctx.conversation_id = actual_conv_id.to_string();
            conv_id = actual_conv_id.to_string();
        }
        // Consume the full persisted chain from the response's `new_messages`:
        // the first node is the user message, the last is the final assistant
        // text reply, and every node between is a tool node (`tool_use` /
        // `tool_result`, plan 0041). Register every node so the mirror and the
        // bvcv sync stay exact.
        let new_messages = resp["new_messages"]
            .as_array()
            .expect("root chat response missing the new_messages array");
        let content_types: Vec<String> = new_messages
            .iter()
            .map(|nm| nm["content_type"].as_str().expect("new_messages[].content_type is string").to_string())
            .collect();

        let labels = chain_labels(&content_types, ROOT_USER, ROOT_ASSISTANT, "$root");

        // Consistency: the chain's first/last ids are the response's
        // user/assistant message ids — a desync is a backend contract
        // violation, so panic rather than proceed on a broken mirror.
        let first_id = new_messages[0]["id"].as_str().expect("new_messages[0].id is string").to_string();
        let last_id = new_messages[new_messages.len() - 1]["id"].as_str().expect("new_messages.last().id is string").to_string();
        assert_eq!(
            first_id,
            resp["user_message_id"].as_str().expect("user_message_id"),
            "root chain's first node must be the user message"
        );
        assert_eq!(
            last_id,
            resp["assistant_message_id"].as_str().expect("assistant_message_id"),
            "root chain's last node must be the final assistant reply"
        );

        // Register every node before the bvcv sync: the sync panics on unknown
        // UUIDs, so every response entry must already be resolvable.
        for (label, nm) in labels.iter().zip(new_messages.iter()) {
            ctx.register(label, nm["id"].as_str().expect("new_messages[].id is string"));
        }

        // The conversation-creating chat is an edit op like any other: its
        // response returns the post-op dense map and the testkit syncs it
        // wholesale — the tracked map must already be dense before the first
        // spec step's payload is built. An absent field is a contract
        // violation — panic with the raw body.
        if !resp["branch_viewed_child_variant"].is_object() {
            panic!(
                "root chat: response is missing the branch_viewed_child_variant \
                 field — raw body: {}",
                serde_json::to_string(&resp).expect("serialize root chat response")
            );
        }
        // Build the created-tree mirror from the chain in order: node i's
        // parent is node i-1 (a linear tail; node 0 is the root, no parent).
        // `CreatedTree::default()` is empty — `add` creates the parent's
        // children entry on the first child — so the post-creation
        // nodes-with-children set is exactly the chain's non-leaf nodes (for
        // the no-tool 2-node case: {root_user}, matching the response
        // {root_user → 1}). Must run BEFORE the sync: the key-set assert below
        // compares the response against this post-op mirror.
        let mut tree = CreatedTree::default();
        for i in 1..labels.len() {
            tree.add(&labels[i], &labels[i - 1]);
        }
        // The chain's first node is the turn user (U) node — the ONLY node that
        // carries a dense bvcv entry (plan 0050). Marking it narrows the U-key
        // oracles (nodes_with_children / derive_active_path) to the turn anchor;
        // the run-internal (non-U) nodes are never bvcv keys even though they
        // have a forced linear child.
        tree.mark_user(&labels[0]);
        let root_bvcv: HashMap<String, i64> =
            serde_json::from_value(resp["branch_viewed_child_variant"].clone())
                .expect("bvcv in root chat response");
        self.branch_viewed_child_variant = sync_bvcv_to_labels(&root_bvcv, &ctx);
        assert_dense_keyset("root chat", ROOT_USER, &self.branch_viewed_child_variant, &tree);

        // Navigation ops are captured by switch_sibling() during spec
        // construction and replayed here. The viewed path is derived fresh at
        // every step from the tree + tracked bvcv — no mutable path state is
        // threaded between steps.
        let mut nav_op_idx = 0usize;
        // Per-target chat count for auto-labeling unlabeled chat nodes
        // (`{target}_chat_{n}_user` / `{target}_chat_{n}_assy`).
        let mut chat_counts: HashMap<String, usize> = HashMap::new();
        // Per-target branch count for auto-labeling branch nodes
        // (`{target}_branch_{n}` and the branch run's tool nodes
        // `{target}_branch_{n}_tool_use_{round}` /
        // `{target}_branch_{n}_tool_result_{round}`) — n is the target's prior
        // branch count (0-based, mirroring chat_counts), known at label-
        // generation time and never derived from backend-assigned variant
        // numbers, so two branches from the same target never share a label.
        let mut branch_counts: HashMap<String, usize> = HashMap::new();

        for (_step_idx, step) in spec.steps.iter().enumerate() {
            let active_path = tree.derive_active_path(&self.branch_viewed_child_variant);
            match step {
                TreeStep::Branch { target_label, nodes, tools } => {
                    // One gate: the target (a run member) must be on the viewed
                    // path — the backend walks the run's U node's ancestors and
                    // rejects unless the target is on the viewed path.
                    require_on_active_path("branch", target_label, &active_path);

                    // This branch's per-target index (0-based): consumed by the
                    // auto labels below (the A label and the run's tool nodes),
                    // incremented ONCE per branch step from the target — the
                    // discriminator that keeps two branches from the same
                    // target label-disjoint (plan 0072 G2).
                    let branch_n = *branch_counts
                        .entry(target_label.clone())
                        .or_insert(0);
                    branch_counts.insert(target_label.clone(), branch_n + 1);

                    // Resolve the source run: any member of the run walks up to
                    // the run's U node (the branch point / the new run's parent)
                    // and its head (the run member directly below the U). The
                    // run_id is "r_" + the head's id (the namespacing
                    // invariant, pinned in the DB). No DB read: the head id is a
                    // registered label, so the testkit never touches the
                    // (not-yet-migrated) run_id column at compile time.
                    let (u_label, head_label) = run_anchor(&tree, target_label);
                    let head_id = ctx.require_id(&head_label);
                    let source_run_id = format!("r_{head_id}");

                    for (i, node) in nodes.iter().enumerate() {
                        if !matches!(node, TreeNode::Assy { .. }) {
                            panic!("branch node {} must be assy", i);
                        }

                        // Build the bvcv payload for this branch step: the
                        // complete tracked dense map, translated to UUIDs
                        // (dense in — the backend validates the full key set
                        // and the target's path consistency against it).
                        let branch_bvcv =
                            dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);

                        // The branch targets the RUN (its run_id) and offers the
                        // new run the enabled tool set (plan 0050, Option B):
                        // the new run is persisted as a sibling under the run's
                        // U node. `tools` empty → a single text A run; non-empty
                        // → a fresh C → R → A tool turn.
                        let branch_body = json!({
                            "run_id": source_run_id,
                            "tools": tools.clone(),
                            "branch_viewed_child_variant": branch_bvcv,
                        });

                        let branch_resp: serde_json::Value = super::http::post_json(
                            &self.client,
                            &format!("{}/conversations/{}/branch", self.base_url, conv_id),
                            &branch_body,
                        )
                        .await;

                        // Consume the full new run chain from the response's
                        // `new_messages`: the last node is the final assistant
                        // text reply; every node before it is a tool node
                        // (tool_use / tool_result) for the tools-enabled case
                        // (a single text A node for the no-tools case).
                        let new_messages = branch_resp["new_messages"]
                            .as_array()
                            .expect("branch response missing the new_messages array");
                        let content_types: Vec<String> = new_messages
                            .iter()
                            .map(|nm| nm["content_type"].as_str().expect("new_messages[].content_type is string").to_string())
                            .collect();

                        // The final A node's label: the spec's explicit label
                        // (op.assy) or an auto label `{target}_branch_{n}`
                        // (decision D2, where n is this target's 0-based branch
                        // count — distinct per branch from the same target) so
                        // the CreatedTree stays a complete structural mirror.
                        let assy_label = match node {
                            TreeNode::Assy { label: Some(ref name), .. } => name.clone(),
                            _ => format!("{}_branch_{branch_n}", target_label),
                        };

                        // Label the whole new run: the final node keeps the A
                        // label; the intermediate (and, for the tools case,
                        // head) tool nodes are auto-labeled by the branch's
                        // per-target index and position in the tool round.
                        let run_node_labels =
                            run_labels(&content_types, &assy_label, target_label, branch_n);

                        // Consistency: the run's last node is the response's
                        // assistant message id — a desync is a backend contract
                        // violation, so panic rather than proceed on a broken
                        // mirror.
                        let last_id = new_messages[new_messages.len() - 1]["id"].as_str().expect("new_messages.last().id is string").to_string();
                        assert_eq!(
                            last_id,
                            branch_resp["assistant_message_id"].as_str().expect("assistant_message_id"),
                            "branch run's last node must be the final assistant reply"
                        );

                        // Register before the bvcv sync: the sync panics on
                        // unknown UUIDs, so every response entry must already be
                        // resolvable.
                        for (label, nm) in run_node_labels.iter().zip(new_messages.iter()) {
                            ctx.register(label, nm["id"].as_str().expect("new_messages[].id is string"));
                        }

                        // Record the new run in the structure tree: the head is
                        // a child of the run's U node (the branch point); each
                        // subsequent node hangs off the previous (a linear run
                        // tail). Must run BEFORE the sync: the key-set assert
                        // below compares the response against this post-op
                        // mirror.
                        tree.add(&run_node_labels[0], &u_label);
                        for j in 1..run_node_labels.len() {
                            tree.add(&run_node_labels[j], &run_node_labels[j - 1]);
                        }

                        // Sync backend's bvcv into local state using label keys.
                        // The dense contract makes this a wholesale
                        // replacement: the response is the complete post-op map,
                        // so the tracked map IS the response (no merge-insert,
                        // no auto-heal). An absent field is a contract
                        // violation — panic with the raw body.
                        if !branch_resp["branch_viewed_child_variant"].is_object() {
                            panic!(
                                "branch of '{target_label}': response is missing the \
                                 branch_viewed_child_variant field — raw body: {}",
                                serde_json::to_string(&branch_resp).expect("serialize branch response")
                            );
                        }
                        let resp_bvcv: HashMap<String, i64> =
                            serde_json::from_value(branch_resp["branch_viewed_child_variant"].clone()).expect("bvcv in branch response");
                        self.branch_viewed_child_variant = sync_bvcv_to_labels(&resp_bvcv, &ctx);
                        assert_dense_keyset("branch", target_label, &self.branch_viewed_child_variant, &tree);
                    }
                }
                TreeStep::Chat { target_label, ctx: chat_ctx } => {
                    // One gate: the backend walks the target's ancestors and rejects
                    // unless the target is on the viewed path — exactly `active_path`
                    // derived above.
                    require_on_active_path("chat", target_label, &active_path);

                    let parent_id = ctx.require_id(target_label);

                    // Build the bvcv payload for this chat step: the complete
                    // tracked dense map, translated to UUIDs (dense in — the
                    // backend validates the full key set and the target's path
                    // consistency against it).
                    let chat_bvcv =
                        dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);

                    let body = json!({
                        "conversation_id": conv_id.clone(),
                        "message": chat_ctx.message,
                        "model_id": "test-model",
                        "parent_id": parent_id,
                        // Always sent (empty `[]` when none) — mirrors the
                        // frontend's global enabled tool set (dense in).
                        "tools": chat_ctx.tools.clone(),
                        "branch_viewed_child_variant": chat_bvcv,
                    });
                    let resp: serde_json::Value = super::http::post_json(
                        &self.client,
                        &format!("{}/", self.base_url),
                        &body,
                    )
                    .await;

                    // Consume the full persisted chain from the response's
                    // `new_messages`: the first node is the user message, the
                    // last is the final assistant text reply, and every node
                    // between is a tool node (`tool_use` / `tool_result`,
                    // plan 0041).
                    let new_messages = resp["new_messages"]
                        .as_array()
                        .expect("chat response missing the new_messages array");
                    let content_types: Vec<String> = new_messages
                        .iter()
                        .map(|nm| nm["content_type"].as_str().expect("new_messages[].content_type is string").to_string())
                        .collect();

                    // Auto-label every created node (decision D2) so the
                    // CreatedTree stays a complete structural mirror: explicit
                    // spec labels win, unlabeled nodes get deterministic
                    // `{target}_chat_{n}_user` / `{target}_chat_{n}_assy` labels
                    // (n = this target's prior chat count). The first (user) and
                    // last (assistant) chain nodes take these labels; the
                    // intermediate tool nodes are auto-labeled by chain_labels
                    // from the target (`{target}_tool_use_{r}` /
                    // `{target}_tool_result_{r}`). All labels are registered, so
                    // every created node is targetable by later spec steps.
                    let n = *chat_counts.entry(target_label.clone()).or_insert(0);
                    chat_counts.insert(target_label.clone(), n + 1);
                    let user_label = match &chat_ctx.user_label {
                        Some(label) => label.clone(),
                        None => format!("{}_chat_{}_user", target_label, n),
                    };
                    let assy_label = match &chat_ctx.assy_label {
                        Some(label) => label.clone(),
                        None => format!("{}_chat_{}_assy", target_label, n),
                    };

                    let labels = chain_labels(&content_types, &user_label, &assy_label, target_label);

                    // Consistency: the chain's first/last ids are the response's
                    // user/assistant message ids — a desync is a backend contract
                    // violation, so panic rather than proceed on a broken mirror.
                    let first_id = new_messages[0]["id"].as_str().expect("new_messages[0].id is string").to_string();
                    let last_id = new_messages[new_messages.len() - 1]["id"].as_str().expect("new_messages.last().id is string").to_string();
                    assert_eq!(
                        first_id,
                        resp["user_message_id"].as_str().expect("user_message_id"),
                        "chat chain's first node must be the user message"
                    );
                    assert_eq!(
                        last_id,
                        resp["assistant_message_id"].as_str().expect("assistant_message_id"),
                        "chat chain's last node must be the final assistant reply"
                    );

                    // Register every node before the bvcv sync: the sync panics
                    // on unknown UUIDs, so every response entry must already be
                    // resolvable.
                    for (label, nm) in labels.iter().zip(new_messages.iter()) {
                        ctx.register(label, nm["id"].as_str().expect("new_messages[].id is string"));
                    }

                    // Record the created nodes in the structure tree in order:
                    // node 0 (the user message) is a child of the target; each
                    // subsequent node i is a child of node i-1 (a linear tail).
                    // For the no-tool 2-node case this reduces to exactly
                    // add(user, target) + add(assy, user) — byte-identical to
                    // the pre-tool path. Must run BEFORE the sync: the key-set
                    // assert below compares the response against this post-op
                    // mirror.
                    for i in 0..labels.len() {
                        let parent = if i == 0 { target_label } else { &labels[i - 1] };
                        tree.add(&labels[i], parent);
                    }
                    // The chain's first node is the turn user (U) node — the ONLY
                    // node that carries a dense bvcv entry (plan 0050). Marking
                    // it narrows the U-key oracles (nodes_with_children /
                    // derive_active_path) to the turn anchor; the run-internal
                    // (non-U) nodes are never bvcv keys even though they have a
                    // forced linear child.
                    tree.mark_user(&labels[0]);

                    // Sync backend's bvcv into local state using label keys.
                    // The dense contract makes this a wholesale replacement:
                    // the response is the complete post-op map, so the tracked
                    // map IS the response (no merge-insert, no auto-heal). An
                    // absent field is a contract violation — panic with the raw
                    // body.
                    if !resp["branch_viewed_child_variant"].is_object() {
                        panic!(
                            "chat of '{target_label}': response is missing the \
                             branch_viewed_child_variant field — raw body: {}",
                            serde_json::to_string(&resp).expect("serialize chat response")
                        );
                    }
                    let resp_bvcv: HashMap<String, i64> =
                        serde_json::from_value(resp["branch_viewed_child_variant"].clone()).expect("bvcv in chat response");
                    self.branch_viewed_child_variant = sync_bvcv_to_labels(&resp_bvcv, &ctx);
                    assert_dense_keyset("chat", target_label, &self.branch_viewed_child_variant, &tree);
                }
                TreeStep::Edit { target_label, new_content } => {
                    // Spec-level edit: gated like every other edit op — the
                    // backend's up-walk rejects off-path targets, and the gate
                    // keeps the spec honest pre-HTTP. Rejected attempts are
                    // modeled as Expect*Rejected steps, which gate on
                    // visibility and assert the backend's 400.
                    require_on_active_path("edit", target_label, &active_path);

                    let target_id = ctx.require_id(target_label);
                    // The complete tracked dense map, translated to UUIDs.
                    let edit_bvcv =
                        dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);
                    let body = json!({
                        "content": new_content,
                        "branch_viewed_child_variant": edit_bvcv,
                    });
                    let body_str = serde_json::to_string(&body).expect("serialize edit body");

                    // Raw client: a non-2xx here is a spec bug (the gate already
                    // proved the target on-path) — surface status + body verbatim,
                    // no obfuscation.
                    let res = self
                        .client
                        .put(&format!(
                            "{}/conversations/{}/messages/{}",
                            self.base_url, conv_id, target_id
                        ))
                        .header("content-type", "application/json")
                        .body(body_str)
                        .send()
                        .await
                        .expect("PUT /conversations/{id}/messages/{msg_id} failed");
                    if !res.status().is_success() {
                        let status = res.status();
                        let error_body = res
                            .text()
                            .await
                            .expect("failed to read error response body");
                        panic!("edit of '{target_label}' failed with status {status}: {error_body}");
                    }

                    let resp_text = res
                        .text()
                        .await
                        .expect("failed to read response body");
                    let resp: serde_json::Value = serde_json::from_str(&resp_text)
                        .expect("response body is valid JSON");

                    // The backend's edit contract always returns the dense
                    // stored bvcv — an absent field is a contract violation,
                    // not an empty map. Panic with the raw body, no silent
                    // skip (a divergent response would silently desync the
                    // tracked navigation state).
                    if !resp["branch_viewed_child_variant"].is_object() {
                        panic!(
                            "edit of '{target_label}': response is missing the \
                             branch_viewed_child_variant field — raw body: {resp_text}"
                        );
                    }

                    // Sync the backend's dense stored bvcv into the tracked
                    // state — a wholesale replacement: the response IS the
                    // complete post-op map (no merge-insert, no auto-heal).
                    // Edit changes no structure, so the mirror is already the
                    // post-op one — the key-set assert needs no structural
                    // step.
                    let resp_bvcv: HashMap<String, i64> =
                        serde_json::from_value(resp["branch_viewed_child_variant"].clone())
                            .expect("bvcv in edit response");
                    self.branch_viewed_child_variant = sync_bvcv_to_labels(&resp_bvcv, &ctx);
                    assert_dense_keyset("edit", target_label, &self.branch_viewed_child_variant, &tree);
                }
                TreeStep::Delete { target_label, sibling_set } => {
                    // Visibility gate (not on-path): the backend does no path
                    // check on the delete target — a frontend user can delete
                    // any visible message, including a sibling of a viewed
                    // node that is not the viewed child itself (the
                    // not-viewed-sibling case in
                    // test_sibling_set_target_not_viewed).
                    require_visible("delete", target_label, &active_path, &tree);

                    let target_id = ctx.require_id(target_label);
                    // Route selection (plan 0050): a run member (a non-U node)
                    // is deleted via the runs route (DELETE /runs/{run_id}),
                    // which deletes the whole run; a U node via the messages
                    // route (DELETE /messages/{id}). The run_id is "r_" + the
                    // run head's id (namespacing invariant). No DB read: the
                    // head id is a registered label.
                    let (delete_url, run_member) = if tree.is_user(target_label) {
                        (
                            format!(
                                "{}/conversations/{}/messages/{}",
                                self.base_url, conv_id, target_id
                            ),
                            false,
                        )
                    } else {
                        let (_, head_label) = run_anchor(&tree, target_label);
                        let head_id = ctx.require_id(&head_label);
                        (
                            format!(
                                "{}/conversations/{}/runs/r_{head_id}",
                                self.base_url, conv_id
                            ),
                            true,
                        )
                    };
                    // The complete tracked dense map: the backend's repoint
                    // rule reads the target's own entry (the child of T the
                    // client was viewing), and under dense every node with
                    // children is already a key — no include flag, no
                    // fallback.
                    let delete_bvcv =
                        dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);
                    let body = json!({
                        "branch_viewed_child_variant": delete_bvcv,
                        "delete_sibling_set": *sibling_set,
                    });
                    let body_str = serde_json::to_string(&body).expect("serialize delete body");

                    let res = self
                        .client
                        .delete(&delete_url)
                        .header("content-type", "application/json")
                        .body(body_str)
                        .send()
                        .await
                        .expect("delete (runs/messages route) failed");
                    if !res.status().is_success() {
                        let status = res.status();
                        let error_body = res
                            .text()
                            .await
                            .expect("failed to read error response body");
                        panic!(
                            "delete{} of '{target_label}' failed with status {status}: {error_body}",
                            if *sibling_set { " (sibling set)" } else { "" }
                        );
                    }

                    let resp_text = res
                        .text()
                        .await
                        .expect("failed to read response body");
                    let resp: serde_json::Value = serde_json::from_str(&resp_text)
                        .expect("response body is valid JSON");

                    // The backend's delete contract always returns the dense
                    // stored bvcv — an absent field is a contract violation,
                    // not an empty map. Panic with the raw body, no silent
                    // skip (a divergent response would silently desync the
                    // tracked navigation state).
                    if !resp["branch_viewed_child_variant"].is_object() {
                        panic!(
                            "delete{} of '{target_label}': response is missing the \
                             branch_viewed_child_variant field — raw body: {resp_text}",
                            if *sibling_set { " (sibling set)" } else { "" }
                        );
                    }

                    // Restructure the CreatedTree mirror to match the backend's
                    // subtree delete (plan 0038). Deleted labels stay
                    // registered in BranchCtx (assert_absent can resolve them).
                    // Must run BEFORE the sync: the key-set assert below
                    // compares the response against this post-op mirror.
                    tree.restructure_after_delete(target_label, *sibling_set, run_member);

                    // Sync the backend's dense stored bvcv into the tracked
                    // state — a wholesale replacement: the response IS the
                    // complete post-op map (no merge-insert, no auto-heal).
                    let resp_bvcv: HashMap<String, i64> =
                        serde_json::from_value(resp["branch_viewed_child_variant"].clone())
                            .expect("bvcv in delete response");
                    self.branch_viewed_child_variant = sync_bvcv_to_labels(&resp_bvcv, &ctx);
                    assert_dense_keyset("delete", target_label, &self.branch_viewed_child_variant, &tree);
                }
                TreeStep::Fork { target_label, name } => {
                    require_on_active_path("fork", target_label, &active_path);

                    let target_id = ctx.require_id(target_label);
                    // The complete tracked dense map: the fork handler walks
                    // root→down following it to select the clone path.
                    let fork_bvcv =
                        dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);
                    let body = json!({
                        "forking_point_id": target_id,
                        "branch_viewed_child_variant": fork_bvcv,
                    });
                    let body_str = serde_json::to_string(&body).expect("serialize fork body");

                    let res = self
                        .client
                        .post(&format!("{}/conversations/{}/fork", self.base_url, conv_id))
                        .header("content-type", "application/json")
                        .body(body_str)
                        .send()
                        .await
                        .expect("POST /conversations/{id}/fork failed");
                    if !res.status().is_success() {
                        let status = res.status();
                        let error_body = res
                            .text()
                            .await
                            .expect("failed to read error response body");
                        panic!("fork at '{target_label}' failed with status {status}: {error_body}");
                    }

                    let resp: serde_json::Value = serde_json::from_str(
                        &res.text().await.expect("failed to read response body"),
                    )
                    .expect("response body is valid JSON");

                    let new_conv_id = resp["id"]
                        .as_str()
                        .expect("fork response missing 'id'")
                        .to_string();
                    let clone_path: Vec<(String, i64)> = resp["selected_path_variants"]
                        .as_array()
                        .expect("selected_path_variants is array")
                        .iter()
                        .map(|pair| {
                            (
                                pair[0].as_str().expect("id is string").to_string(),
                                pair[1].as_i64().expect("variant is integer"),
                            )
                        })
                        .collect();

                    // Positional label registration: the clone is the linear
                    // root→forking-point path, so the spec's active path up to
                    // and including the forking point maps 1:1 onto the
                    // response's selected_path_variants ids (fresh UUIDs).
                    let target_idx = active_path
                        .iter()
                        .position(|label| label == target_label)
                        .expect("fork target is on the active path");
                    let forked_path: Vec<String> = active_path[..=target_idx].to_vec();
                    assert_eq!(
                        forked_path.len(),
                        clone_path.len(),
                        "fork clone path has {} nodes but the spec path to \
                         '{target_label}' has {} ({:?})",
                        clone_path.len(),
                        forked_path.len(),
                        forked_path
                    );

                    // Dense contract assertion on the fork response: the
                    // clone's bvcv keys are EXACTLY the turn user (U) nodes
                    // with ≥1 child (plan 0050). In a linear clone every U node
                    // except the last has ≥1 child, and the source label at
                    // position i maps onto the clone node id at position i — so
                    // a clone node is a bvcv key iff its source label is a U
                    // node and it is not the last clone node. No all-1s
                    // fallback: the run-internal (non-U) nodes are never keys.
                    if !resp["branch_viewed_child_variant"].is_object() {
                        panic!(
                            "fork at '{target_label}': response is missing the \
                             branch_viewed_child_variant field — raw body: {}",
                            serde_json::to_string(&resp).expect("serialize fork response")
                        );
                    }
                    let fork_resp_bvcv: HashMap<String, i64> =
                        serde_json::from_value(resp["branch_viewed_child_variant"].clone())
                            .expect("bvcv in fork response");
                    let mut expected_clone_bvcv: HashMap<String, i64> = HashMap::new();
                    for (i, (clone_id, _variant)) in clone_path.iter().enumerate() {
                        if i < clone_path.len() - 1 && tree.is_user(&forked_path[i]) {
                            expected_clone_bvcv.insert(clone_id.clone(), 1);
                        }
                    }
                    if fork_resp_bvcv != expected_clone_bvcv {
                        panic!(
                            "fork at '{target_label}': response bvcv is not the dense \
                             U-keys-only map over the clone path — expected {:?}, got {:?}",
                            expected_clone_bvcv, fork_resp_bvcv
                        );
                    }

                    let mut fork_ctx = BranchCtx::new(new_conv_id.clone());
                    for (label, (id, _variant)) in forked_path.iter().zip(clone_path.iter()) {
                        fork_ctx.register(label, id);
                    }
                    let clone_tree =
                        Tree::from_api(&self.client, &self.base_url, &new_conv_id, fork_ctx.clone())
                            .await;
                    self.trees.insert(new_conv_id.clone(), clone_tree);
                    self.branches.insert(new_conv_id.clone(), fork_ctx);
                    self.name_to_id.insert(name.clone(), new_conv_id.clone());
                    self.push_cleanup(new_conv_id.clone());

                    // Grow continues against the first conversation; the
                    // forked conversation is an assertion target. Its bvcv is
                    // the dense all-1s map of the fresh linear clone; the
                    // first conversation's tracked map is untouched.
                }
                // ── Rejected attempts ────────────────────────────────────
                // A *rejected* attempt is a real frontend action: the user
                // is looking at a visible message and performs the op; the
                // backend rejects it with a 400 and nothing changes. So the
                // gate is `require_visible` (broader than the positive
                // edit/fork on-path gate — the user can *attempt* any
                // visible op, the backend decides), the payload is built
                // identically to the positive arm, and the 400 body must
                // contain the expected error substring (pinning the
                // backend's exact rejection reason). On rejection there is
                // no bvcv sync, no restructure, no refetch, no label or
                // cleanup registration — grow continues.
                TreeStep::ExpectEditRejected { target_label, new_content, expected_error } => {
                    require_visible("expect_edit_rejected", target_label, &active_path, &tree);

                    let target_id = ctx.require_id(target_label);
                    // Identical payload to the positive edit arm: the complete
                    // tracked dense map, translated to UUIDs.
                    let edit_bvcv =
                        dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);
                    let body = json!({
                        "content": new_content,
                        "branch_viewed_child_variant": edit_bvcv,
                    });
                    let body_str = serde_json::to_string(&body).expect("serialize expect-edit-rejected body");

                    let res = self
                        .client
                        .put(&format!(
                            "{}/conversations/{}/messages/{}",
                            self.base_url, conv_id, target_id
                        ))
                        .header("content-type", "application/json")
                        .body(body_str)
                        .send()
                        .await
                        .expect("PUT /conversations/{id}/messages/{msg_id} failed");
                    let status = res.status();
                    let resp_body = res
                        .text()
                        .await
                        .expect("failed to read response body");
                    if status.as_u16() != 400 {
                        panic!(
                            "expect_edit_rejected('{target_label}'): expected a 400 \
                             rejection, got status {status}: {resp_body}"
                        );
                    }
                    if !resp_body.contains(expected_error) {
                        panic!(
                            "expect_edit_rejected('{target_label}'): 400 body does not \
                             contain expected error '{expected_error}' — raw body: {resp_body}"
                        );
                    }
                    // Rejected: nothing changed. No sync, no restructure, no
                    // refetch, no registration — grow continues.
                }
                TreeStep::ExpectDeleteRejected { target_label, sibling_set, expected_error } => {
                    require_visible("expect_delete_rejected", target_label, &active_path, &tree);

                    let target_id = ctx.require_id(target_label);
                    // Route selection (plan 0050) — identical to the positive
                    // delete arm: a run member (non-U) goes to the runs route
                    // (DELETE /runs/{run_id}, run_id = "r_" + head id); a U
                    // node to the messages route (DELETE /messages/{id}).
                    let delete_url = if tree.is_user(target_label) {
                        format!(
                            "{}/conversations/{}/messages/{}",
                            self.base_url, conv_id, target_id
                        )
                    } else {
                        let (_, head_label) = run_anchor(&tree, target_label);
                        let head_id = ctx.require_id(&head_label);
                        format!(
                            "{}/conversations/{}/runs/r_{head_id}",
                            self.base_url, conv_id
                        )
                    };
                    // Identical payload to the positive delete arm: the
                    // complete tracked dense map (including the target's own
                    // entry), plus the unconditional delete_sibling_set field.
                    let delete_bvcv =
                        dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);
                    let body = json!({
                        "branch_viewed_child_variant": delete_bvcv,
                        "delete_sibling_set": *sibling_set,
                    });
                    let body_str = serde_json::to_string(&body).expect("serialize expect-delete-rejected body");

                    let res = self
                        .client
                        .delete(&delete_url)
                        .header("content-type", "application/json")
                        .body(body_str)
                        .send()
                        .await
                        .expect("delete (runs/messages route) failed");
                    let status = res.status();
                    let resp_body = res
                        .text()
                        .await
                        .expect("failed to read response body");
                    if status.as_u16() != 400 {
                        panic!(
                            "expect_delete_rejected{}('{target_label}'): expected a 400 \
                             rejection, got status {status}: {resp_body}",
                            if *sibling_set { " (sibling set)" } else { "" }
                        );
                    }
                    if !resp_body.contains(expected_error) {
                        panic!(
                            "expect_delete_rejected{}('{target_label}'): 400 body does not \
                             contain expected error '{expected_error}' — raw body: {resp_body}",
                            if *sibling_set { " (sibling set)" } else { "" }
                        );
                    }
                    // Rejected: nothing changed. No sync, no restructure, no
                    // refetch, no registration — grow continues.
                }
                TreeStep::ExpectForkRejected { target_label, expected_error } => {
                    require_visible("expect_fork_rejected", target_label, &active_path, &tree);

                    let target_id = ctx.require_id(target_label);
                    // Identical payload to the positive fork arm: the complete
                    // tracked dense map, translated to UUIDs.
                    let fork_bvcv =
                        dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);
                    let body = json!({
                        "forking_point_id": target_id,
                        "branch_viewed_child_variant": fork_bvcv,
                    });
                    let body_str = serde_json::to_string(&body).expect("serialize expect-fork-rejected body");

                    let res = self
                        .client
                        .post(&format!("{}/conversations/{}/fork", self.base_url, conv_id))
                        .header("content-type", "application/json")
                        .body(body_str)
                        .send()
                        .await
                        .expect("POST /conversations/{id}/fork failed");
                    let status = res.status();
                    let resp_body = res
                        .text()
                        .await
                        .expect("failed to read response body");
                    if status.as_u16() != 400 {
                        panic!(
                            "expect_fork_rejected('{target_label}'): expected a 400 \
                             rejection, got status {status}: {resp_body}"
                        );
                    }
                    if !resp_body.contains(expected_error) {
                        panic!(
                            "expect_fork_rejected('{target_label}'): 400 body does not \
                             contain expected error '{expected_error}' — raw body: {resp_body}"
                        );
                    }
                    // Rejected: no conversation was created. No sync, no
                    // restructure, no refetch, no registration — grow
                    // continues.
                }
                TreeStep::ExpectChatRejected { target_label, message, expected_error } => {
                    require_visible("expect_chat_rejected", target_label, &active_path, &tree);

                    let parent_id = ctx.require_id(target_label);
                    // Identical payload to the positive chat arm: the complete
                    // tracked dense map, translated to UUIDs.
                    let chat_bvcv =
                        dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);
                    let body = json!({
                        "conversation_id": conv_id.clone(),
                        "message": message,
                        "model_id": "test-model",
                        "parent_id": parent_id,
                        "branch_viewed_child_variant": chat_bvcv,
                    });
                    let body_str = serde_json::to_string(&body).expect("serialize expect-chat-rejected body");

                    let res = self
                        .client
                        .post(&format!("{}/", self.base_url))
                        .header("content-type", "application/json")
                        .body(body_str)
                        .send()
                        .await
                        .expect("POST / failed");
                    let status = res.status();
                    let resp_body = res
                        .text()
                        .await
                        .expect("failed to read response body");
                    if status.as_u16() != 400 {
                        panic!(
                            "expect_chat_rejected('{target_label}'): expected a 400 \
                             rejection, got status {status}: {resp_body}"
                        );
                    }
                    if !resp_body.contains(expected_error) {
                        panic!(
                            "expect_chat_rejected('{target_label}'): 400 body does not \
                             contain expected error '{expected_error}' — raw body: {resp_body}"
                        );
                    }
                    // Rejected: nothing changed. No sync, no restructure, no
                    // refetch, no registration — grow continues.
                }
                TreeStep::ExpectBranchRejected { target_label, expected_error } => {
                    require_visible("expect_branch_rejected", target_label, &active_path, &tree);

                    let target_id = ctx.require_id(target_label);
                    // Identical payload to the positive branch arm: the complete
                    // tracked dense map, translated to UUIDs, plus the run target
                    // and an empty tool set. A rejected attempt leaves no trace —
                    // this step passes a BARE node id as `run_id` (no `r_`),
                    // which the prefix guard must reject with a 400 (wrong id
                    // kind, not a lookup miss) — the namespacing rejection tests
                    // (plan 0050) pin exactly this. `ExpectBranchRejectedRun`
                    // is the same shape with a WELL-FORMED `r_…` run id, which
                    // gets past the prefix guard and reaches the post-prefix
                    // validations (head lookup, bvcv up-walk, …) instead.
                    let branch_bvcv =
                        dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);
                    let body = json!({
                        "run_id": target_id,
                        "tools": [],
                        "branch_viewed_child_variant": branch_bvcv,
                    });
                    let body_str = serde_json::to_string(&body).expect("serialize expect-branch-rejected body");

                    let res = self
                        .client
                        .post(&format!("{}/conversations/{}/branch", self.base_url, conv_id))
                        .header("content-type", "application/json")
                        .body(body_str)
                        .send()
                        .await
                        .expect("POST /conversations/{id}/branch failed");
                    let status = res.status();
                    let resp_body = res
                        .text()
                        .await
                        .expect("failed to read response body");
                    if status.as_u16() != 400 {
                        panic!(
                            "expect_branch_rejected('{target_label}'): expected a 400 \
                             rejection, got status {status}: {resp_body}"
                        );
                    }
                    if !resp_body.contains(expected_error) {
                        panic!(
                            "expect_branch_rejected('{target_label}'): 400 body does not \
                             contain expected error '{expected_error}' — raw body: {resp_body}"
                        );
                    }
                    // Rejected: nothing changed. No sync, no restructure, no
                    // refetch, no registration — grow continues.
                }
                TreeStep::ExpectBranchRejectedRun { target_label, expected_error } => {
                    require_visible("expect_branch_rejected_run", target_label, &active_path, &tree);

                    let target_id = ctx.require_id(target_label);
                    // Same shape as the `ExpectBranchRejected` arm, with the ONE
                    // change: the run_id is WELL-FORMED (`r_{target}`), past the
                    // prefix guard, so the post-prefix validations (head lookup,
                    // bvcv up-walk, …) are what must reject with a 400.
                    let branch_bvcv =
                        dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);
                    let body = json!({
                        "run_id": format!("r_{target_id}"),
                        "tools": [],
                        "branch_viewed_child_variant": branch_bvcv,
                    });
                    let body_str = serde_json::to_string(&body).expect("serialize expect-branch-rejected-run body");

                    let res = self
                        .client
                        .post(&format!("{}/conversations/{}/branch", self.base_url, conv_id))
                        .header("content-type", "application/json")
                        .body(body_str)
                        .send()
                        .await
                        .expect("POST /conversations/{id}/branch failed");
                    let status = res.status();
                    let resp_body = res
                        .text()
                        .await
                        .expect("failed to read response body");
                    if status.as_u16() != 400 {
                        panic!(
                            "expect_branch_rejected_run('{target_label}'): expected a 400 \
                             rejection, got status {status}: {resp_body}"
                        );
                    }
                    if !resp_body.contains(expected_error) {
                        panic!(
                            "expect_branch_rejected_run('{target_label}'): 400 body does not \
                             contain expected error '{expected_error}' — raw body: {resp_body}"
                        );
                    }
                    // Rejected: nothing changed. No sync, no restructure, no
                    // refetch, no registration — grow continues.
                }
                // Navigate steps are emitted by switch_sibling() during spec
                // construction. Replay the NavOp into bvcv; the viewed path re-derives
                // at the top of the next iteration, so nothing else to update here.
                TreeStep::Navigate => {
                    if nav_op_idx < spec.navigation_ops.len() {
                        let op = &spec.navigation_ops[nav_op_idx];

                        // Per visibility rules (strict): the SOURCE — the sibling
                        // currently being viewed — must be on the active path. You can
                        // only switch among the siblings of a node you are looking at.
                        if !is_on_active_path(&op.target, &active_path) {
                            panic!(
                                "switch_sibling: source '{}' is not on the active path\n\
                                 \x20 (you can only switch among siblings of a node you are currently viewing)",
                                op.target,
                            );
                        }

                        // For switch_sibling's variant parameter, ONLY SIBLINGS OF
                        // TARGETED MESSAGE are allowed. Validate that a child of the
                        // target's parent actually carries this variant (after
                        // deletes, variant numbers are not contiguous positions).
                        let target_parent = tree
                            .parent_of(&op.target)
                            .expect("switch_sibling target must have a parent in the created tree")
                            .clone();
                        let siblings = tree
                            .children_of(&target_parent)
                            .expect("switch_sibling target's parent must have children in the created tree");
                        if !siblings.iter().any(|(_, v)| *v == op.variant) {
                            let available: Vec<i64> = siblings.iter().map(|(_, v)| *v).collect();
                            panic!(
                                "switch_sibling: variant {} for '{}' does not match child's variant (parent '{}' has variants {:?})",
                                op.variant, op.target, target_parent, available
                            );
                        }

                        // Replay this NavOp into local bvcv state: navigation
                        // updates exactly one value in the dense map (the
                        // target's parent, derived from the live tree — not
                        // captured at spec-build time, where the tree was
                        // incomplete); the key set is untouched. Under the
                        // dense contract every node with children already has
                        // an entry, so an absent parent key is a testkit
                        // desync — and navigation must never CREATE entries.
                        match self.branch_viewed_child_variant.get_mut(&target_parent) {
                            Some(entry) => *entry = op.variant,
                            None => panic!(
                                "switch_sibling: parent '{}' has no entry in the tracked \
                                 dense map {:?} — every node with children must \
                                 already be a key, and navigation never creates \
                                 entries (testkit desync)",
                                target_parent,
                                self.branch_viewed_child_variant
                            ),
                        }

                        nav_op_idx += 1;
                    }
                }
            }
        }

        // Navigation state is intentionally NOT synced to the DB here. The
        // backend has no navigate endpoint: navigation (`switch_sibling`) is
        // frontend/testkit in-memory state that only persists as a side effect
        // of edit ops (chat/branch/edit/delete/fork).
        // A fresh GET therefore reflects the last EDIT, not the last
        // navigation — matching a real user who leaves the page after
        // navigating without editing. Tests that need a node to be visible
        // must navigate (switch_sibling) and then edit, exactly as a frontend
        // user would; the final GET asserts on the persisted last-edit path,
        // not a forced navigation.

        let tree_ctx = ctx.clone();
        let api_tree = Tree::from_api(&self.client, &self.base_url, &conv_id, tree_ctx).await;

        // Dense size oracle (plan 0050): the GET's bvcv key set must be exactly
        // the turn user (U) nodes with ≥1 child — the U nodes (role=user) that
        // appear as some message's parent. Values may lag (they are the last
        // edit's; navigation never persists), but the key set is complete at all
        // times. The run-internal (non-U) nodes are never keys even though they
        // have a forced linear child.
        let parents_with_children: HashSet<&String> = api_tree
            .messages
            .values()
            .filter_map(|m| m.parent_message_id.as_ref())
            .filter(|p| api_tree.messages.contains_key(p.as_str()))
            .collect();
        let u_nodes_with_children: HashSet<&String> = api_tree
            .messages
            .values()
            .filter(|m| m.role == "user")
            .filter(|m| parents_with_children.contains(&m.id))
            .map(|m| &m.id)
            .collect();
        if api_tree.branch_viewed_child_variant.len() != u_nodes_with_children.len() {
            panic!(
                "dense size oracle: GET bvcv has {} entries but the tree has {} \
                 U nodes (role=user) with ≥1 child ({:?}) — bvcv keys are exactly \
                 the turn user nodes with a child (plan 0050)",
                api_tree.branch_viewed_child_variant.len(),
                u_nodes_with_children.len(),
                u_nodes_with_children
            );
        }

        self.trees.insert(conv_id.clone(), api_tree);

        // bvcv is already populated during grow() by replaying navigation_ops.
        // No transfer needed from spec (which no longer has branch_viewed_child_variant).

        self.branches.insert(conv_id.clone(), ctx);
        self.name_to_id.insert(spec.name.clone(), conv_id.clone());

        self
    }
}

// ── Helpers ────────────────────────────────────────────────────────────

/// Build the `branch_viewed_child_variant` payload to send to the backend for
/// an edit operation.
///
/// The payload is the testkit's complete tracked dense map, wholesale (dense
/// in): every tracked label → its UUID, translated — no target parameter, no
/// tree traversal, no filtering. The backend validates the full key set
/// (unknown and missing keys) and the target's path consistency against it.
///
/// bvcv is NEVER derived from tree structure here. It comes exclusively from
/// the testkit's tracked navigation state (`tracked`), which is populated only
/// by wholesale sync from edit-op responses (including the conversation-
/// creating chat) and `switch_sibling` NavOp replay during `grow()`. If a
/// tracked label has no registered UUID, that is a testkit desync — panic
/// loudly; never silently skip.
fn dense_bvcv_payload(
    tracked: &HashMap<String, i64>,
    label_to_id: &HashMap<String, String>,
) -> serde_json::Map<String, serde_json::Value> {
    let mut map: serde_json::Map<String, serde_json::Value> = serde_json::Map::new();
    for (label, variant) in tracked {
        let uuid = label_to_id.get(label).unwrap_or_else(|| {
            panic!(
                "dense_bvcv_payload: tracked label '{}' has no registered UUID \
                 (known: {:?}) — the tracked map and the label registry are \
                 desynced; this is a testkit bug",
                label,
                label_to_id.keys().collect::<Vec<_>>()
            )
        });
        map.insert(uuid.clone(), serde_json::json!(*variant));
    }
    map
}

impl Forest {
    pub fn first_conv_id(&self) -> String {
        self.first_conv_id
            .clone()
            .expect("no conversations grown")
    }
}
