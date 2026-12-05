//! Forest bootstrap, tree growth, and navigation simulation.
//!
//! `ForestGrow::grow` walks a tree spec step by step over the public API
//! (root, chat, branch, edit, delete, fork, navigate, the expect-rejected
//! variants, and the expect-status assertions) — the spec is the complete
//! operation history, positive and negative — and captures every executed
//! op's response (see `Forest::op_response`).
//!
//! Navigation is modeled faithfully: `.switch_sibling()` updates the
//! testkit's internal `branch_viewed_child_variant` (frontend state, no DB
//! write), and edit ops persist that state as a side effect. The testkit
//! never sets navigation state via the view endpoint — see the no-force-sync
//! note in `replay_steps`.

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

/// Dense key-set oracle: after every edit-op response sync, the response's
/// label key set must equal exactly the set of CreatedTree branching-point
/// nodes with >=1 child. The arm's structural step must have run BEFORE the
/// sync, so `tree` is the post-op mirror when this compares. On any mismatch:
/// panic loudly with the op name, the target label, and BOTH sets (sorted, as
/// labels). No fallbacks, no warnings, no partial comparison.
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

/// Label the chat chain's intermediate tool/notice nodes deterministically.
pub(super) fn chain_labels(roles: &[String], first_label: &str, last_label: &str, base: &str) -> Vec<String> {
    let len = roles.len();
    assert!(len >= 2, "chain_labels: a chat chain has at least 2 nodes (user + assistant), got {len}");
    let mut labels = Vec::with_capacity(len);
    let mut round = 0usize;
    for (i, role) in roles.iter().enumerate() {
        if i == 0 {
            labels.push(first_label.to_string());
        } else if i == len - 1 {
            labels.push(last_label.to_string());
        } else if role == "synthetic" {
            labels.push(format!("{base}_notice"));
        } else {
            match role.as_str() {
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
                    "chain_labels: unexpected intermediate role '{other}' at position \
                     {i} (expected tool_use, tool_result, or a synthetic notice) — the chain \
                     is not a valid tool turn"
                ),
            }
        }
    }
    labels
}

pub(super) fn run_labels(roles: &[String], assy_label: &str, base: &str, branch_n: usize) -> Vec<String> {
    let len = roles.len();
    assert!(len >= 1, "run_labels: a branch run has at least 1 node (the final A), got {len}");
    let mut labels = Vec::with_capacity(len);
    let mut round = 0usize;
    for (i, role) in roles.iter().enumerate() {
        if i == len - 1 {
            labels.push(assy_label.to_string());
        } else if role == "synthetic" {
            labels.push(format!("{base}_notice"));
        } else {
            match role.as_str() {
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
                    "run_labels: unexpected non-final role '{other}' at position \
                     {i} (expected tool_use or tool_result) — the run is not a valid tool turn"
                ),
            }
        }
    }
    labels
}

pub trait ForestGrow {
    async fn check_backend(self) -> Self;

    async fn assert_clean(self) -> Self;

    async fn grow(self, spec: TreeSpec) -> Self;
}

pub(super) fn is_on_active_path(label: &str, active_path: &[String]) -> bool {
    active_path.contains(&label.to_string())
}

pub(super) fn require_on_active_path(op: &str, target: &str, active_path: &[String]) {
    if !is_on_active_path(target, active_path) {
        panic!(
            "{op}: target '{target}' is not reachable from the active path {:?}\n\
             \x20 call switch_sibling() to navigate to '{target}' first",
            active_path,
        );
    }
}

/// The visibility gate for delete operations: broader than the edit gate —
/// any visible node (on the active path, or a sibling of one) is deletable,
/// matching the backend's PathCheck::None for delete (bvcv.rs); exercised by
/// `test_delete_nonviewed_leaf`.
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

/// Resolve a run member's run anchor.
///
/// `label` is a member of a run (a non-U node). Walks up to the run's turn
/// user (U) node and returns `(u_label, head_label)`:
/// - `u_label` is the U node — the run's turn anchor, and the parent under
///   which a branch creates the new sibling run;
/// - `head_label` is the run head — `run_anchor` skips ALL synthetic nodes
///   (the insight kind notice included) to resolve the ASSISTANT-run head,
///   the first non-synthetic node below the U.
///
/// No DB access: the head id is a registered label.
pub(super) fn run_anchor(tree: &CreatedTree, label: &str) -> (String, String) {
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
        super::cleanup_test_conversation(&pool).await;
        self
    }

    async fn grow(mut self, spec: TreeSpec) -> Self {
        // Two conversation-creation modes:
        //   Mode A (pre-create): `application_id` is set (the app link needs a
        //       pre-created row — ChatRequest carries no app link) OR `root_kind` is
        //       absent (schema default 'chat'). Pre-create the row and send
        //       `conversation_id` (the backend's existing-conversation path).
        //   Mode B (public creation): `root_kind` is set (and `application_id`
        //       absent). Send `kind` with NO `conversation_id` — the backend creates
        //       the row (and the insight kind-notice row) and mints the id.
        // `application_id` and `root_kind` are mutually exclusive — an authoring
        // error (asserted below).
        assert!(
            !(spec.application_id.is_some() && spec.root_kind.is_some()),
            "root_kind and application_id are mutually exclusive: the public \
             creation flow (ChatRequest) carries no application link, so an \
             app-linked conversation must be pre-created — set only one of the two"
        );
        // Grow-time app setup: `link_application` / `bump_application` run between
        // conversation creation and the root chat so a staleness scan during the root
        // run sees the link / bumped revision (incompatibilities asserted below).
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

        if let Some(ref pre_seeded_id) = spec.pre_seeded_conv {
            return self.grow_pre_seeded(&spec, pre_seeded_id.clone()).await;
        }

        let pre_created_conv_id: Option<String> = if let Some(ref app_id) = spec.application_id {
            let pool = super::get_db_pool().await;
            let company = format!("TestApp-{}", spec.name);
            sqlx::query!(r#"INSERT OR IGNORE INTO applications (id, company) VALUES (?, ?)"#, app_id, company,)
                .execute(&pool)
                .await
                .expect("failed to create application record");
            self.push_cleanup_app(app_id.clone());
            let new_conv_id = uuid::Uuid::new_v4().to_string();
            sqlx::query!(
                r#"INSERT INTO conversations (id, title, model_id)
                   VALUES (?, ?, 'mock-chat-v1')"#,
                new_conv_id,
                spec.name,
            )
            .execute(&pool)
            .await
            .expect("failed to create conversation");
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
            None
        };

        if let Some(ref id) = pre_created_conv_id {
            self.push_cleanup(id.clone());
            self.first_conv_id = Some(id.clone());
        }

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

        // Per-conversation nav state: reset so a grow(a).grow(b) chain does not
        // leak a's entries.
        self.branch_viewed_child_variant.clear();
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
            // Always sent (empty `[]` when none) — mirrors the frontend's dense-in tool
            // set; the mock's native tool-calling branch fires only when this set is
            // non-empty AND the message carries the `[MOCK_NATIVE_TOOL]` marker (mock.rs).
            "tools": spec.root_tools.clone(),
        });
        if let Some(ref id) = pre_created_conv_id {
            root_body["conversation_id"] = json!(id);
        }
        if let Some(ref kind) = spec.root_kind {
            root_body["kind"] = json!(kind);
        }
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
        self.record_op_response("root_chat".to_string(), root_status, resp.clone());

        let conv_id = resp["conversation_id"].as_str().expect("root chat response missing conversation_id").to_string();
        if pre_created_conv_id.is_none() {
            self.push_cleanup(conv_id.clone());
            self.first_conv_id = Some(conv_id.clone());
        }
        let mut ctx = BranchCtx::new(conv_id.clone());
        let new_messages = resp["new_messages"].as_array().expect("root chat response missing the new_messages array");
        let roles: Vec<String> = new_messages
            .iter()
            .map(|nm| nm["role"].as_str().expect("new_messages[].role is string").to_string())
            .collect();

        let labels = chain_labels(&roles, ROOT_USER, ROOT_ASSISTANT, "$root");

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

        for (label, nm) in labels.iter().zip(new_messages.iter()) {
            ctx.register(label, nm["id"].as_str().expect("new_messages[].id is string"));
        }

        if !resp["branch_viewed_child_variant"].is_object() {
            panic!(
                "root chat: response is missing the branch_viewed_child_variant \
                 field — raw body: {}",
                serde_json::to_string(&resp).expect("serialize root chat response")
            );
        }
        let mut tree = CreatedTree::default();
        for i in 1..labels.len() {
            tree.add(&labels[i], &labels[i - 1]);
        }
        tree.mark_user(&labels[0]);
        // The synthetic notice on the creation chain is the insight KIND notice
        // (role `synthetic`): a USER-RUN MEMBER — it carries the user run's `run_id`
        // (`'r_' || U.id`), NOT a run-boundary node — so it is a branching point and
        // is keyed in the dense bvcv. `run_anchor` still skips it to resolve the
        // ASSISTANT-run head (the first non-synthetic node below the U).
        for (i, role) in roles.iter().enumerate() {
            if role == "synthetic" {
                tree.mark_synthetic(&labels[i]);
                tree.mark_user_run_member(&labels[i]);
            }
        }
        // Record run membership: the run's members are the chain's non-synthetic,
        // non-user nodes. The kind notice is a member of the USER run, not this
        // (assistant) run, so it survives the assistant run's delete by
        // construction; `run_id = r_{head_id}` is the same id the testkit mints for
        // the delete URL (modify.rs).
        let members: Vec<String> =
            labels.iter().filter(|l| !tree.is_synthetic(l) && !tree.is_user(l)).cloned().collect();
        let head = members.first().expect("root chat run must have a head (the first run member)");
        let run_id = format!("r_{}", ctx.require_id(head));
        tree.record_run_members(&members, &run_id);
        let root_bvcv: HashMap<String, i64> =
            serde_json::from_value(resp["branch_viewed_child_variant"].clone()).expect("bvcv in root chat response");
        self.branch_viewed_child_variant = sync_bvcv_to_labels(&root_bvcv, &ctx);
        assert_dense_keyset("root chat", ROOT_USER, &self.branch_viewed_child_variant, &tree);

        self.replay_steps(&spec, conv_id, ctx, tree, Some("root_chat".to_string())).await
    }
}

impl Forest {
    /// Pre-seeded root mode: adopt a pre-seeded childless-U conversation
    /// (optionally + the run-boundary notice N, both run_id NULL) as this spec's
    /// root instead of running the conversation-creating root chat. The seeder
    /// owns the row and its cleanup (ConvGuard) — grow registers none. No op
    /// label is minted: the spec's first step is the first executed op.
    async fn grow_pre_seeded(mut self, spec: &TreeSpec, conv_id: String) -> Self {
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

        self.branch_viewed_child_variant.clear();
        self.clear_op_responses();
        self.first_conv_id = Some(conv_id.clone());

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
            tree.mark_synthetic(ROOT_NOTICE);
        }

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

        self.replay_steps(spec, conv_id, ctx, tree, None).await
    }

    async fn replay_steps(
        mut self,
        spec: &TreeSpec,
        conv_id: String,
        mut ctx: BranchCtx,
        mut tree: CreatedTree,
        last_op: Option<String>,
    ) -> Self {
        // The viewed path is derived fresh at every step — a pure function of the
        // tree + tracked bvcv (NavOps were captured by switch_sibling() during spec
        // construction).
        let mut nav_op_idx = 0usize;
        let mut chat_counts: HashMap<String, usize> = HashMap::new();
        // Per-target branch count for auto-labeling branch nodes (`{target}_branch_{n}`
        // and the branch run's tool nodes) — n is the target's prior branch count,
        // known at label-generation time, never derived from backend-assigned
        // variant numbers, so two branches from the same target never share a label.
        let mut branch_counts: HashMap<String, usize> = HashMap::new();
        let mut op_counts: HashMap<String, usize> = HashMap::new();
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
                // The continuation protocol: resume a paused run (forms A / bare / multi) or
                // start a run off a viewed head (form B, run_id absent); the rejection form
                // (expected_error Some) asserts the 4xx body and records no trace.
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
                // Mid-run app mutation: the app is mutated BETWEEN continue ops — the
                // staleness-divergence case (see the grow-time app-setup note above).
                TreeStep::BumpApp { app_id, patch } => {
                    let k = op_counts.entry("app_bump".to_string()).or_insert(0);
                    let op_label = format!("app_bump_{k}");
                    *k += 1;
                    let resp = super::app::bump_app(&self.client, &self.base_url, app_id, patch).await;
                    // The free fn asserts its own success before returning, so the recorded
                    // status is verified.
                    self.record_op_response(op_label.clone(), StatusCode::OK, resp);
                    last_op = Some(op_label);
                }
                TreeStep::DeleteApp { app_id } => {
                    let k = op_counts.entry("app_del".to_string()).or_insert(0);
                    let op_label = format!("app_del_{k}");
                    *k += 1;
                    let resp = super::app::delete_app(&self.client, &self.base_url, app_id).await;
                    self.record_op_response(op_label.clone(), StatusCode::OK, resp);
                    last_op = Some(op_label);
                }
                // A rejected attempt is a real user action on a visible (not necessarily
                // on-path) node — gate require_visible, payload identical to the positive
                // arm, 400 body must contain the expected error substring; no state moves on
                // rejection.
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
                TreeStep::ExpectStatus { code } => {
                    let Some(ref label) = last_op else {
                        panic!(
                            "expect_status: no preceding op — an expect_status step \
                             must follow an executed op (the root chat, a chat, \
                             branch, edit, delete, fork, or a rejected attempt); \
                             navigation does not count"
                        );
                    };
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
                TreeStep::ExpectField { pointer, expected } => {
                    let Some(ref label) = last_op else {
                        panic!(
                            "expect_field: no preceding op — an expect_field step \
                             must follow an executed op (the root chat, a chat, \
                             branch, edit, delete, fork, or a rejected attempt); \
                             navigation does not count"
                        );
                    };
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
                TreeStep::Navigate => {
                    nav_op_idx = self.navigate(spec, active_path, &mut tree, nav_op_idx).await;
                }
            }
        }

        // Navigation state is NOT force-synced to the DB here. The testkit must never
        // call the view endpoint (PUT /conversations/:id/view) to SET navigation
        // state — it navigates (edit ops + `switch_sibling`); persisting the legally
        // reached tracked state via `flush_bvcv` IS the seen/unseen surface. A fresh
        // GET reflects the last edit (or explicit persist), not implicit navigation,
        // so a test that needs a node visible must navigate then edit.

        let tree_ctx = ctx.clone();
        let api_tree = Tree::from_api(&self.client, &self.base_url, &conv_id, tree_ctx).await;

        // Dense size oracle: the GET's bvcv key set must be exactly the
        // BRANCHING-POINT nodes with >=1 child — the U nodes that appear as some
        // message's parent, OR a synthetic user-run-member N (a kind notice carrying
        // the user run's run_id `'r_'||U.id`). Values may lag (they are the last
        // edit's; navigation never persists), but the key set is complete at all
        // times.
        let parents_with_children: HashSet<&String> = api_tree
            .messages
            .values()
            .filter_map(|m| m.parent_message_id.as_ref())
            .filter(|p| api_tree.messages.contains_key(p.as_str()))
            .collect();
        let role_by_id: std::collections::HashMap<&str, &str> =
            api_tree.messages.values().map(|m| (m.id.as_str(), m.role.as_str())).collect();
        let branching_points_with_children: HashSet<&String> = api_tree
            .messages
            .values()
            .filter(|m| {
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

        self.branches.insert(conv_id.clone(), ctx);
        self.name_to_id.insert(spec.name.clone(), conv_id.clone());

        self
    }
}

/// Build the bvcv payload for an edit op: the complete tracked map, wholesale
/// (dense in) — the backend validates the full key set and the target's path
/// consistency against it (bvcv.rs). A tracked label without a registered
/// UUID is a testkit desync (panic, never skip).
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
    /// Persist the tracked map via PUT /view and record the response as `view_{k}`
    /// (k = the view-op execution order — see `Forest::op_response`). The handler
    /// validates, echoes the payload verbatim, and marks the selected path seen
    /// (conversations.rs) — so the tracked map is not modified. The seen/unseen
    /// surface — see the no-force-sync note in `replay_steps`.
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
        let k = self.next_view_op_index();
        self.record_op_response(format!("view_{k}"), status, parsed.clone());
        (status, parsed)
    }
}
