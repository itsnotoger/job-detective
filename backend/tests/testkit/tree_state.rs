//! Tree state types: Tree, Message, BranchResult, ChatResult.
//!
//! Provides [`Tree`] for single-conversation state and assertions,
//! [`Message`] for individual messages, and result types for branch/chat
//! operations.

use std::collections::HashMap;

use reqwest::Client;

use super::tree_spec::BranchCtx;

// ── Tree ───────────────────────────────────────────────────────────────

/// Single-conversation tree state fetched from the API.
#[allow(dead_code)]
pub struct Tree {
    pub conversation_id: String,
    /// All messages keyed by their UUID.
    pub messages: HashMap<String, Message>,
    /// Selected path as [id, variant] pairs from the API.
    pub selected_path_variants: Vec<(String, i64)>,
    /// Sparse persisted bvcv map (UUID → variant), exactly as returned by
    /// the GET — non-defaults only.
    pub branch_viewed_child_variant: HashMap<String, i64>,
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
    pub parent_message_id: String,
    pub branch_viewed_child_variant: std::collections::HashMap<String, i64>,
}

/// Result of a chat (POST /) operation.
#[allow(dead_code)]
#[derive(Debug)]
pub struct ChatResult {
    pub user_message_id: String,
    pub assistant_message_id: String,
    pub parent_id: Option<String>,
    pub reply: String,
    pub branch_viewed_child_variant: std::collections::HashMap<String, i64>,
}

impl ChatResult {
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

    /// Alias for [`ChatResult::assert_reply`] — mirrors [`Tree::assert_reply_contains`].
    #[allow(dead_code)]
    pub fn assert_reply_contains(self, expected: &str) -> Self {
        self.assert_reply(expected)
    }

    /// Check if the chat succeeded (assistant_message_id is present).
    #[allow(dead_code)]
    pub fn is_ok(&self) -> bool {
        !self.assistant_message_id.is_empty()
    }

    /// Check if the chat failed (assistant_message_id is empty).
    #[allow(dead_code)]
    pub fn is_err(&self) -> bool {
        self.assistant_message_id.is_empty()
    }

    /// Unwrap the result, panicking on failure.
    #[allow(dead_code)]
    pub fn unwrap(self) -> Self {
        assert!(
            self.is_ok(),
            "chat should have succeeded, but assistant_message_id is empty"
        );
        self
    }

    /// Check if the chat failed and extract the reply as an error string.
    #[allow(dead_code)]
    pub fn unwrap_err(self) -> String {
        assert!(
            self.is_err(),
            "chat should have failed, but got reply: {}",
            self.reply
        );
        self.reply
    }
}

/// Result of a fork (POST /conversations/{id}/fork) operation.
///
/// Success carries the new conversation id, the clone's selected path, and
/// the (empty) bvcv map. Failure carries the backend's error message.
#[allow(dead_code)]
#[derive(Debug)]
pub struct ForkResult {
    pub new_conversation_id: String,
    pub selected_path_variants: Vec<(String, i64)>,
    pub branch_viewed_child_variant: std::collections::HashMap<String, i64>,
    pub error: String,
}

impl ForkResult {
    /// Check if the fork succeeded (new_conversation_id is present).
    #[allow(dead_code)]
    pub fn is_ok(&self) -> bool {
        !self.new_conversation_id.is_empty()
    }

    /// Check if the fork failed (new_conversation_id is empty).
    #[allow(dead_code)]
    pub fn is_err(&self) -> bool {
        self.new_conversation_id.is_empty()
    }

    /// Unwrap the result, panicking on failure.
    #[allow(dead_code)]
    pub fn unwrap(self) -> Self {
        assert!(
            self.is_ok(),
            "fork should have succeeded, but backend rejected: {}",
            self.error
        );
        self
    }

    /// Check if the fork failed and extract the backend error message.
    #[allow(dead_code)]
    pub fn unwrap_err(self) -> String {
        assert!(
            self.is_err(),
            "fork should have failed, but got new conversation: {}",
            self.new_conversation_id
        );
        self.error
    }
}

/// Result of an edit (PUT /conversations/:id/messages/:msg_id) operation.
/// Success carries the backend's sparse bvcv map; failure carries the error message.
#[allow(dead_code)]
#[derive(Debug)]
pub struct EditResult {
    pub branch_viewed_child_variant: std::collections::HashMap<String, i64>,
    pub error: String, // all fields pub — cross-module construction (E0451 lesson)
}

impl EditResult {
    /// Check if the edit succeeded (error is empty).
    #[allow(dead_code)]
    pub fn is_ok(&self) -> bool {
        self.error.is_empty()
    }

    /// Check if the edit failed (error is present).
    #[allow(dead_code)]
    pub fn is_err(&self) -> bool {
        !self.error.is_empty()
    }

    /// Unwrap the result, panicking with the backend error message on failure.
    #[allow(dead_code)]
    pub fn unwrap(self) -> Self {
        assert!(
            self.is_ok(),
            "edit should have succeeded, but backend rejected: {}",
            self.error
        );
        self
    }

    /// Check if the edit failed and extract the backend error message.
    #[allow(dead_code)]
    pub fn unwrap_err(self) -> String {
        assert!(
            self.is_err(),
            "edit should have failed, but backend accepted the request"
        );
        self.error
    }
}

/// Result of a delete (DELETE /conversations/:id/messages/:msg_id) operation.
/// Success carries the backend's sparse bvcv map; failure carries the error message.
#[allow(dead_code)]
#[derive(Debug)]
pub struct DeleteResult {
    pub branch_viewed_child_variant: std::collections::HashMap<String, i64>,
    pub error: String, // all fields pub — cross-module construction (E0451 lesson)
}

impl DeleteResult {
    /// Check if the delete succeeded (error is empty).
    #[allow(dead_code)]
    pub fn is_ok(&self) -> bool {
        self.error.is_empty()
    }

    /// Check if the delete failed (error is present).
    #[allow(dead_code)]
    pub fn is_err(&self) -> bool {
        !self.error.is_empty()
    }

    /// Unwrap the result, panicking with the backend error message on failure.
    #[allow(dead_code)]
    pub fn unwrap(self) -> Self {
        assert!(
            self.is_ok(),
            "delete should have succeeded, but backend rejected: {}",
            self.error
        );
        self
    }

    /// Check if the delete failed and extract the backend error message.
    #[allow(dead_code)]
    pub fn unwrap_err(self) -> String {
        assert!(
            self.is_err(),
            "delete should have failed, but backend accepted the request"
        );
        self.error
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

        // Derive selected path from selected_path_variants (id → variant pairs).
        let selected_path_variants: Vec<(String, i64)> = body["selected_path_variants"]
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

        // ID consistency: every selected-path id must name a message. A miss
        // is an API inconsistency (testkit bug), not a test failure — panic
        // loudly rather than assert against a broken tree.
        for (id, _) in &selected_path_variants {
            if !messages.contains_key(id) {
                panic!(
                    "selected_path_variants id {} is not among the conversation's {} messages (API inconsistency)",
                    &id[..id.len().min(8)],
                    messages.len()
                );
            }
        }

        // Sparse persisted bvcv map (UUID → variant; non-defaults only),
        // exactly as returned by the GET.
        let branch_viewed_child_variant: HashMap<String, i64> = body["branch_viewed_child_variant"]
            .as_object()
            .expect("branch_viewed_child_variant is object")
            .iter()
            .map(|(id, variant)| {
                (
                    id.clone(),
                    variant.as_i64().expect("bvcv variant is integer"),
                )
            })
            .collect();

        Self {
            conversation_id: conversation_id.to_string(),
            messages,
            selected_path_variants,
            branch_viewed_child_variant,
            ctx,
        }
    }

    /// Total message count.
    pub fn message_count(&self) -> usize {
        self.messages.len()
    }

    /// Compare tree structure canonically by building a recursive string
    /// representation of each subtree. Two trees have the same structure
    /// iff their root canonical strings are equal.
    pub(super) fn tree_canonical(&self) -> String {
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
    #[allow(dead_code)]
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
                 \x20 actual:       {} (id={})",
                child_label,
                expected_parent_label,
                self.conversation_id,
                child_label,
                &child_id[..8],
                child_preview,
                expected_parent_label,
                &expected_parent_id[..8],
                actual_parent,
                msg.parent_message_id
                    .as_deref()
                    .map(|id| &id[..8])
                    .unwrap_or("NULL"),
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

    /// Assert role for a node.
    #[allow(dead_code)]
    pub fn assert_role(&self, label: &str, expected_role: &str) -> &Self {
        let id = self.require_id(label);
        let msg = &self.messages[&id];
        if msg.role != expected_role {
            panic!(
                "assertion failed: role(\"{}\") == \"{}\"\n\
                 \x20 conversation: {}\n\
                 \x20 node:         {} (id={})\n\
                 \x20 expected:     {}\n\
                 \x20 actual:       {}",
                label,
                expected_role,
                self.conversation_id,
                label,
                &id[..8],
                expected_role,
                msg.role,
            );
        }
        self
    }

    /// Assert the selected_path_variants depth (number of nodes in the path).
    #[allow(dead_code)]
    pub fn assert_selected_path_depth(&self, expected: usize) -> &Self {
        let actual = self.selected_path_variants.len();
        if actual != expected {
            panic!(
                "assertion failed: selected_path_variants depth == {}\n\
                 \x20 conversation: {}\n\
                 \x20 expected:     {}\n\
                 \x20 actual:       {}\n\
                 \x20 path:         {:?}",
                expected,
                self.conversation_id,
                expected,
                actual,
                self.selected_path_variants,
            );
        }
        self
    }

    /// Assert the selected path's variant sequence (root → leaf), e.g.
    /// `&[1, 3, 1, 2]`.
    pub fn assert_selected_path(&self, expected: &[i64]) -> &Self {
        let actual: Vec<i64> = self
            .selected_path_variants
            .iter()
            .map(|(_, variant)| *variant)
            .collect();
        if actual != expected {
            panic!(
                "assertion failed: selected path variants == {:?}\n\
                 \x20 conversation: {}\n\
                 \x20 expected:     {:?}\n\
                 \x20 actual:       {:?}",
                expected,
                self.conversation_id,
                expected,
                actual,
            );
        }
        self
    }

    /// Resolve a label to its UUID, or panic.
    ///
    /// `$`-prefixed labels are looked up in the `BranchCtx` map.
    /// Unprefixed labels fall back to content-prefix matching across
    /// messages. The two modes are mutually exclusive — no fallthrough.
    fn require_id(&self, label: &str) -> String {
        if label.starts_with('$') {
            if let Some(id) = self.ctx.node_id(label) {
                return id.clone();
            }
            panic!("label '{}' not found in tree (available: {:?})", label, self.message_ids_preview());
        }
        // Unprefixed: content-prefix match only.
        for (id, msg) in &self.messages {
            if msg.content.starts_with(label) {
                return id.clone();
            }
        }
        panic!("no message with content starting with '{}' (available: {:?})", label, self.message_ids_preview());
    }

    fn message_ids_preview(&self) -> Vec<String> {
        self.messages
            .values()
            .map(|m| format!("{} (v{}): {}", &m.content[..m.content.len().min(20)], m.variant, &m.id[..8]))
            .collect()
    }
}
