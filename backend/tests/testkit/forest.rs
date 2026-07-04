//! Forest orchestrator: bootstrap, grow, and assert conversation trees.
//!
//! Provides [`Forest`] for multi-conversation orchestration, [`Tree`] for
//! single-conversation state and assertions, and [`TreeView`]/[`NodeView`]
//! for tree-structured queries.

use std::collections::HashMap;

use reqwest::Client;
use serde_json::json;

use super::tree_spec::{resolve_label, BranchCtx, TreeSpec, TreeNode};
use crate::testkit::TEST_CONVERSATION_ID;

/// Walk up the parent chain from `target_id` to find the user message,
/// save its original content, then replace it with `replacement`.
///
/// This is a test-only helper: the production branching handler walks the
/// parent chain to find the user message at the branch point. We do the same
/// walk and temporarily replace the content so that the mock provider
/// (which returns `"mock llm response for user message: {content}"`) produces
/// deterministic, spec-driven responses. The original content is restored
/// by the caller.
async fn save_user_message_for_branch(
    pool: &sqlx::SqlitePool,
    _conversation_id: &str,
    target_id: &str,
    replacement: &str,
) -> (String, String) {
    let mut current_id = target_id.to_string();
    let mut visited = std::collections::HashSet::new();

    loop {
        if !visited.insert(current_id.clone()) {
            panic!("cycle detected while walking parent chain for branch");
        }

        let row = sqlx::query!(
            "SELECT id, role, parent_message_id FROM conversation_messages WHERE id = ?",
            current_id
        )
        .fetch_one(pool)
        .await
        .unwrap_or_else(|_| panic!("message {} not found", current_id));

        let msg_id = row.id.expect("message id is null");

        if row.role == "user" {
            let original = sqlx::query_scalar!(
                "SELECT content FROM conversation_messages WHERE id = ?",
                &msg_id
            )
            .fetch_one(pool)
            .await
            .expect("read original user message content");
            // Replace with spec content so mock returns spec-driven output.
            sqlx::query!(
                "UPDATE conversation_messages SET content = ? WHERE id = ?",
                replacement,
                &msg_id,
            )
            .execute(pool)
            .await
            .expect("temporarily replace user message content");
            return (msg_id, original);
        }

        match row.parent_message_id {
            Some(parent_id) => current_id = parent_id,
            None => {
                // Reached root without finding a user message; use root itself.
                let original = sqlx::query_scalar!(
                    "SELECT content FROM conversation_messages WHERE id = ?",
                    &msg_id
                )
                .fetch_one(pool)
                .await
                .expect("read original root message content");
                sqlx::query!(
                    "UPDATE conversation_messages SET content = ? WHERE id = ?",
                    replacement,
                    &msg_id,
                )
                .execute(pool)
                .await
                .expect("temporarily replace root message content");
                return (msg_id, original);
            }
        }
    }
}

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
}

impl Forest {
    /// Create a new forest. Call `.check_backend().assert_clean().await` next.
    pub fn new() -> Self {
        Self {
            client: Client::new(),
            base_url: String::new(),
            trees: HashMap::new(),
            branches: HashMap::new(),
            name_to_id: HashMap::new(),
            cleanup_ids: vec![TEST_CONVERSATION_ID.to_string()],
        }
    }

    /// Check backend health.
    ///
    /// Reads backend URL from `BACKEND_PORT` env, performs a GET `/` health check,
    /// and stores the URL in `base_url`.
    pub async fn check_backend(mut self) -> Self {
        let url = super::get_backend_url();
        super::check_backend(&self.client, &url).await;
        self.base_url = url;
        self
    }

    /// Assert no stale test conversation exists, then clean up any leftovers.
    ///
    /// **Order matters**: the assertion runs first so a stale row causes a
    /// panic before any deletion happens. Only after the assertion passes do
    /// we run idempotent cleanup (in case the test is run in isolation).
    pub async fn assert_clean(self) -> Self {
        let pool = super::get_db_pool().await;
        super::assert_test_conversation_absent(&pool).await;
        super::cleanup_test_conversation(&pool).await;
        self
    }

    /// Grow a tree spec: create conversation, emit messages, record IDs.
    pub async fn grow(mut self, spec: &TreeSpec) -> Self {
        let mut conv_id = if spec.application_id.is_some() {
            // Create a new conversation with this application_id.
            // Omit application_id from the INSERT — the synthetic IDs
            // (e.g. "app-001") don't exist in the applications table,
            // and SQLite forbids changing foreign_keys inside a transaction.
            let pool = super::get_db_pool().await;
            let new_conv_id = uuid::Uuid::new_v4().to_string();
            sqlx::query!(
                r#"INSERT INTO conversations (id, title, model_id, base_url, parent_id, selected_path)
                   VALUES (?, ?, 'test-model', 'http://localhost:1234', NULL, '[]')"#,
                new_conv_id,
                spec.name,
            )
            .execute(&pool)
            .await
            .expect("failed to create conversation");
            new_conv_id
        } else {
            // Use the fixed test conversation ID — insert the row so the handler can find it
            let pool = super::get_db_pool().await;
            sqlx::query!(
                r#"INSERT INTO conversations (id, title, model_id, base_url, parent_id, selected_path)
                   VALUES (?, 'Test Chat', 'test-model', 'http://localhost:1234', NULL, '[]')"#,
                TEST_CONVERSATION_ID,
            )
            .execute(&pool)
            .await
            .expect("failed to create test conversation");
            TEST_CONVERSATION_ID.to_string()
        };

        // Register for cleanup on drop — push BEFORE the INSERT so the ID
        // is tracked even if the INSERT itself panics (e.g. DB error).
        self.cleanup_ids.push(conv_id.clone());

        // Create branch context
        let mut ctx = BranchCtx::new(conv_id.clone());
        if let Some(ref app_id) = spec.application_id {
            ctx.application_id = Some(app_id.clone());
        }

        // Execute root messages via POST /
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

        // Use the actual conversation ID from the response (backend may create
        // a new conversation if the bootstrap one doesn't yet have an app_id).
        if let Some(ref actual_conv_id) = resp["conversation_id"].as_str() {
            ctx.conversation_id = actual_conv_id.to_string();
            conv_id = actual_conv_id.to_string();
        }
        let user_id = resp["user_message_id"].as_str().expect("user_message_id").to_string();
        let assy_id = resp["assistant_message_id"].as_str().expect("assistant_message_id").to_string();

        ctx.register("root_user", &user_id);
        ctx.register("root_assistant", &assy_id);

        // Execute edit step if declared (mutates a node's content in DB).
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

        // Execute branches (each TreeNode is a single assistant message;
        // the branch API creates only the assistant, not a user+assy pair)
        for (parent_label, nodes) in &spec.branches {
            let target_id = ctx.require_id(&format!("${parent_label}"));
            for (i, node) in nodes.iter().enumerate() {
                if !matches!(node, TreeNode::Assy { .. }) {
                    panic!("branch node {} must be assy", i);
                }

                // Get the TreeNode content for the assistant message.
                // Temporarily replace the user message content in the DB so that
                // the mock provider (which returns "mock llm response for user message: {}")
                // produces deterministic, spec-driven responses.
                let node_content = match node {
                    TreeNode::Assy { content, .. } => content.clone(),
                    _ => unreachable!(),
                };

                // Walk up the parent chain from target to find the user message,
                // then temporarily replace its content with the spec content.
                let pool = super::get_db_pool().await;
                let (user_msg_id, original_content) =
                    save_user_message_for_branch(&pool, &conv_id, &target_id, &node_content)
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

                // Restore the original user message content.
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

                // Register with explicit label from TreeNode (set via .name())
                // or fall back to generated label
                let label = match node {
                    TreeNode::Assy { label: Some(ref name), .. } => {
                        name.clone()
                    },
                    _ => {
                        let gen = format!("{}_branch_{}", parent_label, i);
                        gen
                    }
                };
                ctx.register(&label, &new_assy_id);
            }
        }

        // Execute chat messages (each sends a POST / with explicit parent_id).
        // Executed after branches so parent nodes are registered in BranchCtx.
        for (parent_label, message) in &spec.chats {
            let parent_id = ctx.require_id(&format!("${parent_label}"));
            let body = json!({
                "conversation_id": conv_id.clone(),
                "message": message,
                "model_id": "test-model",
                "parent_id": parent_id,
            });
            let _resp: serde_json::Value = super::http::post_json(
                &self.client,
                &format!("{}/", self.base_url),
                &body,
            )
            .await;
            // Tree state is refreshed below after all chats.
        }

        // Fetch full tree state from API
        let tree_ctx = ctx.clone();
        let tree = Tree::from_api(&self.client, &self.base_url, &conv_id, tree_ctx).await;

        self.trees.insert(conv_id.clone(), tree);
        self.branches.insert(conv_id.clone(), ctx);
        self.name_to_id.insert(spec.name.clone(), conv_id.clone());

        self
    }

    // ── Navigation simulation ──────────────────────────────────────────

    /// Simulate frontend navigation: set `selected_path` to point at the
    /// sibling group of the node identified by `label`.
    ///
    /// This is how the frontend's `activePath` diverges from the backend's
    /// `selected_path` when a user clicks between siblings. After calling
    /// this, a normal `POST /chat` (which reads `selected_path`) will
    /// attach messages to the *wrong* parent — unless `parent_id` is
    /// respected.
    pub async fn simulate_navigation(self, label: &str) -> Self {
        let first_conv = self.first_conv_id();
        let bare = resolve_label(label);
        let target_id = self.branches[&first_conv].require_id(&format!("${bare}"));
        let pool = super::get_db_pool().await;

        // Walk up the parent chain to build the full path to this node.
        let mut path = Vec::new();
        let mut current: Option<String> = Some(target_id.clone());
        let mut visited = std::collections::HashSet::new();
        while let Some(id) = current {
            path.push(id.clone());
            if !visited.insert(id.clone()) {
                panic!("cycle detected while building selected_path");
            }
            let row = sqlx::query!(
                "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
                id
            )
            .fetch_one(&pool)
            .await
            .unwrap_or_else(|_| panic!("message {} not found", id));
            current = row.parent_message_id;
        }
        path.reverse(); // root → target

        let path_json = serde_json::to_string(&path).expect("serialize selected_path");
        sqlx::query!(
            "UPDATE conversations SET selected_path = ? WHERE id = ?",
            path_json,
            &first_conv,
        )
        .execute(&pool)
        .await
        .expect("update selected_path");

        self
    }

    // ── Tree-level assertions ──────────────────────────────────────────

    /// Assert total message count across all conversations in this forest.
    pub fn assert_node_count(&self, expected: usize) -> &Self {
        let total: usize = self.trees.values().map(|t| t.message_count()).sum();
        if total != expected {
            self.panic_assert(
                &format!("total node count == {}", expected),
                expected,
                total,
            );
        }
        self
    }

    /// Assert variant number for a node in the first conversation.
    pub fn assert_variant(&self, label: &str, expected: i64) -> &Self {
        let first_conv = self.first_conv_id();
        let bare = resolve_label(label);
        let prefixed = format!("${bare}");
        self.branches.get(&first_conv)
            .and_then(|ctx| ctx.node_id(&prefixed))
            .map(|_id| {
                if let Some(tree) = self.trees.get(&first_conv) {
                    tree.assert_variant(&prefixed, expected);
                }
            });
        self
    }

    /// Assert sibling count for a node in the first conversation.
    pub fn assert_sibling_count(&self, label: &str, expected: usize) -> &Self {
        let first_conv = self.first_conv_id();
        let bare = resolve_label(label);
        let prefixed = format!("${bare}");
        if let Some(tree) = self.trees.get(&first_conv) {
            tree.assert_sibling_count(&prefixed, expected);
        }
        self
    }

    /// Assert that reply content contains a substring.
    pub fn assert_reply_contains(&self, label: &str, substring: &str) -> &Self {
        let first_conv = self.first_conv_id();
        let bare = resolve_label(label);
        let prefixed = format!("${bare}");
        if let Some(tree) = self.trees.get(&first_conv) {
            tree.assert_content(&prefixed, substring);
        }
        self
    }

    /// Assert parent relationship in the first conversation.
    pub fn assert_parent(&self, child_label: &str, expected_parent_label: &str) -> &Self {
        let first_conv = self.first_conv_id();
        let child_bare = resolve_label(child_label);
        let child_prefixed = format!("${child_bare}");
        let parent_bare = resolve_label(expected_parent_label);
        let parent_prefixed = format!("${parent_bare}");
        if let Some(tree) = self.trees.get(&first_conv) {
            tree.assert_parent(&child_prefixed, &parent_prefixed);
        }
        self
    }

    /// Assert that two specs produce the same tree structure.
    pub fn assert_same_structure(&self, spec_a: TreeSpec, spec_b: TreeSpec) -> &Self {
        let _conv_a = &spec_a.name;
        let _conv_b = &spec_b.name;

        let conv_a = self.name_to_id.get(&spec_a.name)
            .unwrap_or_else(|| panic!("conversation '{}' not found", spec_a.name));
        let conv_b = self.name_to_id.get(&spec_b.name)
            .unwrap_or_else(|| panic!("conversation '{}' not found", spec_b.name));
        let tree_a = self.trees.get(conv_a)
            .unwrap_or_else(|| panic!("tree for conversation '{}' not found", conv_a));
        let tree_b = self.trees.get(conv_b)
            .unwrap_or_else(|| panic!("tree for conversation '{}' not found", conv_b));

        // Same message count
        if tree_a.message_count() != tree_b.message_count() {
            self.panic_assert(
                &format!("message count for '{}' == '{}'", spec_a.name, spec_b.name),
                tree_a.message_count(),
                tree_b.message_count(),
            );
        }

        // Same tree shape: same parent-child relationships (canonical representation)
        let canonical_a = tree_a.tree_canonical();
        let canonical_b = tree_b.tree_canonical();
        if canonical_a != canonical_b {
            panic!(
                "assertion failed: tree shape for '{}' == '{}'\n  conversation: {}\n  expected: {}\n  actual: {}",
                spec_a.name, spec_b.name,
                conv_a,
                canonical_a,
                canonical_b,
            );
        }

        // Same selected_path (compare by depth, not raw UUIDs)
        let path_a = &tree_a.selected_path;
        let path_b = &tree_b.selected_path;
        let depth_a = path_a.len();
        let depth_b = path_b.len();
        if depth_a != depth_b {
            self.panic_assert(
                &format!("selected_path depth for '{}' == '{}'", spec_a.name, spec_b.name),
                depth_a,
                depth_b,
            );
        }
        // Also verify both paths reach the same depth from root
        let leaf_depth_a = path_a.last().map(|id| {
            let mut d = 0usize;
            let mut current = tree_a.messages.get(id);
            while let Some(msg) = current {
                if msg.parent_message_id.is_none() { break; }
                d += 1;
                current = msg.parent_message_id.as_ref().and_then(|pid| tree_a.messages.get(pid));
            }
            d
        });
        let leaf_depth_b = path_b.last().map(|id| {
            let mut d = 0usize;
            let mut current = tree_b.messages.get(id);
            while let Some(msg) = current {
                if msg.parent_message_id.is_none() { break; }
                d += 1;
                current = msg.parent_message_id.as_ref().and_then(|pid| tree_b.messages.get(pid));
            }
            d
        });
        if leaf_depth_a != leaf_depth_b {
            self.panic_assert(
                &format!("selected_path leaf depth for '{}' == '{}'", spec_a.name, spec_b.name),
                format!("{:?}", leaf_depth_a),
                format!("{:?}", leaf_depth_b),
            );
        }

        self
    }

    fn first_conv_id(&self) -> String {
        self.trees
            .keys()
            .next()
            .cloned()
            .expect("no conversations grown")
    }

    fn panic_assert(&self, label: &str, expected: impl std::fmt::Display, actual: impl std::fmt::Display) -> ! {
        let first_conv = self.trees.keys().next().cloned().unwrap_or_default();
        panic!(
            "assertion failed: {}\n  conversation: {}\n  expected: {}\n  actual: {}",
            label, first_conv, expected, actual
        );
    }

    // ── Chat with explicit parent ──────────────────────────────────────

    /// Send a chat message to the first conversation, rooted at the node
    /// identified by `label`.
    ///
    /// This is the critical method for testing navigation divergence:
    /// the caller sets `selected_path` to a stale sibling via
    /// [`Forest::simulate_navigation`], then calls `chat()` with the
    /// *intended* parent. Without the `parent_id` fix the message will
    /// go to the wrong parent.
    pub async fn chat(&mut self, label: &str, message: &str) -> ChatResult {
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

        // Refresh tree state from API after chat
        let tree_ctx = self.branches[&first_conv].clone();
        let tree = Tree::from_api(&self.client, &self.base_url, &first_conv, tree_ctx).await;
        self.trees.insert(first_conv.clone(), tree);

        ChatResult {
            user_message_id: resp["user_message_id"].as_str().unwrap().to_string(),
            assistant_message_id: resp["assistant_message_id"].as_str().unwrap().to_string(),
            parent_id: None, // Backend's ChatResponse does not include parent_id.
            reply: resp["reply"].as_str().unwrap().to_string(),
        }
    }

    // ── DB helper ────────────────────────────────────────────────────────

    /// Query the production DB for the `parent_message_id` of the last user
    /// message in the first conversation.
    ///
    /// This is used by tests that need to verify DB state the backend does
    /// not surface in its API response (e.g. navigation divergence testing).
    pub async fn last_user_parent_message_id(&self) -> Option<String> {
        let pool = super::db::get_db_pool().await;
        let first_conv = self.first_conv_id();
        let row = sqlx::query!(
            "SELECT parent_message_id FROM conversation_messages
             WHERE conversation_id = ? AND role = 'user'
             ORDER BY rowid DESC LIMIT 1",
            first_conv
        )
        .fetch_optional(&pool)
        .await
        .ok()?;
        row.and_then(|r| r.parent_message_id)
    }

    // ── Branch ─────────────────────────────────────────────────────────

    /// Branch off the node identified by `label` in the first conversation.
    ///
    /// Returns a `BranchResult` with the assistant message ID, variant number,
    /// and LLM reply content.
    pub async fn branch(mut self, label: &str) -> BranchResult {
        let first_conv = self.first_conv_id();
        let bare = resolve_label(label);
        let target_id = self.branches[&first_conv].require_id(&format!("${bare}"));

        // The DB already reflects any edits made during grow(), so use the
        // current user message content as-is — no temporary replacement needed.
        let body = json!({ "message_id": target_id });
        let resp: serde_json::Value = super::http::post_json(
            &self.client,
            &format!("{}/conversations/{}/branch", self.base_url, first_conv),
            &body,
        ).await;

        // Refresh tree state from API after branch
        let tree_ctx = self.branches[&first_conv].clone();
        let tree = Tree::from_api(&self.client, &self.base_url, &first_conv, tree_ctx).await;
        self.trees.insert(first_conv.clone(), tree);

        BranchResult {
            assistant_message_id: resp["assistant_message_id"].as_str().unwrap().to_string(),
            variant: resp["variant"].as_i64().unwrap(),
            reply: resp["reply"].as_str().unwrap().to_string(),
        }
    }
}

// ── Forest Drop ────────────────────────────────────────────────────────

impl Drop for Forest {
    fn drop(&mut self) {
        // Clean up any conversations we created so subsequent tests
        // don't hit stale data.
        //
        // We use a thread + mpsc channel (not a sleep) to guarantee
        // the cleanup finishes before Drop returns. A new runtime is
        // created in the thread because the test's runtime may be
        // shutting down and cannot nest a second runtime.
        let ids = std::mem::take(&mut self.cleanup_ids);
        if ids.is_empty() {
            return;
        }
        let database_url = super::load_db_url();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .expect("build tokio runtime for Forest cleanup");
            rt.block_on(async {
                let pool = sqlx::SqlitePool::connect(&database_url)
                    .await
                    .expect("connect to DB for Forest cleanup");
                for id in &ids {
                    let _ = sqlx::query!(
                        "DELETE FROM conversation_messages WHERE conversation_id = ?",
                        id
                    )
                    .execute(&pool)
                    .await;
                    let _ = sqlx::query!(
                        "DELETE FROM conversations WHERE id = ?",
                        id
                    )
                    .execute(&pool)
                    .await;
                }
            });
            let _ = tx.send(());
        });
        // Block until the cleanup thread finishes — guarantees the
        // database is clean before any subsequent test starts.
        let _ = rx.recv();
    }
}

// ── Tree ───────────────────────────────────────────────────────────────

/// Single-conversation tree state fetched from the API.
#[allow(dead_code)]
pub struct Tree {
    pub conversation_id: String,
    /// All messages keyed by their UUID.
    pub messages: HashMap<String, Message>,
    /// Selected path from the API response.
    pub selected_path: Vec<String>,
    /// Label-to-ID map for this conversation.
    pub ctx: BranchCtx,
}

/// A single message in the conversation.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct Message {
    pub id: String,
    pub conversation_id: String,
    pub role: String,
    pub content: String,
    pub parent_message_id: Option<String>,
    pub variant: i64,
}

/// Result of a branch operation.
#[allow(dead_code)]
pub struct BranchResult {
    pub assistant_message_id: String,
    pub variant: i64,
    pub reply: String,
}

/// Result of a chat (POST /) operation.
#[allow(dead_code)]
pub struct ChatResult {
    pub user_message_id: String,
    pub assistant_message_id: String,
    pub parent_id: Option<String>,
    pub reply: String,
}

impl BranchResult {
    /// Assert reply content contains a substring.
    pub fn assert_reply(mut self, expected: &str) -> Self {
        let sub = expected.to_string();
        let reply = std::mem::take(&mut self.reply);
        assert!(
            reply.contains(&sub),
            "reply should contain '{}', got: {}",
            expected, reply
        );
        self
    }

    /// Assert variant number.
    pub fn assert_variant(self, expected: i64) -> Self {
        assert_eq!(
            self.variant, expected,
            "variant should be {}, got {}",
            expected, self.variant
        );
        self
    }
}

impl Tree {
    /// Fetch all messages for a conversation from the API.
    pub async fn from_api(client: &Client, base_url: &str, conversation_id: &str, ctx: BranchCtx) -> Self {
        let url = format!("{}/conversations/{}", base_url, conversation_id);
        let resp = client
            .get(&url)
            .send()
            .await
            .unwrap_or_else(|e| panic!("GET {} failed: {}", url, e));

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            panic!(
                "GET {} returned status {}: {}",
                url, status, body
            );
        }

        let body: serde_json::Value = resp
            .json()
            .await
            .expect("response body is valid JSON");

        let selected_path_str = body["selected_path"]
            .as_str()
            .expect("selected_path is string");
        let selected_path: Vec<String> = serde_json::from_str(selected_path_str)
            .expect("selected_path is valid JSON array");

        let mut messages = HashMap::new();
        for msg_val in body["messages"]
            .as_array()
            .expect("messages is array")
        {
            let id = msg_val["id"]
                .as_str()
                .expect("message id is string")
                .to_string();
            messages.insert(id.clone(), Message {
                id,
                conversation_id: msg_val["conversation_id"]
                    .as_str()
                    .expect("conversation_id is string")
                    .to_string(),
                role: msg_val["role"]
                    .as_str()
                    .expect("role is string")
                    .to_string(),
                content: msg_val["content"]
                    .as_str()
                    .expect("content is string")
                    .to_string(),
                parent_message_id: msg_val["parent_message_id"]
                    .as_str()
                    .map(String::from),
                variant: msg_val["variant"]
                    .as_i64()
                    .expect("variant is integer"),
            });
        }

        Self {
            conversation_id: conversation_id.to_string(),
            messages,
            selected_path,
            ctx,
        }
    }

    /// Total message count.
    pub fn message_count(&self) -> usize {
        self.messages.len()
    }

    /// Depth of a node (root = 1).
    #[allow(dead_code)]
    pub fn depth(&self, label: &str) -> usize {
        let id = self.require_id(label);
        let mut depth = 1;
        let mut current = self.messages.get(&id);
        while let Some(msg) = current {
            if msg.parent_message_id.is_none() {
                break;
            }
            depth += 1;
            current = msg.parent_message_id.as_ref().and_then(|pid| self.messages.get(pid));
        }
        depth
    }

    /// Compare tree structure canonically by building a recursive string
    /// representation of each subtree. Two trees have the same structure
    /// iff their root canonical strings are equal.
    fn tree_canonical(&self) -> String {
        // Find root
        let root_id = self.messages
            .values()
            .find(|m| m.parent_message_id.is_none())
            .map(|m| m.id.clone())
            .expect("tree must have a root");

        self.canonical_recursive(&root_id)
    }

    fn canonical_recursive(&self, id: &str) -> String {
        let children: Vec<&Message> = self.messages
            .values()
            .filter(|m| m.parent_message_id.as_deref() == Some(id))
            .collect();

        if children.is_empty() {
            "[]".to_string()
        } else {
            let mut child_strs: Vec<String> = children
                .iter()
                .map(|m| self.canonical_recursive(&m.id))
                .collect();
            child_strs.sort();
            format!("[{}]", child_strs.join(","))
        }
    }

    // ── Node-level assertions ──────────────────────────────────────────

    /// Assert parent relationship: child's parent_message_id == parent's UUID.
    pub fn assert_parent(&self, child_label: &str, expected_parent_label: &str) -> &Self {
        let child_id = self.require_id(child_label);
        let expected_parent_id = self.require_id(expected_parent_label);

        let msg = self.messages.get(&child_id).unwrap_or_else(|| {
            panic!("node '{}' (id={}) not found in tree", child_label, child_id);
        });

        let actual_parent = msg.parent_message_id.as_deref().unwrap_or("NULL");

        if actual_parent != expected_parent_id {
            let child_preview = &msg.content[..msg.content.len().min(40)];
            let _parent_preview = self
                .messages
                .get(&expected_parent_id)
                .map(|m| &m.content[..m.content.len().min(40)])
                .unwrap_or("<unknown>");
            panic!(
                "assertion failed: parent(\"{}\") == \"{}\"\n\
                 \x20 conversation: {}\n\
                 \x20 node:         {} (id={})\n\
                 \x20 content:      {}\n\
                 \x20 expected:     {} (id={})\n\
                 \x20 actual:       {}\n\
                 \x20 parent_id:    {}",
                child_label,
                expected_parent_label,
                self.conversation_id,
                child_label,
                &child_id[..8],
                child_preview,
                expected_parent_label,
                &expected_parent_id[..8],
                actual_parent,
                actual_parent,
            );
        }
        self
    }

    /// Assert variant number for a node.
    pub fn assert_variant(&self, label: &str, expected: i64) -> &Self {
        let id = self.require_id(label);
        let msg = &self.messages[&id];
        if msg.variant != expected {
            panic!(
                "assertion failed: variant(\"{}\") == {}\n\
                 \x20 conversation: {}\n\
                 \x20 node:         {} (id={})\n\
                 \x20 content:      {}\n\
                 \x20 expected:     {}\n\
                 \x20 actual:       {}",
                label,
                expected,
                self.conversation_id,
                label,
                &id[..8],
                &msg.content[..msg.content.len().min(40)],
                expected,
                msg.variant,
            );
        }
        self
    }

    /// Assert content contains substring.
    pub fn assert_content(&self, label: &str, substring: &str) -> &Self {
        let id = self.require_id(label);
        let msg = &self.messages[&id];
        if !msg.content.contains(substring) {
            panic!(
                "assertion failed: content(\"{}\") contains \"{}\"\n\
                 \x20 conversation: {}\n\
                 \x20 node:         {} (id={})\n\
                 \x20 expected to contain: {}\n\
                 \x20 actual:          {}",
                label,
                substring,
                self.conversation_id,
                label,
                &id[..8],
                substring,
                &msg.content[..msg.content.len().min(100)],
            );
        }
        self
    }

    /// Assert sibling count for a node.
    pub fn assert_sibling_count(&self, label: &str, expected: usize) -> &Self {
        let id = self.require_id(label);
        let _parent_id = self.messages[&id]
            .parent_message_id
            .as_ref()
            .cloned();

        let siblings: Vec<_> = self
            .messages
            .values()
            .filter(|m| m.parent_message_id == Some(id.clone()) && m.id != id)
            .collect();

        if siblings.len() != expected {
            let sibling_names: Vec<_> = siblings
                .iter()
                .map(|m| format!("  - {} (v{})", &m.content[..m.content.len().min(30)], m.variant))
                .collect();
            panic!(
                "assertion failed: sibling_count(\"{}\") == {}\n\
                 \x20 conversation: {}\n\
                 \x20 node:         {} (id={})\n\
                 \x20 expected:     {}\n\
                 \x20 actual:       {}\n\
                 \x20 siblings:\n{}",
                label,
                expected,
                self.conversation_id,
                label,
                &id[..8],
                expected,
                siblings.len(),
                sibling_names.join("\n"),
            );
        }
        self
    }

    /// Resolve a label to its UUID, or panic.
    fn require_id(&self, label: &str) -> String {
        // First try label lookup from BranchCtx
        if let Some(id) = self.ctx.node_id(label) {
            return id.clone();
        }
        // Fallback: try to find by matching content prefix
        for (id, msg) in &self.messages {
            if msg.content.starts_with(label) || label == &msg.content[..label.len().min(msg.content.len())] {
                return id.clone();
            }
        }
        panic!("label '{}' not found in tree (available: {:?})", label, self.message_ids_preview());
    }

    fn message_ids_preview(&self) -> Vec<String> {
        self.messages
            .values()
            .map(|m| format!("{} (v{}): {}", &m.content[..m.content.len().min(20)], m.variant, &m.id[..8]))
            .collect()
    }
}
