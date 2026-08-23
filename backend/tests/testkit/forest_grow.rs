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
use std::collections::HashMap;

use super::tree_spec::{BranchCtx, CreatedTree, TreeSpec, TreeStep, TreeNode, ROOT_USER, ROOT_ASSISTANT};
use super::tree_state::Tree;
use crate::testkit::save_user_message_for_branch;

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
/// The backend walks the target's ancestors to root and rejects an edit if the
/// declared bvcv (default 1) ≠ the target's actual variant at any level — so an
/// edit to T is valid ⟺ T is on the client's current viewed path. That is
/// exactly `is_on_active_path`; no ancestor walk or root special case is needed.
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

impl ForestGrow for Forest {
    async fn check_backend(mut self) -> Self {
        let url = super::get_backend_url();
        super::check_backend(&self.client, &url).await;
        self.base_url = url;
        self
    }

    async fn assert_clean(self) -> Self {
        let pool = super::get_db_pool().await;
        // Silent cleanup: remove any stale test conversation so the next test starts clean.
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
            }
            let new_conv_id = uuid::Uuid::new_v4().to_string();
            sqlx::query!(
                r#"INSERT INTO conversations (id, title, model_id, base_url, application_id)
                   VALUES (?, ?, 'test-model', 'http://localhost:1234', ?)"#,
                new_conv_id,
                spec.name,
                spec.application_id.as_deref(),
            )
            .execute(&pool)
            .await
            .expect("failed to create conversation");
            new_conv_id
        } else {
            // Generate a unique conversation ID per test to avoid stale data.
            let pool = super::get_db_pool().await;
            let new_conv_id = uuid::Uuid::new_v4().to_string();
            sqlx::query!(
                r#"INSERT INTO conversations (id, title, model_id, base_url, application_id)
                   VALUES (?, 'Test Chat', 'test-model', 'http://localhost:1234', NULL)"#,
                new_conv_id,
            )
            .execute(&pool)
            .await
            .expect("failed to create test conversation");
            new_conv_id
        };

        self.push_cleanup(conv_id.clone());
        self.first_conv_id = Some(conv_id.clone());

        // A freshly grown conversation starts with NO navigation state — every
        // viewed-child defaults to variant 1. `branch_viewed_child_variant` is
        // per-conversation navigation state owned by the testkit; it must not
        // leak from a previously grown conversation on the same Forest (e.g. a
        // `grow(a).grow(b)` chain), so reset it here at the start of each grow.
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

        let root_body = json!({
            "conversation_id": Some(conv_id.clone()),
            "message": match root_user {
                TreeNode::User { content, .. } => content.clone(),
                _ => panic!("root must contain a user message"),
            },
            "model_id": "test-model",
        });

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
        let root_user_id = resp["user_message_id"].as_str().expect("user_message_id").to_string();
        let root_assy_id = resp["assistant_message_id"].as_str().expect("assistant_message_id").to_string();

        ctx.register(ROOT_USER, &root_user_id);
        ctx.register(ROOT_ASSISTANT, &root_assy_id);

        // Navigation ops are captured by switch_sibling() during spec
        // construction and replayed here. The created tree is built
        // incrementally as each op fires, and the viewed path is derived fresh
        // at every step from the tree + tracked bvcv — no mutable path state is
        // threaded between steps.
        let mut tree = CreatedTree::new();
        let mut nav_op_idx = 0usize;
        // Per-target chat count for auto-labeling unlabeled chat nodes
        // (`{target}_chat_{n}_user` / `{target}_chat_{n}_assy`).
        let mut chat_counts: HashMap<String, usize> = HashMap::new();

        for (_step_idx, step) in spec.steps.iter().enumerate() {
            let active_path = tree.derive_active_path(&self.branch_viewed_child_variant);
            match step {
                TreeStep::Branch { target_label, nodes } => {
                    // One gate: the backend walks the target's ancestors and rejects
                    // unless the target is on the viewed path — exactly `active_path`
                    // derived above.
                    require_on_active_path("branch", target_label, &active_path);

                    let target_id = ctx.require_id(&format!("${target_label}"));

                    for (i, node) in nodes.iter().enumerate() {
                        if !matches!(node, TreeNode::Assy { .. }) {
                            panic!("branch node {} must be assy", i);
                        }

                        let node_content = match node {
                            TreeNode::Assy { content, .. } => content.clone(),
                            _ => unreachable!(),
                        };

                        let pool = super::get_db_pool().await;
                        let (user_msg_id, original_content) =
                            save_user_message_for_branch(&pool, &target_id, &node_content)
                                .await;

                        // Build the bvcv payload for this branch step from the
                        // tracked navigation state, filtered to the target's
                        // ancestor chain. The backend validates bvcv by walking up
                        // from the branch target and checking each ancestor's bvcv,
                        // so the payload must reflect how the test actually navigated
                        // to the target — never a structural guess.
                        let branch_bvcv = ancestors_bvcv_payload(
                            target_label,
                            &tree,
                            &self.branch_viewed_child_variant,
                            &ctx.label_to_id,
                            false,
                        );

                        let branch_body = json!({
                            "message_id": target_id,
                            "branch_viewed_child_variant": branch_bvcv,
                        });

                        let branch_resp: serde_json::Value = super::http::post_json(
                            &self.client,
                            &format!("{}/conversations/{}/branch", self.base_url, conv_id),
                            &branch_body,
                        )
                        .await;

                        let _ = sqlx::query!(
                            "UPDATE conversation_messages SET content = ? WHERE id = ?",
                            original_content,
                            &user_msg_id,
                        )
                        .execute(&pool)
                        .await;

                        // Auto-label unlabeled branch nodes (decision D2) so the
                        // CreatedTree stays a complete structural mirror.
                        let label = match node {
                            TreeNode::Assy { label: Some(ref name), .. } => name.clone(),
                            _ => format!("{}_branch_{}", target_label, i),
                        };

                        let new_assy_id = branch_resp["assistant_message_id"]
                            .as_str()
                            .expect("assistant_message_id")
                            .to_string();

                        // Register before the bvcv sync: the sync panics on
                        // unknown UUIDs, so every response entry must already be
                        // resolvable.
                        ctx.register(&label, &new_assy_id);

                        // Sync backend's bvcv into local state using label keys.
                        // All entries are synced — newly created nodes must be in bvcv
                        // for future navigation to traverse through them.
                        if branch_resp["branch_viewed_child_variant"].is_object() {
                            let resp_bvcv: HashMap<String, i64> =
                                serde_json::from_value(branch_resp["branch_viewed_child_variant"].clone()).expect("bvcv in branch response");
                            let synced = sync_bvcv_to_labels(&resp_bvcv, &ctx);
                            for (_key, variant) in synced {
                                // Store label key directly (unified key space).
                                self.branch_viewed_child_variant.insert(_key.clone(), variant);
                            }
                        }

                        // Record the created sibling in the structure tree
                        // unconditionally — the next step's derived path and any
                        // delete-reattach math rely on the mirror being complete.
                        let parent = tree
                            .parent_of(target_label)
                            .expect("branch target must have a parent in the created tree")
                            .clone();
                        tree.add(&label, &parent);
                    }
                }
                TreeStep::Chat { target_label, ctx: chat_ctx } => {
                    // One gate: the backend walks the target's ancestors and rejects
                    // unless the target is on the viewed path — exactly `active_path`
                    // derived above.
                    require_on_active_path("chat", target_label, &active_path);

                    let parent_id = ctx.require_id(&format!("${target_label}"));

                    // Build the bvcv payload for this chat step from the tracked
                    // navigation state, filtered to the target's ancestor chain.
                    // The backend validates bvcv by walking up from the Chat target
                    // and checking each ancestor's bvcv, so the payload must reflect
                    // how the test actually navigated to the target — never a
                    // structural guess.
                    let chat_bvcv = ancestors_bvcv_payload(
                        target_label,
                        &tree,
                        &self.branch_viewed_child_variant,
                        &ctx.label_to_id,
                        false,
                    );

                    let body = json!({
                        "conversation_id": conv_id.clone(),
                        "message": chat_ctx.message,
                        "model_id": "test-model",
                        "parent_id": parent_id,
                        "branch_viewed_child_variant": chat_bvcv,
                    });
                    let resp: serde_json::Value = super::http::post_json(
                        &self.client,
                        &format!("{}/", self.base_url),
                        &body,
                    )
                    .await;

                    let chat_user_id = resp["user_message_id"].as_str().expect("user_message_id").to_string();
                    let chat_assy_id = resp["assistant_message_id"].as_str().expect("assistant_message_id").to_string();

                    // Auto-label every created node (decision D2) so the
                    // CreatedTree stays a complete structural mirror: explicit
                    // spec labels win, unlabeled nodes get deterministic
                    // `{target}_chat_{n}_user` / `{target}_chat_{n}_assy` labels
                    // (n = this target's prior chat count). All labels are
                    // registered, so every created node is targetable by later
                    // spec steps.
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

                    // Register before the bvcv sync: the sync panics on unknown
                    // UUIDs, so every response entry must already be resolvable.
                    ctx.register(&user_label, &chat_user_id);
                    ctx.register(&assy_label, &chat_assy_id);

                    // Sync backend's bvcv into local state using label keys.
                    if resp["branch_viewed_child_variant"].is_object() {
                        let resp_bvcv: HashMap<String, i64> =
                            serde_json::from_value(resp["branch_viewed_child_variant"].clone()).expect("bvcv in chat response");
                        let synced = sync_bvcv_to_labels(&resp_bvcv, &ctx);
                        for (_key, variant) in synced {
                            // Store label key directly (unified key space).
                            self.branch_viewed_child_variant.insert(_key.clone(), variant);
                        }
                    }

                    // Record the created nodes in the structure tree
                    // unconditionally: the user message is a child of the
                    // target, the assy reply is a child of the user message.
                    // The next step's derived path and delete-reattach math
                    // rely on the mirror being complete.
                    tree.add(&user_label, target_label);
                    tree.add(&assy_label, &user_label);
                }
                TreeStep::Edit { target_label, new_content } => {
                    // Spec-level edit: gated like every other edit op — the
                    // backend's up-walk rejects off-path targets, and the gate
                    // keeps the spec honest pre-HTTP. Rejected attempts are
                    // modeled as Expect*Rejected steps, which gate on
                    // visibility and assert the backend's 400.
                    require_on_active_path("edit", target_label, &active_path);

                    let target_id = ctx.require_id(&format!("${target_label}"));
                    let edit_bvcv = ancestors_bvcv_payload(
                        target_label,
                        &tree,
                        &self.branch_viewed_child_variant,
                        &ctx.label_to_id,
                        false,
                    );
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

                    // The backend's edit contract always returns the sparse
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

                    // Sync the backend's sparse stored bvcv into the tracked
                    // state (merge-insert — mirrors the frontend; no auto-heal).
                    let resp_bvcv: HashMap<String, i64> =
                        serde_json::from_value(resp["branch_viewed_child_variant"].clone())
                            .expect("bvcv in edit response");
                    let synced = sync_bvcv_to_labels(&resp_bvcv, &ctx);
                    for (key, variant) in synced {
                        self.branch_viewed_child_variant.insert(key, variant);
                    }
                }
                TreeStep::Delete { target_label, sibling_set } => {
                    // Visibility gate (not on-path): the backend does no path
                    // check on the delete target — a frontend user can delete
                    // any visible message, including a sibling of a viewed
                    // node (the default-1 fallback case in
                    // test_sibling_set_target_not_viewed).
                    require_visible("delete", target_label, &active_path, &tree);

                    let target_id = ctx.require_id(&format!("${target_label}"));
                    // include_target = true: the backend's repoint rule reads
                    // `payload[T]` — the child of T the client was viewing.
                    let delete_bvcv = ancestors_bvcv_payload(
                        target_label,
                        &tree,
                        &self.branch_viewed_child_variant,
                        &ctx.label_to_id,
                        true,
                    );
                    let body = json!({
                        "branch_viewed_child_variant": delete_bvcv,
                        "delete_sibling_set": *sibling_set,
                    });
                    let body_str = serde_json::to_string(&body).expect("serialize delete body");

                    let res = self
                        .client
                        .delete(&format!(
                            "{}/conversations/{}/messages/{}",
                            self.base_url, conv_id, target_id
                        ))
                        .header("content-type", "application/json")
                        .body(body_str)
                        .send()
                        .await
                        .expect("DELETE /conversations/{id}/messages/{msg_id} failed");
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

                    // The backend's delete contract always returns the sparse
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

                    // Sync the backend's sparse stored bvcv (merge-insert, no
                    // auto-heal — plan decision D1).
                    let resp_bvcv: HashMap<String, i64> =
                        serde_json::from_value(resp["branch_viewed_child_variant"].clone())
                            .expect("bvcv in delete response");
                    let synced = sync_bvcv_to_labels(&resp_bvcv, &ctx);
                    for (key, variant) in synced {
                        self.branch_viewed_child_variant.insert(key, variant);
                    }

                    // Restructure the CreatedTree mirror to match the backend's
                    // reparenting delete (plan section C3). Deleted labels stay
                    // registered in BranchCtx (assert_absent can resolve them).
                    tree.restructure_after_delete(target_label, *sibling_set);
                }
                TreeStep::Fork { target_label, name } => {
                    require_on_active_path("fork", target_label, &active_path);

                    let target_id = ctx.require_id(&format!("${target_label}"));
                    // include_target = false: mirrors the runtime fork exactly —
                    // the handler's ancestor walk never reads the forking
                    // point's own entry.
                    let fork_bvcv = ancestors_bvcv_payload(
                        target_label,
                        &tree,
                        &self.branch_viewed_child_variant,
                        &ctx.label_to_id,
                        false,
                    );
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
                    // forked conversation is an assertion target. Its bvcv
                    // is empty — a fresh linear clone.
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

                    let target_id = ctx.require_id(&format!("${target_label}"));
                    let edit_bvcv = ancestors_bvcv_payload(
                        target_label,
                        &tree,
                        &self.branch_viewed_child_variant,
                        &ctx.label_to_id,
                        false,
                    );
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

                    let target_id = ctx.require_id(&format!("${target_label}"));
                    // Identical payload to the positive delete arm, including
                    // the target's own entry and the unconditional
                    // delete_sibling_set field.
                    let delete_bvcv = ancestors_bvcv_payload(
                        target_label,
                        &tree,
                        &self.branch_viewed_child_variant,
                        &ctx.label_to_id,
                        true,
                    );
                    let body = json!({
                        "branch_viewed_child_variant": delete_bvcv,
                        "delete_sibling_set": *sibling_set,
                    });
                    let body_str = serde_json::to_string(&body).expect("serialize expect-delete-rejected body");

                    let res = self
                        .client
                        .delete(&format!(
                            "{}/conversations/{}/messages/{}",
                            self.base_url, conv_id, target_id
                        ))
                        .header("content-type", "application/json")
                        .body(body_str)
                        .send()
                        .await
                        .expect("DELETE /conversations/{id}/messages/{msg_id} failed");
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

                    let target_id = ctx.require_id(&format!("${target_label}"));
                    // Identical payload to the positive fork arm.
                    let fork_bvcv = ancestors_bvcv_payload(
                        target_label,
                        &tree,
                        &self.branch_viewed_child_variant,
                        &ctx.label_to_id,
                        false,
                    );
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

                        // Replay this NavOp into local bvcv state. The key is the
                        // target's parent, derived from the live tree (not captured at
                        // spec-build time, where the tree was incomplete).
                        self.branch_viewed_child_variant.insert(target_parent.clone(), op.variant);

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

        // Copy the created structure tree onto the BranchCtx so post-grow
        // consumers can walk up from a target to its ancestor chain and
        // filter the tracked bvcv to the relevant nodes.
        ctx.created_tree = tree;

        let tree_ctx = ctx.clone();
        let api_tree = Tree::from_api(&self.client, &self.base_url, &conv_id, tree_ctx).await;

        self.trees.insert(conv_id.clone(), api_tree);

        // bvcv is already populated during grow() by replaying navigation_ops.
        // No transfer needed from spec (which no longer has branch_viewed_child_variant).

        self.branches.insert(conv_id.clone(), ctx);
        self.name_to_id.insert(spec.name.clone(), conv_id.clone());

        self
    }
}

// ── Helpers ────────────────────────────────────────────────────────────

/// Build the `branch_viewed_child_variant` payload to send to the backend for an
/// edit operation targeting `target_label`.
///
/// - chat/branch/fork/edit pass `include_target = false`: the payload is
///   `tracked ∩ ancestors(target)` — the nodes whose bvcv determines whether
///   `target_label` is on the viewed path.
/// - delete passes `include_target = true`: the payload is
///   `tracked ∩ (ancestors(target) ∪ {target})`. The target's own entry is
///   required because the backend's delete repoint rule reads `payload[T]`
///   (the child of T the client was viewing) to determine which of T's
///   children becomes the new viewed child of T's parent.
///
/// bvcv is NEVER derived from tree structure here. It comes exclusively from the
/// testkit's tracked navigation state (`tracked`), which is populated only by
/// `switch_sibling` NavOp replay and backend-response sync during `grow()`. We
/// filter `tracked` down to the relevant node set, then translate the
/// bare-label keys to UUIDs for the backend.
///
/// The `tree` is used for **traversal only** — to enumerate which ancestors
/// matter. It is never consulted for variant *values*; every value in the
/// returned map is exactly what the user navigated to (or the backend last
/// confirmed). A node with no tracked entry is simply omitted, and the
/// backend defaults it to variant 1 — the same contract the frontend relies on.
///
/// This is deliberately stricter than the old structural-derivation approach:
/// if the test did not navigate to `target_label`'s ancestors, the required bvcv
/// entries are absent and the backend rejects the request — exposing the missing
/// navigation rather than masking it with a structurally-correct guess.
fn ancestors_bvcv_payload(
    target_label: &str,
    tree: &CreatedTree,
    tracked: &HashMap<String, i64>,
    label_to_id: &HashMap<String, String>,
    include_target: bool,
) -> serde_json::Map<String, serde_json::Value> {
    // Collect the target's ancestor chain: parent, grandparent, ... up to root.
    // The target itself is handled by `include_target` below.
    let mut ancestors: Vec<&String> = Vec::new();
    let mut current = target_label.to_string();
    loop {
        match tree.parent_of(&current) {
            Some(parent) => {
                ancestors.push(parent);
                current = parent.clone();
            }
            None => break,
        }
    }

    // Keep only tracked entries whose key is on the ancestor chain (plus the
    // target itself when `include_target`), translating each bare-label key
    // to its UUID for the backend contract.
    let mut map: serde_json::Map<String, serde_json::Value> = serde_json::Map::new();
    for (label, variant) in tracked {
        let relevant = ancestors.iter().any(|a| a.as_str() == label.as_str())
            || (include_target && label.as_str() == target_label);
        if relevant {
            if let Some(uuid) = label_to_id.get(label) {
                map.insert(uuid.clone(), serde_json::json!(*variant));
            }
        }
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
