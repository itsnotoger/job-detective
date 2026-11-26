//! Tree state types: Tree, Message.
//!
//! Provides [`Tree`] for single-conversation state and assertions,
//! [`Message`] for individual messages.

use std::collections::HashMap;

use reqwest::Client;
use serde_json::Value;

use super::tree_spec::{require_label_prefix, BranchCtx};

// ── Tree ───────────────────────────────────────────────────────────────

/// Single-conversation tree state fetched from the API.
#[allow(dead_code)]
pub struct Tree {
    pub conversation_id: String,
    /// Conversation title as returned by the API (`GET /conversations/{id}`).
    pub title: String,
    /// All messages keyed by their UUID.
    pub messages: HashMap<String, Message>,
    /// The message ids in WIRE order (the detail-GET `messages` array order,
    /// `created_at ASC`). The `messages` map is orderless; this list preserves
    /// the wire order and backs [`Tree::ids_by_role`] (plan 0134 I3 / D5).
    pub message_ids: Vec<String>,
    /// Selected path as [id, variant] pairs from the API.
    pub selected_path_variants: Vec<(String, i64)>,
    /// Dense persisted bvcv map (node UUID → viewed child variant), exactly
    /// as returned by the GET — every node with ≥1 child carries an entry
    /// (including `=1` entries); leaves carry no entry.
    pub branch_viewed_child_variant: HashMap<String, i64>,
    /// Label-to-ID map for this conversation.
    pub ctx: BranchCtx,
    /// The raw final detail snapshot (the `GET /conversations/{id}` JSON
    /// body) this tree was built from — the zero-wire substrate for
    /// `Tree::assert_field` (plan 0134 I2 / D2).
    pub raw: Value,
}

/// A single message in the conversation.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct Message {
    pub id: String,
    pub conversation_id: String,
    pub role: String,
    /// Plain-text view of the wire content-block array (plan 0041 Phase 3
    /// serves `content` as a DECODED block array; this is the concatenated
    /// `text` blocks, mirroring the backend's `plain_text`).
    pub content: String,
    /// Node kind: "text" / "tool_use" / "tool_result". Derived from `role`
    /// (plan 0087 inc 1 dropped the `content_type` column) — see [`kind_of_role`].
    pub content_type: String,
    pub parent_message_id: Option<String>,
    pub variant: i64,
    /// The run this node belongs to (`r_` + the run head's node id), `None` on
    /// turn user (U) nodes (plan 0050). Every run member shares its run's id.
    pub run_id: Option<String>,
}

/// Plain-text view of a wire content-block array: the concatenation of the
/// `text` blocks' text in order (mirrors the backend's `plain_text` — tool
/// blocks carry no display text).
fn plain_text_of(blocks: &[serde_json::Value]) -> String {
    let mut out = String::new();
    for block in blocks {
        if block.get("type").and_then(|t| t.as_str()) == Some("text") {
            out.push_str(block["text"].as_str().expect("text block carries a `text` field"));
        }
    }
    out
}

/// Derive a node's block-kind from its `role`. The `content_type` column was
/// dropped (plan 0087 inc 1); the kind is a pure function of role — the
/// `tool_use`/`tool_result` roles carry their own kind, every other role
/// (`user`/`assistant`/`synthetic`) carries a `text` node.
fn kind_of_role(role: &str) -> &'static str {
    match role {
        "tool_use" => "tool_use",
        "tool_result" => "tool_result",
        _ => "text",
    }
}

impl Tree {
    /// Fetch all messages for a conversation from the API.
    pub async fn from_api(client: &Client, base_url: &str, conversation_id: &str, ctx: BranchCtx) -> Self {
        let url = format!("{}/conversations/{}", base_url, conversation_id);
        let resp = client.get(&url).send().await.unwrap_or_else(|e| panic!("GET {} failed: {}", url, e));

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            panic!("GET {} returned status {}: {}", url, status, body);
        }

        let body: serde_json::Value = resp.json().await.expect("response body is valid JSON");

        // Derive selected path from selected_path_variants (id → variant pairs).
        let selected_path_variants: Vec<(String, i64)> = body["selected_path_variants"]
            .as_array()
            .expect("selected_path_variants is array")
            .iter()
            .map(|pair| {
                (pair[0].as_str().expect("id is string").to_string(), pair[1].as_i64().expect("variant is integer"))
            })
            .collect();

        let mut messages = HashMap::new();
        // Wire-order id list (plan 0134 I3 / D5): the `messages` map loses the
        // GET's array order; this list keeps it for `ids_by_role`.
        let mut message_ids: Vec<String> = Vec::new();
        for msg_val in body["messages"].as_array().expect("messages is array") {
            let id = msg_val["id"].as_str().expect("message id is string").to_string();
            message_ids.push(id.clone());
            let role = msg_val["role"].as_str().expect("role is string").to_string();
            messages.insert(
                id.clone(),
                Message {
                    id,
                    conversation_id: msg_val["conversation_id"]
                        .as_str()
                        .expect("conversation_id is string")
                        .to_string(),
                    role: role.clone(),
                    content: plain_text_of(msg_val["content"].as_array().expect("content is a content-block array")),
                    content_type: kind_of_role(&role).to_string(),
                    parent_message_id: msg_val["parent_message_id"].as_str().map(String::from),
                    variant: msg_val["variant"].as_i64().expect("variant is integer"),
                    run_id: msg_val["run_id"].as_str().map(String::from),
                },
            );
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

        // Dense persisted bvcv map (node UUID → viewed child variant),
        // exactly as returned by the GET: every node with ≥1 child carries
        // an entry (including =1 entries); leaves carry no entry.
        let branch_viewed_child_variant: HashMap<String, i64> = body["branch_viewed_child_variant"]
            .as_object()
            .expect("branch_viewed_child_variant is object")
            .iter()
            .map(|(id, variant)| (id.clone(), variant.as_i64().expect("bvcv variant is integer")))
            .collect();

        Self {
            conversation_id: conversation_id.to_string(),
            title: body["title"].as_str().expect("title is string").to_string(),
            messages,
            message_ids,
            selected_path_variants,
            branch_viewed_child_variant,
            ctx,
            raw: body,
        }
    }

    /// Total message count.
    pub fn message_count(&self) -> usize {
        self.messages.len()
    }

    // ── Node-id / count accessors (plan 0134 I3 / D5) ─────────────────

    // Public testkit surface (plan 0134 I3 / D5). `ids_by_role`, `head_ids`,
    // `count`, `sole_id`, and `sole_head_id` are consumed; `id_of` and
    // `run_head_id` remain unconsumed, and the test crate compiles with
    // `-D warnings`.

    /// The UUID of the node registered under `label` (via `ctx`) — the
    /// label-based, zero-wire replacement for the hand-rolled `get_u_id` /
    /// `get_a_id` / `get_r_id` SQL lookups. An unknown label (or a missing
    /// `$` prefix) is an authoring error — panics loudly, no fallback.
    #[allow(dead_code)]
    pub fn id_of(&self, label: &str) -> &str {
        require_label_prefix(label);
        self.ctx.node_id(label).map(|id| id.as_str()).unwrap_or_else(|| {
            panic!(
                "id_of: label '{}' not found in tree (available: {:?})",
                label,
                self.ctx.label_to_id.keys().collect::<Vec<_>>()
            )
        })
    }

    /// Total node count — `= [`Tree::message_count`]`, the tree-level
    /// replacement for the hand-rolled `count_nodes` helpers (role-scoped
    /// counts go through [`Tree::ids_by_role`]).
    pub fn count(&self) -> usize {
        self.message_count()
    }

    /// The ids of all messages with `role`, in wire order (the detail-GET
    /// `messages` array order) — the zero-wire replacement for the
    /// role-scoped SQL lookups.
    pub fn ids_by_role(&self, role: &str) -> Vec<String> {
        self.message_ids.iter().filter(|id| self.messages.get(*id).is_some_and(|m| m.role == role)).cloned().collect()
    }

    /// The ids of all messages with `role` at variant 1, in wire order —
    /// the run heads of the first run under each U (a head keeps variant 1
    /// under its U; run-internal members are variant 0; user nodes are
    /// always variant 0, so this is empty for role "user"). The zero-wire
    /// replacement for the hand-rolled `get_head_id` / `get_a_head_id`
    /// SQL lookups (`role = ? AND variant = 1`).
    pub fn head_ids(&self, role: &str) -> Vec<String> {
        self.message_ids
            .iter()
            .filter(|id| self.messages.get(*id).is_some_and(|m| m.role == role && m.variant == 1))
            .cloned()
            .collect()
    }

    /// The id of the tree's single `role` node; panics unless there is exactly one.
    pub fn sole_id(&self, role: &str) -> String {
        let ids = self.ids_by_role(role);
        let [id] = ids.as_slice() else { panic!("expected exactly one {role} node, got {ids:?}") };
        id.clone()
    }

    /// The id of the tree's single `role` run head (variant 1); panics unless there is exactly one.
    pub fn sole_head_id(&self, role: &str) -> String {
        let ids = self.head_ids(role);
        let [id] = ids.as_slice() else { panic!("expected exactly one {role} run head, got {ids:?}") };
        id.clone()
    }

    /// The run head id of the run the labeled node belongs to: the node's
    /// `run_id` with the `"r_"` prefix stripped (the namespacing invariant
    /// `run_id = "r_" + head id`, plan 0050). Returns `None` on turn user
    /// (U) nodes, which insert with `run_id` NULL — this accessor is for
    /// run-head labels (assistant / tool / run members). The replacement
    /// for the hand-rolled `get_head_id` SQL lookups — strictly more
    /// general (works on any run member, including tool-less runs).
    /// A `run_id` that lacks the `"r_"` prefix is data corruption —
    /// panics loudly.
    #[allow(dead_code)]
    pub fn run_head_id(&self, label: &str) -> Option<&str> {
        let id = self.require_id(label);
        let msg = self.messages.get(&id).unwrap_or_else(|| {
            panic!(
                "run_head_id: label '{}' resolves to id {} which is not among the \
                 tree's messages (stale label — the node was deleted?)",
                label,
                &id[..8]
            )
        });
        let run_id = msg.run_id.as_deref()?;
        Some(run_id.strip_prefix("r_").unwrap_or_else(|| {
            panic!(
                "node '{}' (id={}) has run_id '{}' without the 'r_' prefix (data corruption)",
                label,
                &id[..8],
                run_id
            )
        }))
    }

    /// The `provisional` flag of the node with `id` — the zero-wire
    /// replacement for the hand-rolled `provisional` SQL lookups
    /// (provisional_node). Reads the grown detail snapshot (`self.raw`);
    /// panics if the node is absent or the field is not a bool.
    ///
    /// Keyed by raw `id` (not a label): the provisional node is created by a
    /// raw branch op and has no DSL label.
    pub fn provisional(&self, id: &str) -> bool {
        self.raw["messages"]
            .as_array()
            .expect("the grown detail snapshot carries a messages array")
            .iter()
            .find(|m| m["id"].as_str() == Some(id))
            .unwrap_or_else(|| {
                panic!(
                    "provisional: node {} is absent from the grown snapshot (stale id — the node was deleted?)",
                    &id[..8]
                )
            })["provisional"]
            .as_bool()
            .expect("the message's provisional field is a bool")
    }

    /// The `(id, name)` of the tool_use content block of the node registered
    /// under `label` — the zero-wire replacement for the hand-rolled tool_use
    /// id/name lookups (run_continuation). Panics if the node is not a
    /// tool_use node or its content block lacks id/name.
    pub fn tool_use_id_name(&self, label: &str) -> (String, String) {
        let id = self.require_id(label);
        let msg = self.raw["messages"]
            .as_array()
            .expect("the grown detail snapshot carries a messages array")
            .iter()
            .find(|m| m["id"].as_str() == Some(&id))
            .unwrap_or_else(|| {
                panic!("tool_use_id_name: node {} (id={}) is absent from the grown snapshot", label, &id[..8])
            });
        let block = msg["content"]
            .as_array()
            .expect("the tool_use node carries a content-block array")
            .iter()
            .find(|b| b["type"].as_str() == Some("tool_use"))
            .unwrap_or_else(|| panic!("tool_use_id_name: node {} (id={}) is not a tool_use node", label, &id[..8]));
        (
            block["id"].as_str().expect("the tool_use block carries an id").to_string(),
            block["name"].as_str().expect("the tool_use block carries a name").to_string(),
        )
    }

    /// The `(id, name)` of EVERY `tool_use` content block of the node
    /// registered under `label`, in content order — the zero-wire
    /// replacement for the hand-rolled tool_use id/name lookups over a node
    /// carrying MULTIPLE tool_uses (a mixed C carries two: the
    /// continuation + the non-continuation tool_use, in content order)
    /// (run_continuation, plan 0136 I3). Panics if the node has no
    /// `tool_use` block or a block lacks id/name.
    pub fn tool_use_blocks(&self, label: &str) -> Vec<(String, String)> {
        let id = self.require_id(label);
        let msg = self.raw["messages"]
            .as_array()
            .expect("the grown detail snapshot carries a messages array")
            .iter()
            .find(|m| m["id"].as_str() == Some(&id))
            .unwrap_or_else(|| {
                panic!("tool_use_blocks: node {} (id={}) is absent from the grown snapshot", label, &id[..8])
            });
        let blocks: Vec<(String, String)> = msg["content"]
            .as_array()
            .expect("the node carries a content-block array")
            .iter()
            .filter(|b| b["type"].as_str() == Some("tool_use"))
            .map(|block| {
                (
                    block["id"].as_str().expect("the tool_use block carries an id").to_string(),
                    block["name"].as_str().expect("the tool_use block carries a name").to_string(),
                )
            })
            .collect();
        assert!(!blocks.is_empty(), "tool_use_blocks: node {} (id={}) has no tool_use content block", label, &id[..8]);
        blocks
    }

    /// Compare tree structure canonically by building a recursive string
    /// representation of each subtree. Two trees have the same structure
    /// iff their root canonical strings are equal.
    pub(super) fn tree_canonical(&self) -> String {
        // Find root
        let root_id = self
            .messages
            .values()
            .find(|m| m.parent_message_id.is_none())
            .map(|m| m.id.clone())
            .expect("tree must have a root");

        self.canonical_recursive(&root_id)
    }

    fn canonical_recursive(&self, id: &str) -> String {
        let children: Vec<&Message> =
            self.messages.values().filter(|m| m.parent_message_id.as_deref() == Some(id)).collect();

        if children.is_empty() {
            "[]".to_string()
        } else {
            let mut child_strs: Vec<String> = children.iter().map(|m| self.canonical_recursive(&m.id)).collect();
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
                msg.parent_message_id.as_deref().map(|id| &id[..8]).unwrap_or("NULL"),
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

    /// Assert content equals the expected string exactly.
    ///
    /// Unlike `assert_content` (substring), this pins the full stored
    /// content — required when a substring appears in both the wrong and
    /// the right output (e.g. nested `[context:]` suffixes). The panic
    /// prints the full actual content, not a preview: for exact-match
    /// failures the diff IS the diagnosis.
    pub fn assert_content_eq(&self, label: &str, expected: &str) -> &Self {
        let id = self.require_id(label);
        let msg = &self.messages[&id];
        if msg.content != expected {
            panic!(
                "assertion failed: content(\"{}\") == expected\n\
                 \x20 conversation: {}\n\
                 \x20 node:         {} (id={})\n\
                 \x20 expected:     {}\n\
                 \x20 actual:       {}",
                label,
                self.conversation_id,
                label,
                &id[..8],
                expected,
                msg.content,
            );
        }
        self
    }

    /// Assert the node's `content_type` — the block-array discriminator
    /// (`text` / `tool_use` / `tool_result`, plan 0041).
    ///
    /// The `content` column is ALWAYS a JSON content-block array; this
    /// discriminates which block kind the node carries. For `text` nodes the
    /// `content` field is the plain-text view; for tool nodes it is empty
    /// (the payload lives in the block array, assertable via the GET
    /// boundary).
    pub fn assert_content_type(&self, label: &str, expected: &str) -> &Self {
        let id = self.require_id(label);
        let msg = &self.messages[&id];
        if msg.content_type != expected {
            panic!(
                "assertion failed: content_type(\"{}\") == \"{}\"\n\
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
                msg.content_type,
            );
        }
        self
    }

    /// Assert the node's `role` — the actor/capability axis (plan 0050):
    /// `user` (turn anchor), `assistant` (run's final act), `tool_use` (an
    /// assistant tool act), `tool_result` (a tool's output).
    pub fn assert_role(&self, label: &str, expected: &str) -> &Self {
        let id = self.require_id(label);
        let msg = &self.messages[&id];
        if msg.role != expected {
            panic!(
                "assertion failed: role(\"{}\") == \"{}\"\n\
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
                msg.role,
            );
        }
        self
    }

    /// Assert the node's `run_id` is `None` — the node is a turn user (U) node
    /// (plan 0050: U nodes carry no run; every run member carries its run's id).
    pub fn assert_run_id_null(&self, label: &str) -> &Self {
        let id = self.require_id(label);
        let msg = &self.messages[&id];
        if msg.run_id.is_some() {
            panic!(
                "assertion failed: run_id(\"{}\") is None\n\
                 \x20 conversation: {}\n\
                 \x20 node:         {} (id={})\n\
                 \x20 content:      {}\n\
                 \x20 expected:     None (U node)\n\
                 \x20 actual:       Some({})",
                label,
                self.conversation_id,
                label,
                &id[..8],
                &msg.content[..msg.content.len().min(40)],
                msg.run_id.as_deref().unwrap_or("<unreachable>"),
            );
        }
        self
    }

    /// Assert two nodes belong to the SAME run, and pin the namespacing
    /// invariant: the shared `run_id` equals `"r_"` + the head node's id
    /// (plan 0050 — the run id IS `r_` + head node id; the head is the member
    /// whose `id` is the `run_id` minus the prefix). `head_label` is the run's
    /// first member; the other labels must be members of that same run.
    pub fn assert_same_run(&self, head_label: &str, member_labels: &[&str]) -> &Self {
        let head_id = self.require_id(head_label);
        let head = &self.messages[&head_id];

        // The head must carry a run id (a run member).
        let run_id = head.run_id.as_deref().unwrap_or_else(|| {
            panic!(
                "assertion failed: run head \"{}\" carries a run_id\n\
                 \x20 conversation: {}\n\
                 \x20 node:         {} (id={})\n\
                 \x20 actual:       None",
                head_label,
                self.conversation_id,
                head_label,
                &head_id[..8],
            );
        });

        // Namespacing pin: run_id == "r_" + head id.
        let expected_run_id = format!("r_{}", head_id);
        if run_id != expected_run_id {
            panic!(
                "assertion failed: run_id == \"r_\" + head_id (namespacing)\n\
                 \x20 conversation: {}\n\
                 \x20 head node:    {} (id={})\n\
                 \x20 expected:     {}\n\
                 \x20 actual:       {}",
                self.conversation_id,
                head_label,
                &head_id[..8],
                expected_run_id,
                run_id,
            );
        }

        // Every member shares the same run_id.
        for member_label in member_labels {
            let mid = self.require_id(member_label);
            let msg = &self.messages[&mid];
            if msg.run_id.as_deref() != Some(run_id) {
                panic!(
                    "assertion failed: same_run(\"{}\", \"{}\")\n\
                     \x20 conversation: {}\n\
                     \x20 head:       {} (id={}) run_id={}\n\
                     \x20 member:     {} (id={}) run_id={:?}",
                    head_label,
                    member_label,
                    self.conversation_id,
                    head_label,
                    &head_id[..8],
                    run_id,
                    member_label,
                    &mid[..8],
                    msg.run_id,
                );
            }
        }
        self
    }

    /// Assert child count for a node.
    pub fn assert_child_count(&self, label: &str, expected: usize) -> &Self {
        let id = self.require_id(label);

        let children: Vec<_> =
            self.messages.values().filter(|m| m.parent_message_id == Some(id.clone()) && m.id != id).collect();

        if children.len() != expected {
            let child_names: Vec<_> = children
                .iter()
                .map(|m| format!("  - {} (v{})", &m.content[..m.content.len().min(30)], m.variant))
                .collect();
            panic!(
                "assertion failed: child_count(\"{}\") == {}\n\
                 \x20 conversation: {}\n\
                 \x20 node:         {} (id={})\n\
                 \x20 expected:     {}\n\
                 \x20 actual:       {}\n\
                 \x20 children:\n{}",
                label,
                expected,
                self.conversation_id,
                label,
                &id[..8],
                expected,
                children.len(),
                child_names.join("\n"),
            );
        }
        self
    }

    /// Assert the selected path's variant sequence (root → leaf), e.g.
    /// `&[1, 3, 1, 2]`.
    pub fn assert_selected_path(&self, expected: &[i64]) -> &Self {
        let actual: Vec<i64> = self.selected_path_variants.iter().map(|(_, variant)| *variant).collect();
        if actual != expected {
            panic!(
                "assertion failed: selected path variants == {:?}\n\
                 \x20 conversation: {}\n\
                 \x20 expected:     {:?}\n\
                 \x20 actual:       {:?}",
                expected, self.conversation_id, expected, actual,
            );
        }
        self
    }

    /// Assert that the value at RFC 6901 JSON pointer `pointer` in the
    /// final detail snapshot (`self.raw`, the `GET /conversations/{id}`
    /// body this tree was built from) equals `expected` (plan 0134 I2
    /// / D2).
    ///
    /// Zero-wire: evaluated over the stored snapshot, never a fresh
    /// request. Resolved with the shared pointer helper
    /// `testkit::asserts::resolve_pointer`; on mismatch the test fails
    /// with the conversation id, the pointer, the expected and actual
    /// values, and the snapshot. A pointer that does not resolve is
    /// itself a failure (the expected field is absent).
    ///
    /// Pointer convention: RFC 6901 JSON pointer (root `""`, arrays by
    /// numeric index — `/messages/0/id`; `~0`/`~1` escapes). Field-VALUE
    /// only: structural asserts (length/type) are not field values and
    /// stay hand-rolled in the test.
    // Public testkit surface (plan 0134 I2 / D2) consumed by later plan
    // 0134 increments — no test uses it yet, and the test crate compiles
    // with `-D warnings`.
    #[allow(dead_code)]
    pub fn assert_field(&self, pointer: &str, expected: &Value) -> &Self {
        match super::asserts::resolve_pointer(&self.raw, pointer) {
            None => panic!(
                "assertion failed: field(\"{}\") present\n\
                 \x20 conversation: {}\n\
                 \x20 pointer:      {}\n\
                 \x20 actual:       (not found in snapshot)\n\
                 \x20 snapshot:     {}",
                pointer, self.conversation_id, pointer, self.raw
            ),
            Some(actual) if actual != expected => panic!(
                "assertion failed: field(\"{}\") == expected\n\
                 \x20 conversation: {}\n\
                 \x20 pointer:      {}\n\
                 \x20 expected:     {}\n\
                 \x20 actual:       {}",
                pointer, self.conversation_id, pointer, expected, actual
            ),
            Some(_) => {}
        }
        self
    }

    // ── D13 seen/unseen read-side accessors (plan 0134 I10 / D13) ──────
    // Public testkit surface (plan 0134 I10 / D13) consumed by the later
    // markers/mod.rs migration — no test uses these yet, and the test crate
    // compiles with `-D warnings`.

    /// The per-node `unseen` flag for the node registered under `label`
    /// (plan 0134 I10 / D13) — the zero-wire replacement for the hand-rolled
    /// `unseen_of` body lookups (markers/mod.rs).
    ///
    /// Read from the grown detail snapshot (`self.raw`, the final detail-GET
    /// body): the detail GET read-marks the viewed path's nodes in the same
    /// transaction (conversations.rs), so the grown `raw` is POST-MARK — the
    /// selected path's nodes are `unseen == false`, unselected siblings
    /// `unseen == true`, the exact D13 behavior the tests assert.
    ///
    /// `label` must carry the `$` prefix (a registered node label); a missing
    /// prefix or an unknown label is an authoring error — panics loudly.
    #[allow(dead_code)]
    pub fn unseen_of(&self, label: &str) -> bool {
        let id = self.id_of(label);
        self.raw["messages"]
            .as_array()
            .expect("the grown detail snapshot carries a messages array")
            .iter()
            .find(|m| m["id"].as_str() == Some(id))
            .unwrap_or_else(|| {
                panic!(
                    "unseen_of: label '{}' resolved to id {} which is absent from the \
                     grown snapshot (stale label — the node was deleted?)",
                    label,
                    &id[..id.len().min(8)]
                )
            })["unseen"]
            .as_bool()
            .expect("the message's unseen field is a bool")
    }

    /// The top-level `last_seen_revision` of the grown detail snapshot
    /// (`self.raw`) (plan 0134 I10 / D13).
    ///
    /// **Wire subtlety — do NOT use this to verify a revision bump.** On the
    /// grown `raw` (the detail-GET body) this field equals the conversation's
    /// revision **PRE-mark** — captured before the same transaction's
    /// read-mark (conversations.rs:119/139). A wire read of the bumped value
    /// cannot distinguish "the bump happened" from "the column was already at
    /// this value" (the conv-level column is bumped only by the detail GET).
    /// The DB ground truth for the conv-level `last_seen_revision` stays the
    /// `get_markers` read (markers/mod.rs).
    #[allow(dead_code)]
    pub fn last_seen_revision(&self) -> i64 {
        self.raw["last_seen_revision"]
            .as_i64()
            .expect("the grown detail snapshot carries a top-level last_seen_revision i64")
    }

    /// The top-level `updated_at` timestamp string of the grown detail
    /// snapshot (`self.raw`) (plan 0134 I10 / D13) — serves the wire-contract
    /// asserts that the conversation's `updated_at` reflects a view/mark.
    #[allow(dead_code)]
    pub fn updated_at(&self) -> String {
        self.raw["updated_at"]
            .as_str()
            .expect("the grown detail snapshot carries a top-level updated_at string")
            .to_string()
    }

    /// Resolve a label to its UUID, or panic.
    ///
    /// Labels must carry the `$` prefix (e.g. `$root_assistant`) to signal a
    /// node reference — a missing prefix or an unknown label is an authoring
    /// error, not something to guess at. There is no bare or content-prefix
    /// fallback.
    fn require_id(&self, label: &str) -> String {
        require_label_prefix(label);
        self.ctx.node_id(label).cloned().unwrap_or_else(|| {
            panic!("label '{}' not found in tree (available: {:?})", label, self.message_ids_preview())
        })
    }

    fn message_ids_preview(&self) -> Vec<String> {
        self.messages
            .values()
            .map(|m| format!("{} (v{}): {}", &m.content[..m.content.len().min(20)], m.variant, &m.id[..8]))
            .collect()
    }
}
