//! Forest bootstrap, tree growth, and navigation simulation.
//!
//! Contains the `ForestGrow` trait with methods for:
//! - `check_backend()` / `assert_clean()` — bootstrap
//! - `grow()` — walk the tree spec step by step (root, chat, branch, edit,
//!   delete, delete_sibling_set, fork, navigate), emit HTTP, record IDs
//! - `fork()` / `edit()` / `delete()` / `delete_sibling_set()` — runtime ops
//!   over the public API, used by negative tests that must exercise backend
//!   400 rejections (spec-level arms panic pre-HTTP instead)
//!
//! Navigation is modeled faithfully: the spec-level `.switch_sibling()` updates
//! the testkit's internal `branch_viewed_child_variant` (frontend state, no DB
//! write), and only edit ops (chat/branch/edit/delete/delete_sibling_set)
//! persist that state to the DB — matching the backend, which has no
//! navigate endpoint.

use serde_json::json;
use std::collections::HashMap;

use super::tree_spec::{resolve_label, BranchCtx, CreatedTree, TreeSpec, TreeStep, TreeNode, ROOT_USER, ROOT_ASSISTANT};
use super::tree_state::{DeleteResult, EditResult, ForkResult, Tree};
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
    /// chat, branch, edit, delete, delete_sibling_set, fork, navigate) over
    /// the public API, and record IDs.
    async fn grow(self, spec: TreeSpec) -> Self;

    /// Fork the first conversation's path at the forking point identified by
    /// `label`, creating a new linear-clone conversation.
    ///
    /// The request carries the testkit's tracked bvcv (filtered to the
    /// forking point's ancestor chain); the backend validates it and rejects
    /// stale navigation with a 400. No testkit reachability gate — the
    /// backend is the validator, so the rejection path is assertable.
    async fn fork(&mut self, forking_point_label: &str) -> ForkResult;

    /// Edit (PUT) the content of the message identified by `label` in the
    /// first conversation, carrying the testkit's tracked bvcv.
    ///
    /// The request carries the testkit's tracked bvcv (filtered to the
    /// target's ancestor chain); the backend validates it pre-write (W6 +
    /// up-walk) and rejects an off-path target with a 400. No testkit
    /// reachability gate — the backend is the validator, so the rejection
    /// path is assertable. On 2xx the response bvcv is synced into the
    /// tracked state and the tree is refetched.
    ///
    /// LIMITATION (post-grow op): operates on the grow-time structure only.
    /// To edit a node created by a previous post-grow op, declare it in the
    /// `TreeSpec` and `grow()` it.
    async fn edit(&mut self, label: &str, new_content: &str) -> EditResult;

    /// Delete (DELETE) the message identified by `label` in the first
    /// conversation, carrying the testkit's tracked bvcv — including the
    /// target's own entry, which the backend's repoint rule reads as
    /// `payload[T]`.
    ///
    /// The backend performs a reparenting delete (the target's children move
    /// onto the target's parent) and rejects edge cases (viewed leaf, root
    /// with children) with a 400. No testkit reachability gate — the backend
    /// is the validator, so the rejection path is assertable. On 2xx the
    /// response bvcv is synced into the tracked state and the tree is
    /// refetched.
    ///
    /// LIMITATION (post-grow op): operates on the grow-time structure only.
    /// The deleted node's label stays in the `BranchCtx`; a later op
    /// targeting it is rejected by the backend with a not-found 400.
    async fn delete(&mut self, label: &str) -> DeleteResult;

    /// Delete (DELETE) the message identified by `label` in the first
    /// conversation with the sibling-set modifier (`delete_sibling_set: true`
    /// in the request body), carrying the testkit's tracked bvcv — including
    /// the target's own entry, which the backend's repoint rule reads.
    ///
    /// Mirrors `delete` exactly except for the modifier: the backend deletes
    /// the target's whole sibling set (every child of the target's parent)
    /// and reattaches each deleted sibling's children to the common parent.
    /// It rejects edge cases (viewed sibling is a leaf, root with children)
    /// with a 400. No testkit reachability gate — the backend is the
    /// validator, so the rejection path is assertable. On 2xx the response
    /// bvcv is synced into the tracked state and the tree is refetched.
    ///
    /// LIMITATION (post-grow op): operates on the grow-time structure only.
    /// The deleted nodes' labels stay in the `BranchCtx`; a later op
    /// targeting them is rejected by the backend with a not-found 400.
    async fn delete_sibling_set(&mut self, label: &str) -> DeleteResult;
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
                    // keeps the spec honest pre-HTTP (negatives stay runtime
                    // tests; see plan decision D4).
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

                    let resp: serde_json::Value = serde_json::from_str(
                        &res.text().await.expect("failed to read response body"),
                    )
                    .expect("response body is valid JSON");

                    // Sync the backend's sparse stored bvcv into the tracked
                    // state (merge-insert — mirrors the frontend; no auto-heal).
                    if resp["branch_viewed_child_variant"].is_object() {
                        let resp_bvcv: HashMap<String, i64> =
                            serde_json::from_value(resp["branch_viewed_child_variant"].clone())
                                .expect("bvcv in edit response");
                        let synced = sync_bvcv_to_labels(&resp_bvcv, &ctx);
                        for (key, variant) in synced {
                            self.branch_viewed_child_variant.insert(key, variant);
                        }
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

                    let resp: serde_json::Value = serde_json::from_str(
                        &res.text().await.expect("failed to read response body"),
                    )
                    .expect("response body is valid JSON");

                    // Sync the backend's sparse stored bvcv (merge-insert, no
                    // auto-heal — plan decision D1).
                    if resp["branch_viewed_child_variant"].is_object() {
                        let resp_bvcv: HashMap<String, i64> =
                            serde_json::from_value(resp["branch_viewed_child_variant"].clone())
                                .expect("bvcv in delete response");
                        let synced = sync_bvcv_to_labels(&resp_bvcv, &ctx);
                        for (key, variant) in synced {
                            self.branch_viewed_child_variant.insert(key, variant);
                        }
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

                    // Grow continues against the first conversation; the forked
                    // conversation is an assertion target (same as the runtime
                    // fork). Its bvcv is empty — a fresh linear clone.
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
        // of edit ops (`chat`/`branch`/edit/delete/delete_sibling_set/fork).
        // A fresh GET therefore reflects the last EDIT, not the last
        // navigation — matching a real user who leaves the page after
        // navigating without editing. Tests that need a node to be visible
        // must navigate (switch_sibling) and then edit, exactly as a frontend
        // user would; the final GET asserts on the persisted last-edit path,
        // not a forced navigation.

        // Copy the created structure tree onto the BranchCtx so the runtime
        // ops (fork/edit/delete/delete_sibling_set) can walk up from a target
        // to its ancestor chain and filter the tracked bvcv to the relevant
        // nodes.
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

    async fn fork(&mut self, forking_point_label: &str) -> ForkResult {
        let first_conv = self.first_conv_id();
        let bare = resolve_label(forking_point_label);
        let target_id = self.branches[&first_conv].require_id(&format!("${bare}"));

        // Build the bvcv payload from the tracked navigation state, filtered
        // to the forking point's ancestor chain and translated to UUIDs.
        let ctx = &self.branches[&first_conv];
        let variant_map = ancestors_bvcv_payload(
            &bare,
            &ctx.created_tree,
            &self.branch_viewed_child_variant,
            &ctx.label_to_id,
            false,
        );

        let body = json!({
            "forking_point_id": target_id,
            "branch_viewed_child_variant": variant_map,
        });
        let body_str = serde_json::to_string(&body).expect("serialize fork body");

        // Raw client (not post_json): the rejection path must be observable,
        // and post_json panics on non-2xx.
        let res = self
            .client
            .post(&format!("{}/conversations/{}/fork", self.base_url, first_conv))
            .header("content-type", "application/json")
            .body(body_str)
            .send()
            .await
            .expect("POST /fork failed");

        if !res.status().is_success() {
            let error_body = res
                .text()
                .await
                .expect("failed to read error response body");
            let error_msg: String = serde_json::from_str(&error_body)
                .map(|v: serde_json::Value| {
                    v["error"]
                        .as_str()
                        .map(String::from)
                        .unwrap_or_else(|| error_body.clone())
                })
                .unwrap_or_else(|_| error_body);
            return ForkResult {
                new_conversation_id: String::new(),
                selected_path_variants: Vec::new(),
                branch_viewed_child_variant: HashMap::new(),
                error: error_msg,
            };
        }

        let resp: serde_json::Value = serde_json::from_str(
            &res.text()
                .await
                .expect("failed to read success response body"),
        )
        .expect("response body is valid JSON");

        let new_conv_id = resp["id"]
            .as_str()
            .expect("fork response missing 'id'")
            .to_string();
        let selected_path_variants: Vec<(String, i64)> = resp["selected_path_variants"]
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
        let bvcv_map: HashMap<String, i64> =
            serde_json::from_value(resp["branch_viewed_child_variant"].clone())
                .expect("bvcv in fork response");

        // Register the new conversation (fresh empty BranchCtx — the clone has
        // no testkit labels) and track it for cleanup at Forest::drop.
        let new_ctx = BranchCtx::new(new_conv_id.clone());
        let tree = Tree::from_api(&self.client, &self.base_url, &new_conv_id, new_ctx.clone()).await;
        self.trees.insert(new_conv_id.clone(), tree);
        self.branches.insert(new_conv_id.clone(), new_ctx);
        self.name_to_id.insert(new_conv_id.clone(), new_conv_id.clone());
        self.push_cleanup(new_conv_id.clone());

        // The fork persists the sent bvcv onto the SOURCE conversation —
        // refetch it so forest.trees stays the latest GET.
        let source_ctx = self.branches[&first_conv].clone();
        let source_tree =
            Tree::from_api(&self.client, &self.base_url, &first_conv, source_ctx).await;
        self.trees.insert(first_conv.clone(), source_tree);

        ForkResult {
            new_conversation_id: new_conv_id,
            selected_path_variants,
            branch_viewed_child_variant: bvcv_map,
            error: String::new(),
        }
    }

    async fn edit(&mut self, label: &str, new_content: &str) -> EditResult {
        let first_conv = self.first_conv_id();
        let bare = resolve_label(label);
        let target_id = self.branches[&first_conv].require_id(&format!("${bare}"));

        // Build the bvcv payload from the tracked navigation state, filtered
        // to the target's ancestor chain and translated to UUIDs.
        let ctx = &self.branches[&first_conv];
        let variant_map = ancestors_bvcv_payload(
            &bare,
            &ctx.created_tree,
            &self.branch_viewed_child_variant,
            &ctx.label_to_id,
            false,
        );

        let body = json!({
            "content": new_content,
            "branch_viewed_child_variant": variant_map,
        });
        let body_str = serde_json::to_string(&body).expect("serialize edit body");

        // Raw client (not post_json): the rejection path must be observable,
        // and post_json panics on non-2xx.
        let res = self
            .client
            .put(&format!(
                "{}/conversations/{}/messages/{}",
                self.base_url, first_conv, target_id
            ))
            .header("content-type", "application/json")
            .body(body_str)
            .send()
            .await
            .expect("PUT /conversations/{id}/messages/{msg_id} failed");

        if !res.status().is_success() {
            let error_body = res
                .text()
                .await
                .expect("failed to read error response body");
            let error_msg: String = serde_json::from_str(&error_body)
                .map(|v: serde_json::Value| {
                    v["error"]
                        .as_str()
                        .map(String::from)
                        .unwrap_or_else(|| error_body.clone())
                })
                .unwrap_or_else(|_| error_body);
            return EditResult {
                branch_viewed_child_variant: HashMap::new(),
                error: error_msg,
            };
        }

        let resp: serde_json::Value = serde_json::from_str(
            &res.text()
                .await
                .expect("failed to read success response body"),
        )
        .expect("response body is valid JSON");

        // Sync backend's bvcv into local state using label keys.
        let result_bvcv: HashMap<String, i64> =
            serde_json::from_value(resp["branch_viewed_child_variant"].clone())
                .expect("bvcv in edit response");
        let synced = sync_bvcv_to_labels(&result_bvcv, &self.branches[&first_conv]);
        for (key, variant) in &synced {
            // Store label key directly (unified key space).
            self.branch_viewed_child_variant.insert(key.clone(), *variant);
        }

        let tree_ctx = self.branches[&first_conv].clone();
        let tree = Tree::from_api(&self.client, &self.base_url, &first_conv, tree_ctx).await;
        self.trees.insert(first_conv.clone(), tree);

        EditResult {
            branch_viewed_child_variant: result_bvcv,
            error: String::new(),
        }
    }

    async fn delete(&mut self, label: &str) -> DeleteResult {
        let first_conv = self.first_conv_id();
        let bare = resolve_label(label);
        let target_id = self.branches[&first_conv].require_id(&format!("${bare}"));

        // Build the bvcv payload from the tracked navigation state, filtered
        // to the target's ancestor chain PLUS the target itself (the backend's
        // repoint rule reads `payload[T]`), translated to UUIDs.
        let ctx = &self.branches[&first_conv];
        let variant_map = ancestors_bvcv_payload(
            &bare,
            &ctx.created_tree,
            &self.branch_viewed_child_variant,
            &ctx.label_to_id,
            true,
        );

        let body = json!({
            "branch_viewed_child_variant": variant_map,
        });
        let body_str = serde_json::to_string(&body).expect("serialize delete body");

        // Raw client (not post_json): the rejection path must be observable,
        // and post_json panics on non-2xx. The DELETE carries a JSON body —
        // axum's Json extractor reads it.
        let res = self
            .client
            .delete(&format!(
                "{}/conversations/{}/messages/{}",
                self.base_url, first_conv, target_id
            ))
            .header("content-type", "application/json")
            .body(body_str)
            .send()
            .await
            .expect("DELETE /conversations/{id}/messages/{msg_id} failed");

        if !res.status().is_success() {
            let error_body = res
                .text()
                .await
                .expect("failed to read error response body");
            let error_msg: String = serde_json::from_str(&error_body)
                .map(|v: serde_json::Value| {
                    v["error"]
                        .as_str()
                        .map(String::from)
                        .unwrap_or_else(|| error_body.clone())
                })
                .unwrap_or_else(|_| error_body);
            return DeleteResult {
                branch_viewed_child_variant: HashMap::new(),
                error: error_msg,
            };
        }

        let resp: serde_json::Value = serde_json::from_str(
            &res.text()
                .await
                .expect("failed to read success response body"),
        )
        .expect("response body is valid JSON");

        // Sync backend's bvcv into local state using label keys. The
        // deleted node's own entry is absent from the response (its row is
        // gone); the merge-insert keeps the tracked state authoritative.
        let result_bvcv: HashMap<String, i64> =
            serde_json::from_value(resp["branch_viewed_child_variant"].clone())
                .expect("bvcv in delete response");
        let synced = sync_bvcv_to_labels(&result_bvcv, &self.branches[&first_conv]);
        for (key, variant) in &synced {
            // Store label key directly (unified key space).
            self.branch_viewed_child_variant.insert(key.clone(), *variant);
        }

        let tree_ctx = self.branches[&first_conv].clone();
        let tree = Tree::from_api(&self.client, &self.base_url, &first_conv, tree_ctx).await;
        self.trees.insert(first_conv.clone(), tree);

        DeleteResult {
            branch_viewed_child_variant: result_bvcv,
            error: String::new(),
        }
    }

    async fn delete_sibling_set(&mut self, label: &str) -> DeleteResult {
        let first_conv = self.first_conv_id();
        let bare = resolve_label(label);
        let target_id = self.branches[&first_conv].require_id(&format!("${bare}"));

        // Identical payload to delete: tracked navigation state filtered to
        // the target's ancestor chain PLUS the target itself.
        let ctx = &self.branches[&first_conv];
        let variant_map = ancestors_bvcv_payload(
            &bare,
            &ctx.created_tree,
            &self.branch_viewed_child_variant,
            &ctx.label_to_id,
            true,
        );

        // The only difference from delete: the sibling-set modifier.
        let body = json!({
            "branch_viewed_child_variant": variant_map,
            "delete_sibling_set": true,
        });
        let body_str =
            serde_json::to_string(&body).expect("serialize delete_sibling_set body");

        // Raw client (not post_json): the rejection path must be observable,
        // and post_json panics on non-2xx. The DELETE carries a JSON body —
        // axum's Json extractor reads it.
        let res = self
            .client
            .delete(&format!(
                "{}/conversations/{}/messages/{}",
                self.base_url, first_conv, target_id
            ))
            .header("content-type", "application/json")
            .body(body_str)
            .send()
            .await
            .expect("DELETE /conversations/{id}/messages/{msg_id} (sibling-set) failed");

        if !res.status().is_success() {
            let error_body = res
                .text()
                .await
                .expect("failed to read error response body");
            let error_msg: String = serde_json::from_str(&error_body)
                .map(|v: serde_json::Value| {
                    v["error"]
                        .as_str()
                        .map(String::from)
                        .unwrap_or_else(|| error_body.clone())
                })
                .unwrap_or_else(|_| error_body);
            return DeleteResult {
                branch_viewed_child_variant: HashMap::new(),
                error: error_msg,
            };
        }

        let resp: serde_json::Value = serde_json::from_str(
            &res.text()
                .await
                .expect("failed to read success response body"),
        )
        .expect("response body is valid JSON");

        // Sync backend's bvcv into local state using label keys. Entries for
        // deleted nodes are absent from the response (their rows are gone);
        // the merge-insert keeps the tracked state authoritative.
        let result_bvcv: HashMap<String, i64> =
            serde_json::from_value(resp["branch_viewed_child_variant"].clone())
                .expect("bvcv in delete_sibling_set response");
        let synced = sync_bvcv_to_labels(&result_bvcv, &self.branches[&first_conv]);
        for (key, variant) in &synced {
            // Store label key directly (unified key space).
            self.branch_viewed_child_variant.insert(key.clone(), *variant);
        }

        let tree_ctx = self.branches[&first_conv].clone();
        let tree = Tree::from_api(&self.client, &self.base_url, &first_conv, tree_ctx).await;
        self.trees.insert(first_conv.clone(), tree);

        DeleteResult {
            branch_viewed_child_variant: result_bvcv,
            error: String::new(),
        }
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
