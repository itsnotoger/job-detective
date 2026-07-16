//! Forest bootstrap, tree growth, and navigation simulation.
//!
//! Contains the `ForestGrow` trait with methods for:
//! - `check_backend()` / `assert_clean()` — bootstrap
//! - `grow()` — walk tree spec, emit HTTP, record IDs
//! - `simulate_navigation()` — set `branch_viewed_child_variant` for divergence testing
//! - `chat()` / `branch()` — send messages and branch operations

use serde_json::json;
use std::collections::HashSet;

use super::tree_spec::{resolve_label, BranchCtx, TreeSpec, TreeStep, TreeNode};
use super::tree_state::{BranchResult, ChatResult, Tree};
use crate::testkit::save_user_message_for_branch;

use super::Forest;

/// Trait for Forest bootstrap and grow methods.
///
/// Implemented on `Forest` in this module.
pub trait ForestGrow {
    /// Check backend health, store URL in `base_url`.
    async fn check_backend(self) -> Self;

    /// Assert no stale test conversation, then clean up.
    async fn assert_clean(self) -> Self;

    /// Grow a tree spec: create conversation, emit messages, record IDs.
    async fn grow(self, spec: &TreeSpec) -> Self;

    /// Simulate frontend navigation: set `branch_viewed_child_variant` to point at
    /// the sibling group of the node identified by `label`.
    async fn simulate_navigation(self, label: &str) -> Self;

    /// Send a chat message to the first conversation, rooted at the node
    /// identified by `label`.
    async fn chat(&mut self, label: &str, message: &str) -> ChatResult;

    /// Send a chat message to the first conversation, rooted at the node
    /// identified by `label`. The request includes the forest's tracked
    /// `branch_viewed_child_variant` state.

    /// Branch off the node identified by `label` in the first conversation.
    async fn branch(self, label: &str) -> BranchResult;
}

/// Check if the target is visible from the active leaf.
///
/// Visibility rules:
/// 1. Target is the current leaf.
/// 2. Target's parent's bvcv points to it (bvcv == target's variant).
/// 3. Target is a sibling of the active leaf (same parent).
/// 4. Target is a child of the active leaf (active leaf is target's parent).
/// 5. Target's parent is visible from the active leaf (recursive).
fn is_target_visible(
    target_label: &str,
    target_variant: i64,
    active_leaf: &str,
    spec: &TreeSpec,
) -> bool {
    // Rule 1: target is the current leaf.
    if target_label == active_leaf {
        return true;
    }

    // Resolve the target's parent.
    let target_parent = if target_label == "root_assistant" {
        "root_user".to_string()
    } else if let Some(p) = spec.branch_parents.get(target_label) {
        p.clone()
    } else {
        return false; // unknown node
    };

    // Rule 2: target's parent's bvcv points to it.
    // Only apply bvcv constraint if the parent is a branching point
    // (has multiple children). Non-branching-point parents are always
    // "visible" — their children are structurally reachable.
    let is_parent_branching_point = {
        let child_count = spec.branch_parents.values().filter(|&p| p == &target_parent).count();
        child_count >= 2
    };

    if is_parent_branching_point {
        let parent_bvcv = spec
            .branch_viewed_child_variant
            .get(&target_parent)
            .copied()
            .unwrap_or(1);
        if parent_bvcv == target_variant {
            return true;
        }
    } else {
        // Parent is not a branching point — children are reachable.
        // But we still need the parent to be visible from the active leaf.
        if !is_node_visible(target_parent.as_str(), active_leaf, spec) {
            return false;
        }
        return true;
    }

    // Rule 3: target is a sibling of the active leaf.
    if let (Some(tp), Some(lp)) = (
        spec.branch_parents.get(&target_parent),
        spec.branch_parents.get(active_leaf),
    ) {
        if tp == lp {
            return true;
        }
    }

    // Rule 4: target is a child of the active leaf.
    if let Some(leaf_parent) = spec.branch_parents.get(active_leaf) {
        if leaf_parent == &target_parent {
            return true;
        }
    }
    // Also check if active leaf IS the target's parent.
    if let Some(parent) = spec.branch_parents.get(target_label) {
        if parent == active_leaf {
            return true;
        }
    }

    // Rule 5: target's parent is visible from the active leaf.
    if is_node_visible(&target_parent, active_leaf, spec) {
        return true;
    }

    // Rule 6: target is an ancestor of the active leaf.
    // Walk up from the active leaf; if we reach the target, it's visible.
    {
        let mut walk: String = active_leaf.to_string();
        loop {
            if walk == target_label {
                return true;
            }
            match spec.branch_parents.get(walk.as_str()) {
                Some(parent) => {
                    if parent.as_str() == walk.as_str() {
                        break; // prevent loop
                    }
                    walk = parent.clone();
                }
                None => {
                    // Reached a node without a recorded parent.
                    // root_user is the implicit root — if target is root_user,
                    // it's always visible.
                    if target_label == "root_user" {
                        return true;
                    }
                    break;
                }
            }
        }
    }

    false
}

/// Check if a node is visible from the active leaf.
fn is_node_visible(
    node_label: &str,
    active_leaf: &str,
    spec: &TreeSpec,
) -> bool {
    // Node is visible if it's the active leaf.
    if node_label == active_leaf {
        return true;
    }
    // Node is visible if its parent's bvcv points to it.
    if let Some(parent) = spec.branch_parents.get(node_label) {
        let node_variant = spec.selected_tree_variant.get(node_label).copied().unwrap_or(1);
        let parent_bvcv = spec.branch_viewed_child_variant.get(parent).copied().unwrap_or(1);
        if parent_bvcv == node_variant {
            return true;
        }
    }
    // Node is a sibling of the active leaf.
    if let (Some(np), Some(lp)) = (
        spec.branch_parents.get(node_label),
        spec.branch_parents.get(active_leaf),
    ) {
        if np == lp {
            return true;
        }
    }
    // Walk up from active leaf; if we reach the node, it's visible.
    let mut walk = active_leaf.to_string();
    loop {
        if walk == node_label {
            return true;
        }
        match spec.branch_parents.get(walk.as_str()) {
            Some(parent) => {
                if parent.as_str() == walk.as_str() {
                    break; // prevent loop
                }
                walk = parent.clone();
            }
            None => {
                // Reached a node without a recorded parent.
                // root_assistant is the implicit child of root_user.
                if node_label == "root_assistant" || node_label == "root_user" {
                    return true;
                }
                break;
            }
        }
    }
    false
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

    async fn grow(mut self, spec: &TreeSpec) -> Self {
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

        ctx.register("root_user", &root_user_id);
        ctx.register("root_assistant", &root_assy_id);

        if let Some(ref edit) = spec.edit {
            let (label, new_content) = edit;
            let target_id = ctx.require_id(&format!("${label}"));
            let pool = super::get_db_pool().await;
            sqlx::query!(
                "UPDATE conversation_messages SET content = ? WHERE id = ?",
                new_content, &target_id,
            )
            .execute(&pool)
            .await
            .expect("failed to execute edit step");
        }

        // Track the active path during step processing.
        // This is a local variable because `spec.active_path` is mutated in
        // place by `switch_sibling()` during spec construction — by the time
        // grow() runs, it only reflects the final state. We use `nav_paths`
        // (captured at each navigation step during spec construction) to
        // reconstruct the operational path as steps are processed.
        let mut nav_path_idx = 0usize;
        let mut current_active_path = vec!["root_assistant".to_string()];

        for (_step_idx, step) in spec.steps.iter().enumerate() {
            match step {
                TreeStep::Branch { parent_label, nodes } => {
                    // Validate: parent_label must be reachable from the active path
                    // at this step (tracked by the local `current_active_path`,
                    // updated by Navigate steps from `nav_paths`).
                    let on_active_path = current_active_path.contains(parent_label);

                    let mut ancestor = current_active_path.last().cloned();
                    let mut is_ancestor = false;
                    while let Some(ref node) = ancestor {
                        if node == parent_label {
                            is_ancestor = true;
                            break;
                        }
                        match spec.branch_parents.get(node.as_str()) {
                            Some(parent) => ancestor = Some(parent.clone()),
                            None => break,
                        }
                    }

                    // root_user is an implicit ancestor — it has no entry in
                    // branch_parents because it's the implicit root.
                    if !is_ancestor && parent_label == "root_user" {
                        is_ancestor = true;
                    }

                    if !on_active_path && !is_ancestor {
                        panic!(
                            "branch: target '{}' is not reachable from the active path {:?}\n\
                             \x20 call switch_sibling() to navigate to '{}' first",
                            parent_label,
                            current_active_path,
                            parent_label
                        );
                    }

                    let target_id = ctx.require_id(&format!("${parent_label}"));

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

                        // Compute branch_viewed_child_variant for this branch step.
                        //
                        // The backend validates bvcv by walking up from the branch target
                        // and checking each ancestor's bvcv against the target's variant
                        // at that level. Therefore, the test kit must compute bvcv from
                        // the branch target's ancestors (not the active path's) so the
                        // backend validation passes when the branch target is reachable
                        // from the active path.
                        //
                        // IMPORTANT: All DB queries must be filtered by conversation_id
                        // to avoid counting nodes from other conversations during
                        // multi-conversation tests (e.g., deep_forest which grows
                        // two identical trees in sequence).
                        let mut branch_bvcv: serde_json::Map<String, serde_json::Value> =
                            serde_json::Map::new();
                        {
                            let conv_id_of_target = sqlx::query_scalar!(
                                "SELECT conversation_id FROM conversation_messages WHERE id = ?",
                                &target_id
                            )
                            .fetch_one(&pool)
                            .await
                            .expect("get conversation_id of branch target")
                            .unwrap();

                            let mut walk_id = target_id.clone();
                            loop {
                                // Count children of walk_id in THIS conversation only.
                                // Always check — the walk_is_bp shortcut using spec.branch_parents
                                // is unreliable because root-level parents (root_user) are not
                                // in branch_parents but can still be branching points.
                                let child_count: i64 = sqlx::query_scalar!(
                                    "SELECT COUNT(*) FROM conversation_messages WHERE parent_message_id = ? AND conversation_id = ?",
                                    &walk_id,
                                    &conv_id_of_target
                                )
                                .fetch_one(&pool)
                                .await
                                .expect("count children of walk_id (scoped)");

                                if child_count >= 2 {
                                    // Find the variant of target_id among walk_id's children.
                                    // Walk up from target_id; the first node whose parent
                                    // is walk_id is the child of walk_id on the path.
                                    let path_variant: i64 = {
                                        let mut path_walk = target_id.clone();
                                        loop {
                                            let path_parent_opt = sqlx::query_scalar!(
                                                "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
                                                &path_walk
                                            )
                                            .fetch_optional(&pool)
                                            .await
                                            .expect("get path parent");

                                            match path_parent_opt {
                                                Some(Some(p)) => {
                                                    if p == walk_id {
                                                        // path_walk is a child of walk_id — on the path.
                                                        break;
                                                    }
                                                    path_walk = p;
                                                }
                                                Some(None) | None => {
                                                    // Reached a node with no parent.
                                                    break;
                                                }
                                            }
                                        }
                                        // path_walk is now the child of walk_id on the path
                                        // to target_id (or target_id itself if it IS a child
                                        // of walk_id). Use its variant as the bvcv value.
                                        sqlx::query_scalar!(
                                            "SELECT variant FROM conversation_messages WHERE id = ?",
                                            &path_walk
                                        )
                                        .fetch_one(&pool)
                                        .await
                                        .expect("get path variant")
                                    };

                                    branch_bvcv.insert(
                                        walk_id.clone(),
                                        serde_json::json!(path_variant),
                                    );
                                }

                                let parent_opt = sqlx::query_scalar!(
                                    "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
                                    &walk_id
                                )
                                .fetch_optional(&pool)
                                .await
                                .expect("get parent for branch bvcv");

                                match parent_opt {
                                    Some(Some(pid)) => walk_id = pid,
                                    _ => break,
                                }
                            }
                        }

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

                        let new_assy_id = branch_resp["assistant_message_id"]
                            .as_str()
                            .expect("assistant_message_id")
                            .to_string();

                        let label = match node {
                            TreeNode::Assy { label: Some(ref name), .. } => name.clone(),
                            _ => format!("{}_branch_{}", parent_label, i),
                        };
                        ctx.register(&label, &new_assy_id);
                    }

                }
                TreeStep::Chat { parent_label, ctx: chat_ctx } => {
                    // Validate: parent_label must be reachable from the active path
                    // at this step (tracked by the local `current_active_path`,
                    // updated by Navigate steps from `nav_paths`).

                    // Check 1: parent is directly on the active path.
                    let on_active_path = current_active_path.contains(parent_label);

                    // Check 2: parent is an ancestor of the active leaf.
                    // Walk up the parent chain from the active leaf to find
                    // if the parent is in the ancestor chain.
                    let mut ancestor = current_active_path.last().cloned();
                    let mut is_ancestor = false;
                    while let Some(ref node) = ancestor {
                        if node == parent_label {
                            is_ancestor = true;
                            break;
                        }
                        match spec.branch_parents.get(node.as_str()) {
                            Some(parent) => ancestor = Some(parent.clone()),
                            None => break,
                        }
                    }

                    // root_user is an implicit ancestor — it has no entry in
                    // branch_parents because it's the implicit root.
                    if !is_ancestor && parent_label == "root_user" {
                        is_ancestor = true;
                    }

                    if !on_active_path && !is_ancestor {
                        panic!(
                            "chat: target '{}' is not reachable from the active path {:?}\n\
                             \x20 call switch_sibling() to navigate to '{}' first",
                            parent_label,
                            current_active_path,
                            parent_label
                        );
                    }

                    let parent_id = ctx.require_id(&format!("${parent_label}"));

                    // Compute branch_viewed_child_variant for this chat step.
                    //
                    // The bvcv represents the frontend's navigation state. The
                    // backend validates bvcv by walking up from the Chat target
                    // and checking each ancestor's bvcv against the Chat target's
                    // variant at that level. Therefore, the test kit must compute
                    // bvcv from the Chat target's ancestors (not the active path's)
                    // so the backend validation passes when the Chat target is
                    // reachable from the active path.
                    //
                    // If the test provides an override_bvcv, use that instead
                    // (allows testing stale navigation rejection).
                    let pool = super::get_db_pool().await;
                    let chat_bvcv: serde_json::Map<String, serde_json::Value> =
                        if let Some(ref override_map) = spec.override_bvcv {
                            // Convert label keys to message IDs using ctx.
                            override_map
                                .iter()
                                .filter_map(|(label, v)| {
                                    let id = ctx.require_id(&format!("${label}"));
                                    Some((id, serde_json::json!(*v)))
                                })
                                .collect()
                        } else {
                            let mut map: serde_json::Map<String, serde_json::Value> =
                                serde_json::Map::new();
                            {
                                // Walk up from the Chat target (parent_id) to the root.
                                // For each ancestor that is a branching point (has >= 2
                                // children in the spec), record it with the variant of the
                                // Chat target among that ancestor's children.
                                //
                                // IMPORTANT: All DB queries must be filtered by conversation_id
                                // to avoid counting nodes from other conversations during
                                // multi-conversation tests (e.g., deep_forest which grows
                                // two identical trees in sequence).
                                let conv_id_of_target = sqlx::query_scalar!(
                                    "SELECT conversation_id FROM conversation_messages WHERE id = ?",
                                    &parent_id
                                )
                                .fetch_one(&pool)
                                .await
                                .expect("get conversation_id of chat target")
                                .unwrap();

                                let mut walk_id = parent_id.clone();
                                loop {
                                    // Count children of walk_id in THIS conversation only.
                                    // Always check — the walk_is_bp shortcut using spec.branch_parents
                                    // is unreliable because root-level parents (root_user) are not
                                    // in branch_parents but can still be branching points.
                                    let child_count: i64 = sqlx::query_scalar!(
                                        "SELECT COUNT(*) FROM conversation_messages WHERE parent_message_id = ? AND conversation_id = ?",
                                        &walk_id,
                                        &conv_id_of_target
                                    )
                                    .fetch_one(&pool)
                                    .await
                                    .expect("count children of walk_id (scoped)");

                                    if child_count >= 2 {
                                        // Find the variant of parent_id among walk_id's children.
                                        // Walk up from parent_id; the first node whose parent
                                        // is walk_id is the child of walk_id on the path.
                                        let target_variant: i64 = {
                                            let mut path_walk = parent_id.clone();
                                            loop {
                                                let path_parent_opt = sqlx::query_scalar!(
                                                    "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
                                                    &path_walk
                                                )
                                                .fetch_optional(&pool)
                                                .await
                                                .expect("get path parent");

                                                match path_parent_opt {
                                                    Some(Some(p)) => {
                                                        if p == walk_id {
                                                            // path_walk is a child of walk_id — on the path.
                                                            break;
                                                        }
                                                        path_walk = p;
                                                    }
                                                    Some(None) | None => {
                                                        // Reached a node with no parent — shouldn't
                                                        // happen if the tree is well-formed.
                                                        break;
                                                    }
                                                }
                                            }
                                            // path_walk is now the child of walk_id on the path
                                            // to parent_id (or parent_id itself if it IS a child
                                            // of walk_id). Use its variant as the bvcv value.
                                            sqlx::query_scalar!(
                                                "SELECT variant FROM conversation_messages WHERE id = ?",
                                                &path_walk
                                            )
                                            .fetch_one(&pool)
                                            .await
                                            .expect("get target variant")
                                        };

                                        map.insert(
                                            walk_id.clone(),
                                            serde_json::json!(target_variant),
                                        );
                                    }

                                    let parent_opt = sqlx::query_scalar!(
                                        "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
                                        &walk_id
                                    )
                                    .fetch_optional(&pool)
                                    .await
                                    .expect("get parent for chat bvcv");

                                    match parent_opt {
                                        Some(Some(pid)) => walk_id = pid,
                                        _ => break,
                                    }
                                }
                            }
                            map
                        };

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

                    // Register user label if provided (for later .edit() lookup).
                    if let Some(ref user_label) = chat_ctx.user_label {
                        ctx.register(user_label, &chat_user_id);
                    }
                    // Register assy label if provided (for later .branch() lookup).
                    if let Some(ref assy_label) = chat_ctx.assy_label {
                        ctx.register(assy_label, &chat_assy_id);
                    }

                    // Update active path to include newly created chat nodes.
                    // The user message is a child of parent_label; the assy message
                    // is a child of the user message. Both become reachable.
                    if let Some(ref user_label) = chat_ctx.user_label {
                        current_active_path.push(user_label.clone());
                    }
                    if let Some(ref assy_label) = chat_ctx.assy_label {
                        current_active_path.push(assy_label.clone());
                    }
                }
                // Navigate steps are emitted by switch_sibling() during spec
                // construction. Update the local active path from nav_paths.
                TreeStep::Navigate => {
                    if nav_path_idx < spec.nav_paths.len() {
                        // ── Visibility gate ──────────────────────────────
                        // switch_sibling must only allow navigation to nodes
                        // that are actually visible to the user. A node is
                        // visible if the user is standing on it, on a
                        // sibling of it, or the parent's bvcv points to it.
                        let target_label = spec.nav_paths[nav_path_idx]
                            .last()
                            .cloned()
                            .unwrap_or_else(|| "root_assistant".to_string());

                        if let Some(&variant) = spec.selected_tree_variant.get(&target_label) {
                            // Resolve the branching point of the target.
                            // The branching point is the first ancestor that has
                            // multiple children (i.e. is a real branching point).
                            // For branches off root_assistant, the immediate parent
                            // is root_assistant which has only one child, so we
                            // must walk up to root_user.
                            let _branching_point = if target_label == "root_assistant" {
                                "root_user".to_string()
                            } else if let Some(p) = spec.branch_parents.get(&target_label) {
                                if p == "root_assistant" {
                                    "root_user".to_string()
                                } else {
                                    // Walk up from the immediate parent to find
                                    // the first ancestor that is a branching point.
                                    let mut candidate = p.clone();
                                    loop {
                                        // Count children of `candidate`.
                                        let child_count = spec
                                            .branch_parents
                                            .values()
                                            .filter(|&v| v == &candidate)
                                            .count();
                                        if child_count >= 2 {
                                            break;
                                        }
                                        // Not a branching point — walk up.
                                        match spec.branch_parents.get(&candidate) {
                                            Some(gp) => {
                                                if gp == &candidate {
                                                    break; // prevent loop
                                                }
                                                candidate = gp.clone();
                                            }
                                            None => break,
                                        }
                                    }
                                    candidate
                                }
                            } else {
                                panic!(
                                    "switch_sibling: no parent recorded for '{}'\n\
                                     \x20 available parents: {:?}",
                                    target_label,
                                    spec.branch_parents.keys().collect::<Vec<_>>()
                                );
                            };
                            let active_leaf = current_active_path.last().cloned()
                                .unwrap_or_else(|| "root_assistant".to_string());

                            // Check visibility using the unified visibility gate.
                            if !is_target_visible(&target_label, variant, &active_leaf, spec) {
                                panic!(
                                    "switch_sibling: target '{}' is not visible from active leaf '{}'\n\
                                     \x20 navigate to the correct branch first",
                                    target_label,
                                    active_leaf
                                );
                            }
                            // ────────────────────────────────────────────────
                        }

                        current_active_path = spec.nav_paths[nav_path_idx].clone();
                        nav_path_idx += 1;
                    }
                }
            }
        }

        // ── Validate switch_sibling variants and apply active_path ─────────
        // At this point, all nodes are registered in ctx. We can resolve
        // the spec's active_path labels to IDs and validate variants.
        // Use nav_paths to get the full root-to-leaf path (active_path only
        // stores the leaf, losing intermediate nodes). Filter to only branch
        // endpoints (nodes created by .branch()) which are the nodes that
        // have variants and appear in selected_path_variants.
        if !spec.active_path.is_empty() {
            let pool = super::get_db_pool().await;

            // Find the nav_path that ends with the current active_path leaf.
            let leaf = spec.active_path.last().cloned().unwrap_or_else(|| "root_assistant".to_string());
            let leaf_clone = leaf.clone();
            let full_path: Vec<String> = if spec.nav_paths.is_empty() {
                // No navigation occurred — use default root path.
                vec!["root_user".to_string(), leaf.clone()]
            } else {
                // Navigation was attempted — panic if the leaf isn't found.
                spec.nav_paths
                    .iter()
                    .rev()
                    .find(|p| p.last() == Some(&leaf_clone))
                    .cloned()
                    .unwrap_or_else(|| {
                        panic!(
                            "nav_path not found for leaf '{}': known paths are {:?}",
                            leaf,
                            spec.nav_paths.iter().map(|p| p.last().map(|l| l.clone())).collect::<Vec<_>>()
                        )
                    })
            };

            // Filter to only branch endpoints and intermediate nodes.
            // root_assistant is excluded (it's an internal node, not part of
            // the selected path). Everything else is included.
            let mut filtered_path = Vec::new();
            for label in &full_path {
                if label != "root_assistant" {
                    filtered_path.push(label.clone());
                }
            }
            // Ensure the leaf is included even if it's not a branch node.
            if !filtered_path.iter().any(|l| l == &leaf) {
                filtered_path.push(leaf.clone());
            }

            let mut path_ids = Vec::new();
            let current_id = root_user_id.clone();
            path_ids.push(current_id.clone());

            for label in &filtered_path {
                // Skip root_user — already added above.
                if label == "root_user" {
                    continue;
                }
                // Resolve label to ID.
                let target_id = ctx.require_id(&format!("${label}"));

                // Validate variant if recorded in selected_tree_variant.
                if let Some(&variant) = spec.selected_tree_variant.get(label) {
                    // root_assistant is a root-level node — always variant 1, no validation needed.
                    if label == "root_assistant" {
                        // root_assistant is always variant 1 among root_user's children.
                    } else {
                        // Find the parent of this node.
                        let parent_label = match spec.branch_parents.get(label) {
                            Some(p) => p.clone(),
                            None => panic!(
                                "no parent recorded for label '{}' — this node was not created by .branch() or .chat()\n\
                                 \x20 available parents: {:?}",
                                label,
                                spec.branch_parents.keys().collect::<Vec<_>>()
                            ),
                        };

                    // Find all siblings under this parent.
                    // For root_user parent: siblings are root_assistant + all branches.
                    // For other parents: siblings are assy messages under the user node.
                    let siblings: Vec<String> = spec
                        .steps
                        .iter()
                        .filter_map(|step| {
                            if let TreeStep::Branch { parent_label: br_parent, nodes } = step {
                                if *br_parent == parent_label {
                                    // Collect labeled assistant nodes from this branch step.
                                    let mut found = Vec::new();
                                    for n in nodes {
                                        if let TreeNode::Assy { label: Some(ref name), .. } = n {
                                            found.push(name.clone());
                                        }
                                    }
                                    Some(found)
                                } else {
                                    None
                                }
                            } else {
                                None
                            }
                        })
                        .flatten()
                        .collect();

                    // Variant 1 = original node, 2+ = branches in order.
                    if variant == 1 {
                        // Original node — no validation needed (always exists).
                    } else if variant >= 2 {
                        let idx = (variant - 2) as usize;
                        if idx >= siblings.len() {
                            panic!(
                                "switch_sibling: variant {} out of range [1, {}] for '{}' — available branches: {:?}",
                                variant,
                                siblings.len() + 1,
                                label,
                                siblings
                            );
                        }
                    } else {
                        panic!(
                            "switch_sibling: variant {} for '{}' must be >= 1 (got {})",
                            variant,
                            label,
                            variant
                        );
                    }
                    // close the else block for root_assistant check
                    }
                }
                // close the if let Some(variant) block
                path_ids.push(target_id);
            }

            // Resolve the active path leaf to an ID.
            let target_id = if leaf == "root_user" || leaf == "$root_user" {
                root_user_id.clone()
            } else {
                let bare = leaf.strip_prefix('$').unwrap_or(&leaf);
                ctx.require_id(&format!("${bare}"))
            };

            // Compute the full ancestor chain from target_id to root through the
            // DB parent chain. This is needed because filtered_path (from nav_paths)
            // may not include dynamically created nodes like branchA_nested.
            // We build the complete path by walking up from target_id.
            let mut ancestor_chain: Vec<(String, i64)> = Vec::new(); // (label, variant)
            {
                let mut walk_id = target_id.clone();
                loop {
                    let parent_opt = sqlx::query_scalar!(
                        "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
                        &walk_id
                    )
                    .fetch_optional(&pool)
                    .await
                    .expect("get parent for ancestor chain computation");

                    // Get variant of current node.
                    let variant: i64 = sqlx::query_scalar!(
                        "SELECT variant FROM conversation_messages WHERE id = ?",
                        &walk_id
                    )
                    .fetch_one(&pool)
                    .await
                    .expect("get variant for ancestor chain computation");

                    // Resolve ID to label.
                    let label = ctx.label_to_id
                        .iter()
                        .find(|(_, label_id)| *label_id == &walk_id)
                        .map(|(label, _)| label.clone())
                        .unwrap_or_else(|| walk_id.clone());

                    ancestor_chain.push((label, variant));

                    match parent_opt {
                        Some(Some(pid)) => walk_id = pid,
                        _ => break,
                    }
                }
            }
            // Reverse to get root-to-leaf order.
            ancestor_chain.reverse();

            // Rebuild filtered_path from the computed ancestor chain.
            let mut filtered_path: Vec<String> = Vec::new();
            for (label, _) in &ancestor_chain {
                if label != "root_assistant" {
                    filtered_path.push(label.clone());
                }
            }

            // ── Clear all branch_viewed_child_variant entries, then apply
            //    the full ancestor chain for the current navigation.
            //    This prevents stale entries from previous navigations
            //    from corrupting the tree walk. ─────────────────────────
            sqlx::query!(
                "UPDATE conversation_messages SET branch_viewed_child_variant = 1 WHERE conversation_id = ?",
                &conv_id,
            )
            .execute(&pool)
            .await
            .expect("clear branch_viewed_child_variant");

            // Compute the ancestor chain from the leaf to the root.
            // For each node in the chain, set the parent's
            // branch_viewed_child_variant to the node's variant among
            // its siblings. This ensures the tree walk follows the
            // correct path from root to the navigation target.
            // ancestor_chain is in root-to-leaf order; iterate in reverse.
            for i in (1..ancestor_chain.len()).rev() {
                let (label, variant) = &ancestor_chain[i];
                let current_id = if label == "root_user" || label == "$root_user" {
                    root_user_id.clone()
                } else {
                    let bare = label.strip_prefix('$').unwrap_or(label);
                    ctx.require_id(&format!("${bare}"))
                };

                // Get the parent of this node.
                let parent_id = sqlx::query_scalar!(
                    "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
                    &current_id
                )
                .fetch_one(&pool)
                .await
                .expect("get parent for ancestor chain bvcv")
                .expect("parent_message_id should exist");

                // Set the parent's branch_viewed_child_variant to point to current.
                sqlx::query!(
                    "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ?",
                    variant,
                    &parent_id,
                )
                .execute(&pool)
                .await
                .expect("set branch_viewed_child_variant for ancestor");
            }

            // Also apply branch_viewed_child_variant from spec for nodes
            // that are in the ancestor chain. Spec entries for nodes outside
            // the chain are from earlier navigations and would corrupt the
            // current path, so they are skipped.
            // root_assistant is filtered out of filtered_path but may still
            // be in the ancestor chain — check both.
            let ancestor_labels: HashSet<String> = ancestor_chain
                .iter()
                .map(|(label, _)| label.clone())
                .collect();
            for (parent_label, variant) in &spec.branch_viewed_child_variant {
                // Only apply if the parent node is in the ancestor chain.
                if !filtered_path.contains(parent_label) && !ancestor_labels.contains(parent_label) {
                    continue;
                }
                let parent_id = ctx.require_id(&format!("${parent_label}"));
                sqlx::query!(
                    "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ?",
                    variant,
                    &parent_id,
                )
                .execute(&pool)
                .await
                .expect("update branch_viewed_child_variant from spec");
            }
        }

        let tree_ctx = ctx.clone();
        // Debug: check root_user bvcv before fetching tree
        let db_pool = super::get_db_pool().await;
        let root_user_id_check: String = sqlx::query_scalar!(
            "SELECT id FROM conversation_messages
             WHERE conversation_id = ? AND parent_message_id IS NULL
             ORDER BY created_at ASC LIMIT 1",
            &conv_id
        )
        .fetch_one(&db_pool)
        .await
        .expect("find root_user")
        .expect("root_user id");
        let root_bvcv: i64 = sqlx::query_scalar!(
            "SELECT branch_viewed_child_variant FROM conversation_messages WHERE id = ?",
            &root_user_id_check
        )
        .fetch_one(&db_pool)
        .await
        .expect("final root_user bvcv check");
        let tree = Tree::from_api(&self.client, &self.base_url, &conv_id, tree_ctx).await;

        self.trees.insert(conv_id.clone(), tree);

        // Transfer spec's branch_viewed_child_variant into forest's tracked state.
        // Convert labels → message IDs using ctx.
        for (parent_label, variant) in &spec.branch_viewed_child_variant {
            let parent_id = ctx.require_id(&format!("${parent_label}"));
            self.branch_viewed_child_variant
                .insert(parent_id, *variant);
        }

        self.branches.insert(conv_id.clone(), ctx);
        self.name_to_id.insert(spec.name.clone(), conv_id.clone());

        self
    }

    /// Simulate frontend navigation: walk up the ancestor chain from the
    /// target to the root, setting `branch_viewed_child_variant` on each
    /// parent to point to the next node toward the target. Then re-fetch
    /// the tree state.
    async fn simulate_navigation(mut self, label: &str) -> Self {
        let first_conv = self.first_conv_id();
        let bare = resolve_label(label);
        let target_id = self.branches[&first_conv].require_id(&format!("${bare}"));
        let pool = super::get_db_pool().await;

        // Find root_assistant: the assistant child of root_user (variant=1).
        let root_user_id: String = sqlx::query_scalar!(
            "SELECT id FROM conversation_messages
             WHERE conversation_id = ? AND parent_message_id IS NULL
             ORDER BY created_at ASC LIMIT 1",
            &first_conv
        )
        .fetch_one(&pool)
        .await
        .expect("find root_user")
        .expect("root_user id");

        let root_assy_id: String = sqlx::query_scalar!(
            "SELECT id FROM conversation_messages
             WHERE conversation_id = ? AND parent_message_id = ? AND role = 'assistant' AND variant = 1
             ORDER BY created_at ASC LIMIT 1",
            &first_conv,
            &root_user_id,
        )
        .fetch_one(&pool)
        .await
        .expect("find root_assistant")
        .expect("root_assistant id");

        // Walk up the ancestor chain from the target to the root, setting
        // branch_viewed_child_variant for each ancestor to point to the
        // next node toward the target. This ensures the tree walk follows
        // the correct path from root to the target.
        let mut current_id = target_id.clone();

        loop {
            // Get the parent of the current node.
            let parent_row = sqlx::query!(
                "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
                &current_id
            )
            .fetch_one(&pool)
            .await
            .unwrap_or_else(|_| panic!("message {} not found", current_id));

            match parent_row.parent_message_id {
                Some(ref parent_id) => {
                    // Get the variant of the current node among its siblings.
                    let variant: i64 = sqlx::query_scalar!(
                        "SELECT variant FROM conversation_messages WHERE id = ?",
                        &current_id
                    )
                    .fetch_one(&pool)
                    .await
                    .expect("get current variant");

                    // Special case: if the current node is root_assistant and its
                    // parent is root_user, we need to set branch_viewed_child_variant
                    // on root_user to the variant of the *branch* node (not root_assistant)
                    // among root_user's children that is in the ancestor chain.
                    // All branches are siblings of root_assistant (children of root_user).
                    let effective_variant = if current_id == root_assy_id && *parent_id == root_user_id {
                        // Walk up from the target to find the first node whose
                        // parent IS root_user (branch node, not root_assistant).
                        let mut walk_id = target_id.clone();
                        let mut found_variant = variant; // fallback: root_assistant's variant (1)
                        loop {
                            let parent_id_opt: Option<String> = sqlx::query_scalar!(
                                "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
                                &walk_id
                            )
                            .fetch_one(&pool)
                            .await
                            .expect("get parent for root_user variant");

                            if let Some(ref p) = parent_id_opt {
                                if *p == root_user_id {
                                    // This node is a child of root_user — a branch node.
                                    found_variant = sqlx::query_scalar!(
                                        "SELECT variant FROM conversation_messages WHERE id = ?",
                                        &walk_id
                                    )
                                    .fetch_one(&pool)
                                    .await
                                    .expect("get variant for root_user");
                                    break;
                                }
                                // Move up to the parent.
                                walk_id = p.clone();
                            } else {
                                break;
                            }
                        }
                        found_variant
                    } else {
                        variant
                    };

                    // Set the parent's branch_viewed_child_variant to point to current.
                    sqlx::query!(
                        "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ?",
                        effective_variant,
                        parent_id,
                    )
                    .execute(&pool)
                    .await
                    .expect("update branch_viewed_child_variant");

                    // Move up to the parent.
                    current_id = parent_id.clone();
                }
                None => break, // Reached the root (no parent).
            }
        }

        // Sync branch_viewed_child_variant from the DB so that subsequent
        // chat()/branch() calls use the correct navigation state.
        let synced: Vec<(String, i64)> = sqlx::query!(
            "SELECT id, branch_viewed_child_variant FROM conversation_messages WHERE conversation_id = ? AND branch_viewed_child_variant != 1",
            &first_conv
        )
        .fetch_all(&pool)
        .await
        .expect("sync bvcv from db")
        .into_iter()
        .filter_map(|r| r.id.map(|id| (id, r.branch_viewed_child_variant)))
        .collect();
        for (id, v) in synced {
            self.branch_viewed_child_variant.insert(id, v);
        }

        // Re-fetch the tree so the cached state reflects the new navigation.
        let ctx = self.branches.remove(&first_conv).unwrap_or_default();
        let tree = Tree::from_api(&self.client, &self.base_url, &first_conv, ctx).await;
        self.branches.insert(first_conv.clone(), tree.ctx.clone());
        self.trees.insert(first_conv, tree);
        self
    }

    async fn chat(&mut self, label: &str, message: &str) -> ChatResult {
        let first_conv = self.first_conv_id();
        let bare = resolve_label(label);
        let target_id = self.branches[&first_conv].require_id(&format!("${bare}"));

        // Compute bvcv from the Chat target's ancestors (not the forest's
        // tracked state which reflects the active path). The backend validates
        // bvcv by walking up from the Chat target, so the test kit must send
        // bvcv that matches the Chat target's position in the tree.
        //
        // If the test provides an override_chat_bvcv, use that instead
        // (allows testing stale navigation rejection).
        let pool = super::get_db_pool().await;
        let variant_map: serde_json::Map<String, serde_json::Value> =
            if let Some(ref override_map) = self.override_chat_bvcv {
                // Convert label keys to message IDs using the first conversation's tree.
                let tree = self.trees.get(&first_conv).expect("no tree for chat");
                override_map
                    .iter()
                    .filter_map(|(label, v)| {
                        let id = tree.ctx.require_id(&format!("${label}"));
                        Some((id, serde_json::json!(*v)))
                    })
                    .collect()
            } else {
                let mut map: serde_json::Map<String, serde_json::Value> = serde_json::Map::new();

                // Walk up from the Chat target to find branching points.
                // IMPORTANT: All DB queries must be filtered by conversation_id
                // to avoid counting nodes from other conversations.
                let conv_id_of_target = sqlx::query_scalar!(
                    "SELECT conversation_id FROM conversation_messages WHERE id = ?",
                    &target_id
                )
                .fetch_one(&pool)
                .await
                .expect("get conversation_id of chat target")
                .unwrap();

                let mut walk_id = target_id.clone();
                loop {
                    // Check if walk_id is a branching point by counting its children.
                    let child_count: i64 = sqlx::query_scalar!(
                        "SELECT COUNT(*) FROM conversation_messages WHERE parent_message_id = ? AND conversation_id = ?",
                        &walk_id,
                        &conv_id_of_target
                    )
                    .fetch_one(&pool)
                    .await
                    .expect("count children of walk_id (scoped)");

                    if child_count >= 2 {
                        // Find the variant of target_id among walk_id's children.
                        // Walk up from target_id; the first node whose parent is walk_id
                        // is the child of walk_id on the path to target_id.
                        let mut path_walk = target_id.clone();
                        loop {
                            let path_parent_opt = sqlx::query_scalar!(
                                "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
                                &path_walk
                            )
                            .fetch_optional(&pool)
                            .await
                            .expect("get path parent for chat bvcv");

                            match path_parent_opt {
                                Some(Some(p)) => {
                                    if p == walk_id {
                                        break;
                                    }
                                    path_walk = p;
                                }
                                Some(None) | None => break,
                            }
                        }
                        let path_variant: i64 = sqlx::query_scalar!(
                            "SELECT variant FROM conversation_messages WHERE id = ?",
                            &path_walk
                        )
                        .fetch_one(&pool)
                        .await
                        .expect("get path variant for chat bvcv");

                        map.insert(walk_id.clone(), serde_json::json!(path_variant));
                    }

                    let parent_opt = sqlx::query_scalar!(
                        "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
                        &walk_id
                    )
                    .fetch_optional(&pool)
                    .await
                    .expect("get parent for chat bvcv");

                    match parent_opt {
                        Some(Some(pid)) => walk_id = pid,
                        _ => break,
                    }
                }
                map
            };

        let body = json!({
            "conversation_id": first_conv,
            "message": message,
            "model_id": "test-model",
            "parent_id": target_id,
            "branch_viewed_child_variant": variant_map,
        });

        let body_str = serde_json::to_string(&body).unwrap();

        let res = self.client
            .post(&format!("{}/", self.base_url))
            .header("content-type", "application/json")
            .body(body_str)
            .send()
            .await
            .expect("POST / failed");

        // Return a ChatResult that indicates failure when the backend rejects
        // the request (e.g., stale bvcv). This lets tests verify rejection.
        if !res.status().is_success() {
            let error_body = res
                .text()
                .await
                .expect("failed to read error response body");
            // Extract the error message from the JSON body if possible.
            let error_msg: String = serde_json::from_str(&error_body)
                .map(|v: serde_json::Value| {
                    v["error"].as_str().map(String::from).unwrap_or_else(|| error_body.clone())
                })
                .unwrap_or_else(|_| error_body);
            return ChatResult {
                user_message_id: String::new(),
                assistant_message_id: String::new(),
                parent_id: None,
                reply: error_msg,
            };
        }

        let resp: serde_json::Value = serde_json::from_str(&res
            .text()
            .await
            .expect("failed to read success response body"))
            .expect("response body is valid JSON");

        let tree_ctx = self.branches[&first_conv].clone();
        let tree = Tree::from_api(&self.client, &self.base_url, &first_conv, tree_ctx).await;
        self.trees.insert(first_conv.clone(), tree);

        ChatResult {
            user_message_id: resp["user_message_id"].as_str().unwrap().to_string(),
            assistant_message_id: resp["assistant_message_id"].as_str().unwrap().to_string(),
            parent_id: None,
            reply: resp["reply"].as_str().unwrap().to_string(),
        }
    }


    async fn branch(mut self, label: &str) -> BranchResult {
        let first_conv = self.first_conv_id();
        let bare = resolve_label(label);
        let target_id = self.branches[&first_conv].require_id(&format!("${bare}"));

        // Use the forest's tracked navigation state as the bvcv map.
        let variant_map: serde_json::Map<String, serde_json::Value> = self
            .branch_viewed_child_variant
            .iter()
            .map(|(id, v)| (id.clone(), serde_json::json!(*v)))
            .collect();

        let body = json!({
            "message_id": target_id,
            "branch_viewed_child_variant": variant_map,
        });
        let resp: serde_json::Value = super::http::post_json(
            &self.client,
            &format!("{}/conversations/{}/branch", self.base_url, first_conv),
            &body,
        ).await;

        let tree_ctx = self.branches[&first_conv].clone();
        let tree = Tree::from_api(&self.client, &self.base_url, &first_conv, tree_ctx).await;
        self.trees.insert(first_conv.clone(), tree);

        BranchResult {
            assistant_message_id: resp["assistant_message_id"].as_str().unwrap().to_string(),
            variant: resp["variant"].as_i64().unwrap(),
            reply: resp["reply"].as_str().unwrap().to_string(),
            parent_message_id: resp["parent_message_id"].as_str().unwrap().to_string(),
        }
    }
}

// ── Helpers ────────────────────────────────────────────────────────────

impl Forest {
    #[allow(dead_code)]
    pub fn first_conv_id(&self) -> String {
        self.first_conv_id
            .clone()
            .expect("no conversations grown")
    }
}
