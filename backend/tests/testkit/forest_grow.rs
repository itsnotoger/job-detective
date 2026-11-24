//! Forest bootstrap, tree growth, and navigation simulation.
//!
//! Contains the `ForestGrow` trait with methods for:
//! - `check_backend()` / `assert_clean()` — bootstrap
//! - `grow()` — walk the tree spec step by step (root, chat, branch, edit,
//!   delete, fork, navigate, the expect-rejected variants, and the
//!   expect-status assertions), emit HTTP, record IDs — and capture every
//!   executed op's response, keyed by its op auto-label (plan 0134 I1, see
//!   `Forest::op_response`)
//!
//! Rejected attempts (backend 400s) are spec steps — `expect_edit_rejected`
//! / `expect_delete_rejected` / `expect_fork_rejected` — replayed over the
//! public API and asserted on the rejection body; the spec is the complete
//! operation history, positive and negative.
//!
//! Navigation is modeled faithfully: the spec-level `.switch_sibling()`
//! updates the testkit's internal `branch_viewed_child_variant` (frontend
//! state, no DB write), and edit ops (chat/branch/edit/delete/fork) persist
//! that state to the DB as a side effect. The testkit must never call the view
//! endpoint (PUT /conversations/:id/view) to *set* navigation state — a test
//! navigates there (edit ops + `switch_sibling`), it never writes the state it
//! wants. Persisting the tracked state (whose values the testkit only legally
//! reached via the nav writers) via `Forest::flush_bvcv` IS the D13 seen/unseen
//! surface (plan 0134 I10) — the view endpoint is the public navigation
//! surface (the browser's durable navigation, plan 0033) that the testkit now
//! exercises, not a forbidden shortcut. See the FRONTEND-ONLY SURFACE doc on
//! `put_conversation_view` in `backend/src/handlers/conversations.rs`.

use reqwest::StatusCode;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet};

use super::asserts;
use super::tree_spec::{BranchCtx, CreatedTree, TreeNode, TreeSpec, TreeStep, ROOT_ASSISTANT, ROOT_NOTICE, ROOT_USER};
use super::tree_state::Tree;

use super::http;
use super::Forest;

mod modify;
mod run;

/// Convert UUID-keyed bvcv entries from backend response to label keys.
///
/// Every created node is auto-labeled and registered during `grow()`, so any
/// response bvcv entry keyed by an unknown UUID is a testkit bug — a silent
/// skip here would hide a desync between the mirror and the backend.
pub(super) fn sync_bvcv_to_labels(resp_bvcv: &HashMap<String, i64>, ctx: &BranchCtx) -> HashMap<String, i64> {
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
pub(super) fn assert_dense_keyset(op: &str, target_label: &str, tracked: &HashMap<String, i64>, tree: &CreatedTree) {
    let response_keys: BTreeSet<&str> = tracked.keys().map(String::as_str).collect();
    let structural_keys: BTreeSet<&str> = tree.nodes_with_children().map(String::as_str).collect();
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
/// every node in between is either a tool node (`tool_use` / `tool_result`)
/// or a synthetic notice (`role == "synthetic"` — the 0043 staleness notice on
/// a continuation turn, or the 0089 D1 insight kind notice on the creation
/// turn). The first and last nodes keep their existing labels (`first_label`,
/// `last_label`); the intermediate nodes are auto-labeled from the op's base
/// label and their position in the tool round:
///
///   - the `i`-th `tool_use` node        → `{base}_tool_use_{round}`
///   - the `i`-th `tool_result` node     → `{base}_tool_result_{round}`
///   - the synthetic notice              → `{base}_notice`
///
/// where `round` starts at 1 and increments once per `tool_use` (a `tool_use`
/// and its matching `tool_result` therefore share the same round number). This
/// keeps labels stable across runs so later spec steps and assertions can
/// target tool nodes by name. A synthetic notice carries `content_type`
/// `text` — indistinguishable from the U/A text by content_type alone — so the
/// ROLE (passed in `roles`) is the discriminator for it. At most one notice
/// slots into a chain (between the U node and the head), so a single
/// deterministic `{base}_notice` label suffices. Any other `content_type`
/// among the intermediate nodes is a contract violation — the chain is a
/// linear `user(text) → [synthetic(text)] → assistant(tool_use) →
/// user(tool_result) → assistant(text)` and no other intermediate kind is
/// legal — so this panics rather than guessing a label.
///
/// For the no-tool case (`content_types == ["text", "text"]`) this returns
/// exactly `[first_label, last_label]`, so the caller's chain adds reduce to
/// the same two `tree.add`s as the pre-tool path (byte-identical behavior).
pub(super) fn chain_labels(
    content_types: &[String],
    roles: &[String],
    first_label: &str,
    last_label: &str,
    base: &str,
) -> Vec<String> {
    let len = content_types.len();
    assert!(len >= 2, "chain_labels: a chat chain has at least 2 nodes (user + assistant), got {len}");
    assert_eq!(
        roles.len(),
        len,
        "chain_labels: roles/content_types length mismatch ({} roles vs {} content_types)",
        roles.len(),
        len
    );
    let mut labels = Vec::with_capacity(len);
    let mut round = 0usize;
    for i in 0..len {
        if i == 0 {
            labels.push(first_label.to_string());
        } else if i == len - 1 {
            labels.push(last_label.to_string());
        } else if roles[i] == "synthetic" {
            // The synthetic notice (0043 staleness / 0089 D1 kind) slots
            // between the turn U node and the head: tree order U → N → head.
            // content_type 'text' cannot discriminate it from U/A text, so the
            // role is the discriminator. One notice per chain.
            labels.push(format!("{base}_notice"));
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
                     {i} (expected tool_use, tool_result, or a synthetic notice) — the chain \
                     is not a valid tool turn"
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
///   - a branch-flow notice (role `synthetic`) → `{base}_notice`
///
/// where `round` starts at 1 and increments once per `tool_use`. A
/// branch-flow staleness notice (role `synthetic`, content_type `text` —
/// plan 0078 F4 / DD5) takes the `{base}_notice` label; it is discriminated
/// by ROLE (content_type alone cannot tell it from the A text), mirroring
/// `chain_labels` on the chat path. Any OTHER `content_type` among the
/// non-final nodes is a contract violation — a run is a linear
/// `[N?] → [C → R]* → A` tail — so this panics rather than guessing a label.
///
/// For the no-tool case (`content_types == ["text"]`) this returns exactly
/// `[assy_label]`, so the caller's adds reduce to a single `tree.add(assy, U)`.
pub(super) fn run_labels(
    content_types: &[String],
    roles: &[String],
    assy_label: &str,
    base: &str,
    branch_n: usize,
) -> Vec<String> {
    let len = content_types.len();
    assert!(len >= 1, "run_labels: a branch run has at least 1 node (the final A), got {len}");
    assert_eq!(
        roles.len(),
        len,
        "run_labels: roles/content_types length mismatch ({} roles vs {} content_types)",
        roles.len(),
        len
    );
    let mut labels = Vec::with_capacity(len);
    let mut round = 0usize;
    for (i, content_type) in content_types.iter().enumerate() {
        if i == len - 1 {
            labels.push(assy_label.to_string());
        } else if roles[i] == "synthetic" {
            // The branch-flow staleness notice (plan 0078 F4 / DD5) is a run
            // MEMBER that prepends the new run's chain (content_type 'text' —
            // indistinguishable from the A text by content alone). The role is
            // the discriminator; it takes the notice label (mirrors
            // chain_labels' synthetic handling on the chat path).
            labels.push(format!("{base}_notice"));
        } else {
            match content_type.as_str() {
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
pub(super) fn is_on_active_path(label: &str, active_path: &[String]) -> bool {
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
pub(super) fn require_on_active_path(op: &str, target: &str, active_path: &[String]) {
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
pub(super) fn require_visible(op: &str, target: &str, active_path: &[String], tree: &CreatedTree) {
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
/// - `head_label` is the run head — the FIRST run member below the U (the
///   first non-synthetic, non-U node on the path to `label`). A synthetic
///   run-boundary notice (the 0089 insight kind notice or the 0043 staleness
///   notice) sits between the U and the head with `run_id NULL` — it is NOT a
///   run member, so it is skipped. The source run's `run_id` is
///   `"r_" + the head's id` (the namespacing invariant, pinned in the DB).
///
/// No DB access: the head id is a registered label, so the testkit never
/// reads the (not-yet-migrated) `run_id` column at compile time.
pub(super) fn run_anchor(tree: &CreatedTree, label: &str) -> (String, String) {
    // Walk up from the label to the run's U node, collecting the path from the
    // label down to the node directly below the U (that node is the path's last
    // element).
    let mut path: Vec<String> = Vec::new();
    let mut cur = label.to_string();
    let u_label = loop {
        path.push(cur.clone());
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
            break p;
        }
        cur = p;
    };
    // The head is the first node on the path (from the U downward) that is a
    // run member — i.e. not a synthetic run-boundary notice. Walk the path
    // from its tail (the node below the U) toward the label, skipping notices.
    let head_label = path.iter().rev().find(|node| !tree.is_synthetic(node)).cloned().unwrap_or_else(|| {
        panic!(
            "run anchored at U node '{u_label}' has no run member below it — the \
                 path {:?} is all synthetic notices; cannot resolve a run head",
            path
        )
    });
    (u_label, head_label)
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
        let row = sqlx::query!("SELECT COUNT(*) AS count FROM conversations WHERE id = ?", super::TEST_CONVERSATION_ID)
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
        // The conversation kind (plan 0046 D3): the testkit pre-creates the
        // conversation row, so the kind is set THERE — `root_kind` (what the
        // frontend's conversation-creating request sends as `kind`) or the
        // schema default 'chat'. The root chat POST then takes the backend's
        // existing-conversation path, which fetches kind from the row. An
        // invalid value is rejected loudly by the DB's CHECK constraint.
        // Plan 0089 D1/D7: the insight kind notice is a PERSISTED DB row
        // (inserted by the backend's creation path), so an insight
        // conversation must be created through the PUBLIC creation flow — the
        // request's `kind` drives the backend's deferred `conversations`
        // INSERT and the kind-notice row. Two creation modes:
        //
        //   Mode A (pre-create): `application_id` is set (the app link needs a
        //       pre-created row — ChatRequest carries no app link) OR
        //       `root_kind` is absent (the schema default 'chat'). The testkit
        //       pre-creates the row and sends `conversation_id` (the backend's
        //       existing-conversation path).
        //   Mode B (public creation): `root_kind` is set (and `application_id`
        //       is absent). The testkit does NOT pre-create; it sends `kind`
        //       with NO `conversation_id`, and the backend's creation path
        //       creates the row with that kind + the kind-notice row. The real
        //       id is read back from the response. This is the flow the
        //       frontend's Insights launcher uses, and it is what 0089 D1/D7
        //       require the test to exercise.
        //
        // `application_id` and `root_kind` are mutually exclusive (an app-
        // linked conversation must be pre-created, but the public creation
        // flow cannot carry an app link) — an authoring error.
        assert!(
            !(spec.application_id.is_some() && spec.root_kind.is_some()),
            "root_kind and application_id are mutually exclusive: the public \
             creation flow (ChatRequest) carries no application link, so an \
             app-linked conversation must be pre-created — set only one of the two"
        );
        // Grow-time app setup (plan 0134 I7): `link_application` /
        // `bump_application` run between conversation creation and the root
        // chat, so they need a KNOWN conversation id — impossible in Mode B
        // (the public creation flow mints the id in the root chat response).
        // They are also incompatible with `application_id`: Mode A
        // pre-creates that application's FK link itself, so a grow-time link
        // would be a duplicate (or a second app on a pre-linked conversation).
        if spec.link_application.is_some() || spec.bump_application.is_some() {
            assert!(
                spec.root_kind.is_none(),
                "link_application/bump_application are incompatible with root_kind: \
                 the public creation flow (Mode B) has no conversation id before the \
                 root chat, but the link/bump must run before it"
            );
            assert!(
                spec.application_id.is_none(),
                "link_application/bump_application are incompatible with application_id: \
                 Mode A pre-creates the application's FK link itself"
            );
        }

        // Pre-seeded root mode (plan 0136 I1): the spec adopts a pre-seeded
        // childless-U conversation instead of running the
        // conversation-creating root chat. The test that seeded the
        // conversation owns the row and its cleanup (`ConvGuard`).
        if let Some(ref pre_seeded_id) = spec.pre_seeded_conv {
            return self.grow_pre_seeded(&spec, pre_seeded_id.clone()).await;
        }

        let pre_created_conv_id: Option<String> = if let Some(ref app_id) = spec.application_id {
            // Mode A: application-linked conversation — pre-create the row.
            let pool = super::get_db_pool().await;
            // Ensure the application record exists (FK constraint).
            let company = format!("TestApp-{}", spec.name);
            sqlx::query!(r#"INSERT OR IGNORE INTO applications (id, company) VALUES (?, ?)"#, app_id, company,)
                .execute(&pool)
                .await
                .expect("failed to create application record");
            // Track the application so Forest::Drop removes it (after its
            // conversations) — stopping the TestApp-* leak.
            self.push_cleanup_app(app_id.clone());
            let new_conv_id = uuid::Uuid::new_v4().to_string();
            // The kind is the schema default 'chat' (Mode A is always
            // root_kind None — see the mutual-exclusion assert above), so the
            // column is omitted and the default applies.
            sqlx::query!(
                r#"INSERT INTO conversations (id, title, model_id)
                   VALUES (?, ?, 'mock-chat-v1')"#,
                new_conv_id,
                spec.name,
            )
            .execute(&pool)
            .await
            .expect("failed to create conversation");
            // Job link (plan 0044 Inc 2): the m2m row — conversations no
            // longer carries application_id.
            sqlx::query!(
                r#"INSERT INTO conversation_applications (conversation_id, application_id)
                   VALUES (?, ?)"#,
                new_conv_id,
                app_id,
            )
            .execute(&pool)
            .await
            .expect("failed to create conversation application link");
            Some(new_conv_id)
        } else if spec.root_kind.is_none() {
            // Mode A: default-kind conversation — pre-create the row with the
            // schema default 'chat' kind (the column is omitted; the default
            // applies).
            let pool = super::get_db_pool().await;
            let new_conv_id = uuid::Uuid::new_v4().to_string();
            sqlx::query!(
                r#"INSERT INTO conversations (id, title, model_id)
                   VALUES (?, 'Test Chat', 'mock-chat-v1')"#,
                new_conv_id,
            )
            .execute(&pool)
            .await
            .expect("failed to create test conversation");
            Some(new_conv_id)
        } else {
            // Mode B: insight creation — NO pre-creation; the backend's
            // creation path makes the row (with `kind` + the kind-notice row).
            None
        };

        // Mode A: register cleanup + first_conv_id now (the id is known, and
        // registering before the POST ensures cleanup even if the POST fails).
        // Mode B: registered after the POST, once the real id is known.
        if let Some(ref id) = pre_created_conv_id {
            self.push_cleanup(id.clone());
            self.first_conv_id = Some(id.clone());
        }

        // Grow-time app setup (plan 0134 I7): link → bump, both BEFORE the
        // root chat so a staleness scan during the root run sees the link /
        // the bumped revision. Reachable only in Mode A (the assert above
        // excludes root_kind), where the id is the pre-created one. These are
        // setup calls, not edit ops — they are NOT recorded in
        // `op_responses` and do not affect navigation state.
        if let (Some(app_id), Some(ref id)) = (spec.link_application.as_ref(), pre_created_conv_id.as_ref()) {
            let (status, text) = super::http::post_json_status(
                &self.client,
                &format!("{}/conversations/{}/applications/{}", self.base_url, id, app_id),
                &json!({}),
            )
            .await;
            let link_body: serde_json::Value =
                serde_json::from_str(&text).unwrap_or_else(|e| panic!("the link response is valid JSON ({e}): {text}"));
            asserts::status(status, StatusCode::OK);
            asserts::field(&link_body, "/status", &json!("linked"));
        }
        if let Some(app_id) = spec.bump_application.as_ref() {
            let bump_body = super::app::bump_app(
                &self.client,
                &self.base_url,
                app_id,
                &json!({ "company": format!("BumpedCo-{app_id}") }),
            )
            .await;
            let fields_updated = bump_body["fields_updated"].as_i64().unwrap_or(0);
            assert!(fields_updated >= 1, "bump_application bumped the application (fields_updated >= 1): {bump_body}");
        }

        // A freshly grown conversation starts with NO navigation state — the
        // tracked dense map is empty until the conversation-creating chat's
        // response is synced wholesale (seeding {root user → 1}).
        // `branch_viewed_child_variant` is per-conversation navigation state
        // owned by the testkit; it must not leak from a previously grown
        // conversation on the same Forest (e.g. a `grow(a).grow(b)` chain), so
        // reset it here at the start of each grow.
        self.branch_viewed_child_variant.clear();
        // Per-op response capture (plan 0134 I1): cleared here for the same
        // reason as `branch_viewed_child_variant` above — both reflect the
        // most recently grown conversation only, so a `grow(a).grow(b)`
        // chain must not leak a's captured op responses into b's.
        self.clear_op_responses();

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
            "message": match root_user {
                TreeNode::User { content, .. } => content.clone(),
                _ => panic!("root must contain a user message"),
            },
            "model_id": "mock-chat-v1",
            // Always sent (empty `[]` when none) — mirrors the frontend's
            // global enabled tool set, which is dense-in on every chat request.
            // The mock provider's native tool-calling branch (plan 0041) fires
            // when this set is non-empty AND the root user message carries the
            // `[MOCK_NATIVE_TOOL]` marker.
            "tools": spec.root_tools.clone(),
        });
        // Conversation routing (0089 rework):
        // - Mode A (pre-created row): send the pre-created id so the backend's
        //   EXISTING-conversation path appends the root user + assistant pair.
        // - Mode B (insight creation): send NO conversation_id — the backend's
        //   CREATION path generates the id, persists `kind`, and splices +
        //   persists the kind-notice row in the write transaction.
        if let Some(ref id) = pre_created_conv_id {
            root_body["conversation_id"] = json!(id);
        }
        // `kind` is set only for the insight creation flow (Mode B) — the
        // public creation boundary is what assigns it (see the mutual-exclusion
        // assert above). Mode A never sets it (root_kind is None there).
        if let Some(ref kind) = spec.root_kind {
            root_body["kind"] = json!(kind);
        }
        // Reasoning-generation toggle (plan 0052): `None` → the key is
        // OMITTED (the backend applies its documented default `true`);
        // `Some(b)` → sent explicitly.
        if let Some(enabled) = spec.root_generate_reasoning {
            root_body["generate_reasoning"] = json!(enabled);
        }

        let (root_status, root_final, root_raw) =
            super::http::post_run_value(&self.client, &self.base_url, &root_body).await;
        if !root_status.is_success() {
            panic!("POST {} failed with status {root_status}: body={root_raw}", self.base_url);
        }
        let resp: serde_json::Value = root_final
            .unwrap_or_else(|| panic!("root chat: no final (type-less) line in the NDJSON run response: {root_raw}"));
        // Per-op response capture (plan 0134 I1): the root chat records its
        // response under the fixed `root_chat` label (see Forest::op_response
        // for the auto-label scheme).
        self.record_op_response("root_chat".to_string(), root_status, resp.clone());

        // The response's conversation_id is authoritative in both modes:
        // Mode A echoes the pre-created id; Mode B returns the
        // backend-generated id. Derive conv_id from it and register cleanup
        // only for the backend-created row (Mode B) — Mode A's row was
        // registered before the POST (see above) so cleanup holds even if the
        // POST fails.
        let conv_id = resp["conversation_id"].as_str().expect("root chat response missing conversation_id").to_string();
        if pre_created_conv_id.is_none() {
            self.push_cleanup(conv_id.clone());
            self.first_conv_id = Some(conv_id.clone());
        }
        let mut ctx = BranchCtx::new(conv_id.clone());
        // Consume the full persisted chain from the response's `new_messages`:
        // the first node is the user message, the last is the final assistant
        // text reply, and every node between is a tool node (`tool_use` /
        // `tool_result`, plan 0041). Register every node so the mirror and the
        // bvcv sync stay exact.
        let new_messages = resp["new_messages"].as_array().expect("root chat response missing the new_messages array");
        let content_types: Vec<String> = new_messages
            .iter()
            .map(|nm| nm["content_type"].as_str().expect("new_messages[].content_type is string").to_string())
            .collect();
        // Roles discriminate the synthetic notice (0089 D1 kind notice on the
        // creation chain — content_type 'text' is indistinguishable from the
        // U/A text) from the tool nodes (content_type alone suffices for those).
        let roles: Vec<String> = new_messages
            .iter()
            .map(|nm| nm["role"].as_str().expect("new_messages[].role is string").to_string())
            .collect();

        let labels = chain_labels(&content_types, &roles, ROOT_USER, ROOT_ASSISTANT, "$root");

        // Consistency: the chain's first/last ids are the response's
        // user/assistant message ids — a desync is a backend contract
        // violation, so panic rather than proceed on a broken mirror.
        let first_id = new_messages[0]["id"].as_str().expect("new_messages[0].id is string").to_string();
        let last_id =
            new_messages[new_messages.len() - 1]["id"].as_str().expect("new_messages.last().id is string").to_string();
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
        // Mark the synthetic notice on the creation chain — the 0089 insight
        // KIND notice (role `synthetic`). Plan 0102 DD1: it is a USER-RUN MEMBER
        // (it carries the user run's `run_id`, `'r_' || U.id`), NOT a run-boundary
        // node — so it is a BRANCHING POINT (plan 0102 DD3): the run head hangs
        // off it, and it is keyed in the dense bvcv. `run_anchor` still skips it
        // to resolve the real ASSISTANT-run head (the first non-synthetic node
        // below the U).
        for (i, role) in roles.iter().enumerate() {
            if role == "synthetic" {
                tree.mark_synthetic(&labels[i]);
                tree.mark_user_run_member(&labels[i]);
            }
        }
        // Record run membership (plan 0094): the run's members are the chain's
        // non-synthetic, non-user nodes (head + internals); the 0089 insight
        // kind notice (role `synthetic`) is a member of the USER run, not the
        // assistant run recorded here, so it is excluded from this run's
        // membership and survives the assistant run's delete by construction.
        // `run_id = r_{head_id}` — the same id the testkit mints for the
        // delete URL (modify.rs). Must run BEFORE the sync: the key-set assert
        // below compares the response against this post-op mirror.
        let members: Vec<String> =
            labels.iter().filter(|l| !tree.is_synthetic(l) && !tree.is_user(l)).cloned().collect();
        let head = members.first().expect("root chat run must have a head (the first run member)");
        let run_id = format!("r_{}", ctx.require_id(head));
        tree.record_run_members(&members, &run_id);
        let root_bvcv: HashMap<String, i64> =
            serde_json::from_value(resp["branch_viewed_child_variant"].clone()).expect("bvcv in root chat response");
        self.branch_viewed_child_variant = sync_bvcv_to_labels(&root_bvcv, &ctx);
        assert_dense_keyset("root chat", ROOT_USER, &self.branch_viewed_child_variant, &tree);

        // Shared step replay + finalize (plan 0136 I1): the root-chat path
        // enters with the root chat as the last executed op.
        self.replay_steps(&spec, conv_id, ctx, tree, Some("root_chat".to_string())).await
    }
}

impl Forest {
    /// Pre-seeded root mode (plan 0136 I1): adopt a pre-seeded childless-U
    /// conversation as this spec's root instead of running the
    /// conversation-creating root chat.
    ///
    /// The test that seeded the conversation (via `testkit::seed_conversation`
    /// and `seed_childless_u`) owns the row and its cleanup (`ConvGuard`) —
    /// grow does NOT register cleanup for the adopted id. The expected shape
    /// is a childless `U` (role user, parent NULL, variant 0, run_id NULL),
    /// optionally followed by the synthetic run-boundary notice `N` (role
    /// synthetic, parent U, variant 1, run_id NULL — the chat-flow notice,
    /// NOT the insight kind notice: run_id NULL on both nodes, mirroring the
    /// shapes the backend's `/continue` endpoint tests seed).
    ///
    /// Grow GETs the conversation, validates the shape, registers
    /// `$root_user` (and `$root_notice` when the N is present), mirrors the
    /// structure, and syncs the tracked dense bvcv from the GET — no HTTP
    /// edit op fires, so no op label is minted and no last op exists (the
    /// spec's first step is the first executed op).
    async fn grow_pre_seeded(mut self, spec: &TreeSpec, conv_id: String) -> Self {
        // Mutual exclusion with every root-chat creation input: the
        // pre-seeded mode adopts an existing conversation, so none of the
        // root chat's creation machinery may be configured.
        assert!(
            spec.root_messages.is_empty(),
            "pre-seeded root mode: root_messages must be empty (no root chat runs) — got {} nodes",
            spec.root_messages.len()
        );
        assert!(
            spec.application_id.is_none(),
            "pre-seeded root mode: application_id is incompatible (no conversation pre-creation runs)"
        );
        assert!(
            spec.root_kind.is_none(),
            "pre-seeded root mode: root_kind is incompatible (no conversation creation runs)"
        );
        assert!(
            spec.link_application.is_none(),
            "pre-seeded root mode: link_application is incompatible (no root chat runs before it)"
        );
        assert!(
            spec.bump_application.is_none(),
            "pre-seeded root mode: bump_application is incompatible (no root chat runs before it)"
        );
        assert!(spec.root_tools.is_empty(), "pre-seeded root mode: root_tools must be empty (no root chat runs)");
        assert!(
            spec.root_generate_reasoning.is_none(),
            "pre-seeded root mode: root_generate_reasoning is incompatible (no root chat runs)"
        );

        // Fresh navigation state for the adopted conversation (the same reset
        // as the root-chat path — the tracked map is per-conversation and
        // must not leak from a previously grown conversation on the same
        // Forest).
        self.branch_viewed_child_variant.clear();
        self.clear_op_responses();
        self.first_conv_id = Some(conv_id.clone());

        // No push_cleanup: the test owns the adopted row (ConvGuard).

        // Read the pre-seeded shape via the public GET. A non-2xx or a
        // missing field is a contract violation — panic with the raw body.
        let (status, value) =
            http::get_parsed(&self.client, &format!("{}/conversations/{}", self.base_url, conv_id)).await;
        if !status.is_success() {
            panic!("pre-seeded adopt: GET /conversations/{conv_id} failed with status {status}: body={value}");
        }
        let messages = value["messages"].as_array().expect("pre-seeded adopt: GET response missing the messages array");
        if messages.len() != 1 && messages.len() != 2 {
            panic!(
                "pre-seeded adopt: expected 1 or 2 messages (a childless U, optionally \
                 followed by the run-boundary notice N), got {}: {value}",
                messages.len()
            );
        }
        let u = &messages[0];
        let u_id = u["id"].as_str().expect("pre-seeded adopt: messages[0].id is a string").to_string();
        assert_eq!(u["role"].as_str(), Some("user"), "pre-seeded adopt: messages[0] must be the user node: {u}");
        assert_eq!(u["content_type"].as_str(), Some("text"), "pre-seeded adopt: the root U is a text node: {u}");
        assert!(u["parent_message_id"].is_null(), "pre-seeded adopt: the root U is parentless: {u}");
        assert_eq!(u["variant"].as_i64(), Some(0), "pre-seeded adopt: the root U has variant 0: {u}");
        assert!(u["run_id"].is_null(), "pre-seeded adopt: the root U is childless and run-less (run_id NULL): {u}");

        let mut ctx = BranchCtx::new(conv_id.clone());
        ctx.register(ROOT_USER, u_id.clone());
        let mut tree = CreatedTree::default();
        tree.mark_user(ROOT_USER);

        if messages.len() == 2 {
            let n = &messages[1];
            assert_eq!(
                n["role"].as_str(),
                Some("synthetic"),
                "pre-seeded adopt: messages[1] must be the synthetic notice N: {n}"
            );
            assert_eq!(n["content_type"].as_str(), Some("text"), "pre-seeded adopt: the notice N is a text node: {n}");
            assert_eq!(
                n["parent_message_id"].as_str(),
                Some(u_id.as_str()),
                "pre-seeded adopt: the notice N is a child of the root U: {n}"
            );
            assert_eq!(n["variant"].as_i64(), Some(1), "pre-seeded adopt: the notice N has variant 1: {n}");
            assert!(
                n["run_id"].is_null(),
                "pre-seeded adopt: the notice N is a run-boundary node (run_id NULL, NOT a kind notice): {n}"
            );
            let n_id = n["id"].as_str().expect("pre-seeded adopt: messages[1].id is a string").to_string();
            ctx.register(ROOT_NOTICE, n_id);
            tree.add(ROOT_NOTICE, ROOT_USER);
            // Run-boundary notice (run_id NULL): marked synthetic only — NOT a
            // user-run member, so it is NOT a branching point and the dense
            // bvcv keys it out.
            tree.mark_synthetic(ROOT_NOTICE);
        }

        // Sync the tracked dense bvcv from the GET's dense map. A missing
        // field is a contract violation.
        if !value["branch_viewed_child_variant"].is_object() {
            panic!(
                "pre-seeded adopt: GET response is missing the \
                 branch_viewed_child_variant field — body: {value}"
            );
        }
        let resp_bvcv: HashMap<String, i64> =
            serde_json::from_value(value["branch_viewed_child_variant"].clone()).expect("bvcv in pre-seeded GET");
        self.branch_viewed_child_variant = sync_bvcv_to_labels(&resp_bvcv, &ctx);
        assert_dense_keyset("pre-seeded adopt", ROOT_USER, &self.branch_viewed_child_variant, &tree);

        // No root chat ran, so no last op — the spec's first step is the
        // first executed op.
        self.replay_steps(spec, conv_id, ctx, tree, None).await
    }

    /// Shared step replay + finalize (plan 0136 I1): replays the spec's steps
    /// against the already-established conversation (root chat or pre-seeded
    /// adopt) and finalizes (refetch + dense size oracle + registry inserts).
    /// `last_op` is the last executed op's auto-label so far — the root
    /// chat's label on the root-chat path, `None` on the pre-seeded path.
    async fn replay_steps(
        mut self,
        spec: &TreeSpec,
        conv_id: String,
        mut ctx: BranchCtx,
        mut tree: CreatedTree,
        last_op: Option<String>,
    ) -> Self {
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
        // Per-grow op counters for the op auto-labels (plan 0134 I1) that do
        // NOT share a counter with the node auto-labels: keyed
        // `"{T}|{kind}"` for the edit / delete / fork ops and the six
        // rejected kinds — the k in `{T}_{kind}_{k}` is this map's value
        // before increment.
        let mut op_counts: HashMap<String, usize> = HashMap::new();
        // The last executed op's auto-label (plan 0134 I1): `expect_status`
        // steps evaluate against it. Seeded by the caller (the root chat's
        // label on the root-chat path, `None` on the pre-seeded path); every
        // op arm updates it to the label its helper returned; the `Navigate`
        // and `ExpectStatus` arms leave it unchanged.
        let mut last_op = last_op;

        for step in spec.steps.iter() {
            let active_path = tree.derive_active_path(&self.branch_viewed_child_variant);
            match step {
                TreeStep::Branch { target_label, nodes, tools } => {
                    last_op = Some(
                        self.grow_branch(
                            target_label,
                            nodes,
                            tools,
                            active_path,
                            conv_id.clone(),
                            &mut ctx,
                            &mut tree,
                            &mut branch_counts,
                        )
                        .await,
                    );
                }
                TreeStep::Chat { target_label, ctx: chat_ctx } => {
                    last_op = Some(
                        self.grow_chat(
                            target_label,
                            chat_ctx,
                            active_path,
                            conv_id.clone(),
                            &mut ctx,
                            &mut tree,
                            &mut chat_counts,
                        )
                        .await,
                    );
                }
                TreeStep::Edit { target_label, new_content } => {
                    last_op = Some(
                        self.grow_edit(
                            target_label,
                            new_content,
                            active_path,
                            conv_id.clone(),
                            &mut ctx,
                            &mut tree,
                            &mut op_counts,
                        )
                        .await,
                    );
                }
                TreeStep::Delete { target_label, sibling_set, message_route } => {
                    last_op = Some(
                        self.grow_delete(
                            target_label,
                            sibling_set,
                            message_route,
                            active_path,
                            conv_id.clone(),
                            &mut ctx,
                            &mut tree,
                            &mut op_counts,
                        )
                        .await,
                    );
                }
                TreeStep::Fork { target_label, name } => {
                    last_op = Some(
                        self.grow_fork(
                            target_label,
                            name,
                            active_path,
                            conv_id.clone(),
                            &mut ctx,
                            &mut tree,
                            &mut op_counts,
                        )
                        .await,
                    );
                }
                // The continuation protocol (plan 0136 I1): resume a paused
                // run (forms A / bare / multi) or start a run off a viewed
                // head (form B, run_id absent). Rejection form (expected_error
                // Some) asserts the 4xx body and records no trace.
                TreeStep::Continue { run_id, tools, answers, conv, expected_error } => {
                    last_op = Some(
                        self.grow_continue(
                            run_id.as_deref(),
                            tools,
                            answers,
                            conv.as_ref(),
                            expected_error.as_deref(),
                            active_path,
                            conv_id.clone(),
                            &mut ctx,
                            &mut tree,
                            &mut op_counts,
                        )
                        .await,
                    );
                }
                // ── Mid-run application mutation (plan 0136 I2) ──────────
                // The app is seeded by the test (the `seed_app` free fn) and
                // mutated BETWEEN continue ops — the staleness-divergence
                // case. The free fn runs the public API verbatim (asserting
                // its own status), the response is recorded under the
                // per-kind op auto-label (`app_bump_{k}` / `app_del_{k}`, a
                // uniform per-grow counter mirroring `continue_{k}`), and no
                // other state moves: no bvcv sync (app mutations don't touch
                // bvcv), no tree-state update (they create no tree nodes).
                // The consuming test asserts on the recorded response via
                // `op_response("app_bump_0")` / `op_response("app_del_0")`.
                TreeStep::BumpApp { app_id, patch } => {
                    let k = op_counts.entry("app_bump".to_string()).or_insert(0);
                    let op_label = format!("app_bump_{k}");
                    *k += 1;
                    let resp = super::app::bump_app(&self.client, &self.base_url, app_id, patch).await;
                    // The free fn asserts StatusCode::OK before returning, so
                    // the recorded status is the one it verified.
                    self.record_op_response(op_label.clone(), StatusCode::OK, resp);
                    last_op = Some(op_label);
                }
                TreeStep::DeleteApp { app_id } => {
                    let k = op_counts.entry("app_del".to_string()).or_insert(0);
                    let op_label = format!("app_del_{k}");
                    *k += 1;
                    let resp = super::app::delete_app(&self.client, &self.base_url, app_id).await;
                    // The free fn asserts StatusCode::OK before returning, so
                    // the recorded status is the one it verified.
                    self.record_op_response(op_label.clone(), StatusCode::OK, resp);
                    last_op = Some(op_label);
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
                    last_op = Some(
                        self.expect_edit_rejected(
                            target_label,
                            new_content,
                            expected_error,
                            active_path,
                            conv_id.clone(),
                            &mut ctx,
                            &mut tree,
                            &mut op_counts,
                        )
                        .await,
                    );
                }
                TreeStep::ExpectDeleteRejected { target_label, sibling_set, message_route, expected_error } => {
                    last_op = Some(
                        self.expect_delete_rejected(
                            target_label,
                            sibling_set,
                            message_route,
                            expected_error,
                            active_path,
                            conv_id.clone(),
                            &mut ctx,
                            &mut tree,
                            &mut op_counts,
                        )
                        .await,
                    );
                }
                TreeStep::ExpectForkRejected { target_label, expected_error } => {
                    last_op = Some(
                        self.expect_fork_rejected(
                            target_label,
                            expected_error,
                            active_path,
                            conv_id.clone(),
                            &mut ctx,
                            &mut tree,
                            &mut op_counts,
                        )
                        .await,
                    );
                }
                TreeStep::ExpectChatRejected { target_label, message, tools, expected_error } => {
                    last_op = Some(
                        self.expect_chat_rejected(
                            target_label,
                            message,
                            tools,
                            expected_error,
                            active_path,
                            conv_id.clone(),
                            &mut ctx,
                            &mut tree,
                            &mut op_counts,
                        )
                        .await,
                    );
                }
                TreeStep::ExpectBranchRejected { target_label, expected_error } => {
                    last_op = Some(
                        self.expect_branch_rejected(
                            target_label,
                            expected_error,
                            active_path,
                            conv_id.clone(),
                            &mut ctx,
                            &mut tree,
                            &mut op_counts,
                        )
                        .await,
                    );
                }
                TreeStep::ExpectBranchRejectedRun { target_label, expected_error } => {
                    last_op = Some(
                        self.expect_branch_rejected_run(
                            target_label,
                            expected_error,
                            active_path,
                            conv_id.clone(),
                            &mut ctx,
                            &mut tree,
                            &mut op_counts,
                        )
                        .await,
                    );
                }
                // Status assertion (plan 0134 I1 / D3): evaluated against the
                // last executed op's captured response. `last_op` is set by
                // every op arm (the root chat included) and left unchanged by
                // the `Navigate` and `ExpectStatus` arms.
                TreeStep::ExpectStatus { code } => {
                    let Some(ref label) = last_op else {
                        panic!(
                            "expect_status: no preceding op — an expect_status step \
                             must follow an executed op (the root chat, a chat, \
                             branch, edit, delete, fork, or a rejected attempt); \
                             navigation does not count"
                        );
                    };
                    // Every executed op records its response, so a missing
                    // entry is a testkit bug — no fallback.
                    let (status, body) = self.op_response_entry(label).unwrap_or_else(|| {
                        panic!(
                            "expect_status: op '{label}' has no recorded response — \
                             every executed op records its response, so a missing \
                             entry is a testkit bug"
                        )
                    });
                    if *status != *code {
                        panic!(
                            "expect_status: op '{label}' returned status {status}, \
                             expected {code}\n  response body: {body}"
                        );
                    }
                }
                // Field-value assertion (plan 0134 I2 / D2): evaluated
                // against the last executed op's captured response, with
                // the shared RFC 6901 pointer resolver from `asserts`.
                // Like `ExpectStatus`, `last_op` is left unchanged.
                TreeStep::ExpectField { pointer, expected } => {
                    let Some(ref label) = last_op else {
                        panic!(
                            "expect_field: no preceding op — an expect_field step \
                             must follow an executed op (the root chat, a chat, \
                             branch, edit, delete, fork, or a rejected attempt); \
                             navigation does not count"
                        );
                    };
                    // Every executed op records its response, so a missing
                    // entry is a testkit bug — no fallback.
                    let (status, body) = self.op_response_entry(label).unwrap_or_else(|| {
                        panic!(
                            "expect_field: op '{label}' has no recorded response — \
                             every executed op records its response, so a missing \
                             entry is a testkit bug"
                        )
                    });
                    match super::asserts::resolve_pointer(body, pointer) {
                        None => panic!(
                            "expect_field: op '{label}' (status {status}): \
                             pointer '{pointer}' not found in the response body\n  \
                             response body: {body}"
                        ),
                        Some(actual) if actual != expected => panic!(
                            "expect_field: op '{label}' pointer '{pointer}'\n  \
                             expected: {expected}\n  actual:   {actual}\n  \
                             response body: {body}"
                        ),
                        Some(_) => {}
                    }
                }
                // Navigate steps are emitted by switch_sibling() during spec
                // construction. Replay the NavOp into bvcv; the viewed path re-derives
                // at the top of the next iteration, so nothing else to update here.
                TreeStep::Navigate => {
                    nav_op_idx = self.navigate(spec, active_path, &mut tree, nav_op_idx).await;
                }
            }
        }

        // Navigation state is NOT force-synced to the DB here. The testkit
        // must never call the view endpoint (PUT /conversations/:id/view) to
        // *set* navigation state — a test navigates there (edit ops +
        // `switch_sibling`), it never writes the state it wants. Persisting
        // the tracked state (whose values the testkit only legally reached
        // via the nav writers) via `Forest::flush_bvcv` IS the D13 seen/unseen
        // surface (plan 0134 I10). See the module doc above and the
        // FRONTEND-ONLY SURFACE doc on `put_conversation_view` in
        // `backend/src/handlers/conversations.rs`.
        // A fresh GET therefore reflects the last EDIT (or the last explicit
        // `view` persist), not an implicit navigation — matching a real user
        // who leaves the page after navigating without editing. Tests that
        // need a node to be visible must navigate (switch_sibling) and then
        // edit, exactly as a frontend user would; the final GET asserts on
        // the persisted last-edit path, not a forced navigation.

        let tree_ctx = ctx.clone();
        let api_tree = Tree::from_api(&self.client, &self.base_url, &conv_id, tree_ctx).await;

        // Dense size oracle (plan 0050, generalized by plan 0102 DD3): the GET's
        // bvcv key set must be exactly the BRANCHING-POINT nodes with ≥1 child —
        // the U nodes (role=user) that appear as some message's parent, OR a
        // synthetic user-run-member N (a kind notice: a synthetic child of a U
        // node carrying the user run's run_id `'r_'||U.id`). Values may lag (they
        // are the last edit's; navigation never persists), but the key set is
        // complete at all times. Run-internal (non-branching-point) nodes —
        // staleness notices, branch-flow notices, and every assistant-run node —
        // are never keys even though they have a forced linear child.
        let parents_with_children: HashSet<&String> = api_tree
            .messages
            .values()
            .filter_map(|m| m.parent_message_id.as_ref())
            .filter(|p| api_tree.messages.contains_key(p.as_str()))
            .collect();
        // The N discriminator needs the parent's role, so index messages by id.
        let role_by_id: std::collections::HashMap<&str, &str> =
            api_tree.messages.values().map(|m| (m.id.as_str(), m.role.as_str())).collect();
        let branching_points_with_children: HashSet<&String> = api_tree
            .messages
            .values()
            .filter(|m| {
                // A key is present iff the node is a branching point (plan 0102
                // DD3) AND has ≥1 child (structural keyed-ness, not the column
                // value). Mirrors the backend's `is_branching_point`
                // discriminator (conversations.rs / bvcv.rs).
                let is_bp = match m.role.as_str() {
                    "user" => true,
                    "synthetic" => match (m.run_id.as_deref(), m.parent_message_id.as_deref()) {
                        (Some(rid), Some(pid)) => {
                            role_by_id.get(pid).is_some_and(|pr| *pr == "user") && rid == format!("r_{}", pid)
                        }
                        _ => false,
                    },
                    _ => false,
                };
                is_bp && parents_with_children.contains(&m.id)
            })
            .map(|m| &m.id)
            .collect();
        if api_tree.branch_viewed_child_variant.len() != branching_points_with_children.len() {
            panic!(
                "dense size oracle: GET bvcv has {} entries but the tree has {} \
                 branching-point nodes (U OR user-run-member N) with ≥1 child \
                 ({:?}) — bvcv keys are exactly the branching-point nodes with a \
                 child (plan 0050, generalized by plan 0102 DD3)",
                api_tree.branch_viewed_child_variant.len(),
                branching_points_with_children.len(),
                branching_points_with_children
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
pub(super) fn dense_bvcv_payload(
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
    /// Persist the testkit's tracked navigation state to the DB via the
    /// public navigation surface (`PUT /conversations/:id/view`) and capture
    /// the response (plan 0134 I10 / D13 — the persist-and-capture flush).
    ///
    /// The payload is the testkit's ALREADY-TRACKED dense map, translated
    /// label→UUID via [`dense_bvcv_payload`] — a pure function of the
    /// `branch_viewed_child_variant` map. The payload CANNOT carry nav state
    /// the testkit did not legally reach (the only writers are the edit ops'
    /// `sync_bvcv_to_labels` and `switch_sibling`). The handler validates and
    /// echoes the payload verbatim and marks the selected path seen in the
    /// same transaction (conversations.rs), so this does NOT modify the
    /// tracked map.
    ///
    /// The response is recorded under the auto-label `view_{k}` (k = the
    /// view-op execution order, 0-based, reset by `clear_op_responses` — see
    /// `Forest::op_response` for the label scheme). Returns `(status, body)`.
    ///
    /// `conv_id` must name a grown conversation (the tracked map and label
    /// registry are keyed by it).
    pub(super) async fn persist_view(&mut self, conv_id: &str) -> (StatusCode, Value) {
        let ctx = self
            .branches
            .get(conv_id)
            .unwrap_or_else(|| panic!("persist_view: no branch context for conversation {conv_id}"));
        let payload = dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);
        let body = json!({ "branch_viewed_child_variant": payload });
        let url = format!("{}/conversations/{}/view", self.base_url, conv_id);
        let (status, text) = http::put_json_status(&self.client, &url, &body).await;
        let parsed: Value =
            serde_json::from_str(&text).unwrap_or_else(|_| panic!("PUT /view response body is valid JSON: {text}"));
        // k = the view-op execution order (0-based), derived from the captured
        // responses (reset by clear_op_responses). record_op_response panics on
        // a duplicate, so this label is always unique.
        let k = self.next_view_op_index();
        self.record_op_response(format!("view_{k}"), status, parsed.clone());
        (status, parsed)
    }
}
