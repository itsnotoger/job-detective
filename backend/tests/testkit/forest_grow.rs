//! Forest bootstrap, tree growth, and navigation simulation.
//!
//! Contains the `ForestGrow` trait with methods for:
//! - `check_backend()` / `assert_clean()` — bootstrap
//! - `grow()` — walk tree spec, emit HTTP, record IDs
//! - `simulate_navigation()` — set `selected_path` for divergence testing
//! - `chat()` / `branch()` — send messages and branch operations

use serde_json::json;

use super::tree_spec::{resolve_label, BranchCtx, TreeSpec, TreeStep, TreeNode};
use super::tree_state::{BranchResult, ChatResult, Tree};
use super::TEST_CONVERSATION_ID;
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

    /// Simulate frontend navigation: set `selected_path` to point at
    /// the sibling group of the node identified by `label`.
    async fn simulate_navigation(self, label: &str) -> Self;

    /// Send a chat message to the first conversation, rooted at the node
    /// identified by `label`.
    async fn chat(&mut self, label: &str, message: &str) -> ChatResult;

    /// Branch off the node identified by `label` in the first conversation.
    async fn branch(self, label: &str) -> BranchResult;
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
        super::assert_test_conversation_absent(&pool).await;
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
                r#"INSERT INTO conversations (id, title, model_id, base_url, parent_id, selected_path, application_id)
                   VALUES (?, ?, 'test-model', 'http://localhost:1234', NULL, '[]', ?)"#,
                new_conv_id,
                spec.name,
                spec.application_id.as_deref(),
            )
            .execute(&pool)
            .await
            .expect("failed to create conversation");
            new_conv_id
        } else {
            // Use the fixed test conversation ID.
            let pool = super::get_db_pool().await;
            sqlx::query!(
                r#"INSERT INTO conversations (id, title, model_id, base_url, parent_id, selected_path, application_id)
                   VALUES (?, 'Test Chat', 'test-model', 'http://localhost:1234', NULL, '[]', NULL)"#,
                TEST_CONVERSATION_ID,
            )
            .execute(&pool)
            .await
            .expect("failed to create test conversation");
            TEST_CONVERSATION_ID.to_string()
        };

        self.push_cleanup(conv_id.clone());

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

                        let branch_body = json!({
                            "message_id": target_id,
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

                    let body = json!({
                        "conversation_id": conv_id.clone(),
                        "message": chat_ctx.message,
                        "model_id": "test-model",
                        "parent_id": parent_id,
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
            let full_path: Vec<String> = spec.nav_paths
                .iter()
                .rev()
                .find(|p| p.last() == Some(&leaf_clone))
                .cloned()
                .unwrap_or_else(|| vec!["root_user".to_string(), leaf_clone]);

            // Filter to only branch endpoints (nodes with variants).
            let mut filtered_path = Vec::new();
            for label in &full_path {
                if label == "root_user" || spec.branch_nodes.contains(label) {
                    filtered_path.push(label.clone());
                }
            }
            // Ensure the leaf is included even if it's not a branch node.
            if !filtered_path.iter().any(|l| l == &leaf) {
                filtered_path.push(leaf);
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
                }

                path_ids.push(target_id);
            }

            let path_json = serde_json::to_string(&path_ids).expect("serialize selected_path");
            sqlx::query!(
                "UPDATE conversations SET selected_path = ? WHERE id = ?",
                path_json,
                &conv_id,
            )
            .execute(&pool)
            .await
            .expect("update selected_path from spec active_path");
        }

        let tree_ctx = ctx.clone();
        let tree = Tree::from_api(&self.client, &self.base_url, &conv_id, tree_ctx).await;

        self.trees.insert(conv_id.clone(), tree);
        self.branches.insert(conv_id.clone(), ctx);
        self.name_to_id.insert(spec.name.clone(), conv_id.clone());

        self
    }

    async fn simulate_navigation(mut self, label: &str) -> Self {
        let first_conv = self.first_conv_id();
        let bare = resolve_label(label);
        let target_id = self.branches[&first_conv].require_id(&format!("${bare}"));
        let pool = super::get_db_pool().await;

        let mut path = Vec::new();
        let mut current: Option<String> = Some(target_id.clone());
        let mut visited = std::collections::HashSet::new();
        while let Some(id) = current {
            path.push(id.clone());
            if !visited.insert(id.clone()) {
                panic!("cycle detected while building selected_path");
            }
            let row = sqlx::query!(
                "SELECT parent_message_id, role FROM conversation_messages WHERE id = ?",
                id
            )
            .fetch_one(&pool)
            .await
            .unwrap_or_else(|_| panic!("message {} not found", id));
            current = row.parent_message_id;
        }
        path.reverse();

        let path_json = serde_json::to_string(&path).expect("serialize selected_path");
        sqlx::query!(
            "UPDATE conversations SET selected_path = ? WHERE id = ?",
            path_json,
            &first_conv,
        )
        .execute(&pool)
        .await
        .expect("update selected_path");

        // Re-fetch the tree so the cached selected_path reflects the new navigation.
        // Preserve the existing ctx so label→id mappings survive the round-trip.
        let ctx = self.branches.remove(&first_conv).unwrap_or_default();
        let tree = Tree::from_api(&self.client, &self.base_url, &first_conv, ctx).await;
        self.branches.insert(first_conv.clone(), tree.ctx.clone());
        self.trees.insert(first_conv, tree);
        self
    }

    async fn chat(&mut self, label: &str, message: &str) -> ChatResult {
        let first_conv = self.first_conv_id();
        let bare = resolve_label(label);
        let parent_id = self.branches[&first_conv].require_id(&format!("${bare}"));

        let body = json!({
            "conversation_id": first_conv,
            "message": message,
            "model_id": "test-model",
            "parent_id": parent_id,
        });

        let resp: serde_json::Value = super::http::post_json(
            &self.client,
            &format!("{}/", self.base_url),
            &body,
        ).await;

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

        let body = json!({ "message_id": target_id });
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
    pub(super) fn first_conv_id(&self) -> String {
        self.trees
            .keys()
            .next()
            .cloned()
            .expect("no conversations grown")
    }
}
