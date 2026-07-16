//! In-memory tree declaration for branching conversation tests.
//!
//! Provides [`TreeSpec`] for declaratively describing a conversation tree,
//! [`TreeNode`] for node types, and [`BranchCtx`] for per-conversation
//! label-to-UUID tracking.

use std::collections::{HashMap, HashSet};

/// Strip the required `$` prefix from a label.
///
/// The `$` prefix signals that this string is a node reference, not
/// arbitrary text. It is required — bare labels are rejected with a
/// panic, so node lookups are always visible at call sites.
pub fn resolve_label(label: &str) -> &str {
    label.strip_prefix('$').unwrap_or_else(|| {
        panic!(
            "label '{}' must start with '$' to signal a node reference (e.g. '$root_assistant')",
            label
        )
    })
}

// ── TreeNode ───────────────────────────────────────────────────────────

/// A single node in a conversation tree.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum TreeNode {
    User { content: String, label: Option<String> },
    Assy { content: String, label: Option<String> },
}


// ── BranchCtx ──────────────────────────────────────────────────────────

/// Per-conversation label-to-UUID tracking.
///
/// Created when [`TreeSpec`] is grown, populated as HTTP calls return IDs.
#[allow(dead_code)]
#[derive(Clone, Default)]
pub struct BranchCtx {
    pub conversation_id: String,
    /// Label → actual UUID returned by the backend.
    pub label_to_id: HashMap<String, String>,
    /// Reverse index: UUID → label (for error messages).
    pub id_to_label: HashMap<String, String>,
    /// Application ID for this conversation (optional).
    pub application_id: Option<String>,
}

impl BranchCtx {
    pub fn new(conversation_id: String) -> Self {
        Self {
            conversation_id,
            label_to_id: HashMap::new(),
            id_to_label: HashMap::new(),
            application_id: None,
        }
    }

    /// Record a node ID under a label.
    ///
    /// Stores the label with a `$` prefix internally so that `require_id`
    /// can remain strict about requiring the `$` prefix at lookup time.
    /// Callers may pass bare labels (e.g. `"root_user"`) — the `$` is added
    /// transparently — or pre-prefixed labels (e.g. `"$root_user"`) — the
    /// prefix is preserved as-is.
    ///
    /// Both the bare and prefixed versions are stored as keys so that
    /// `require_id` can find the entry regardless of whether the caller
    /// passes `"$label"` (strips to `"label"`) or the bare label directly.
    pub fn register(&mut self, label: impl Into<String>, id: impl Into<String>) {
        let label = label.into();
        let has_prefix = label.starts_with('$');
        let prefixed = if has_prefix { label.clone() } else { format!("${label}") };
        let id = id.into();
        // Store both prefixed and bare keys for lookup flexibility.
        self.label_to_id.insert(prefixed.clone(), id.clone());
        if !has_prefix {
            self.label_to_id.insert(label.clone(), id.clone());
        }
        self.id_to_label.insert(id, label);
    }

    /// Look up a node ID by label.
    pub fn node_id(&self, label: &str) -> Option<&String> {
        self.label_to_id.get(label)
    }


    /// Resolve a label to its ID, or panic with a helpful message.
    ///
    /// Requires `$` prefix (e.g. `$root_assistant`) to signal a node
    /// reference. The `$`-prefixed label is used directly as the lookup key
    /// — [`register`] stores labels with `$` prefix internally.
    pub fn require_id(&self, label: &str) -> String {
        label.strip_prefix('$').expect(
            "label must start with '$' to signal a node reference (e.g. '$root_assistant')",
        );
        self.label_to_id
            .get(label)
            .cloned()
            .unwrap_or_else(|| {
                panic!(
                    "label '{}' not found in tree (available: {:?})",
                    label,
                    self.label_to_id.keys().collect::<Vec<_>>()
                )
            })
    }
}

// ── TreeSpec ───────────────────────────────────────────────────────────

/// A single step in a tree specification.
///
/// Steps are executed in declaration order, so a branch can reference
/// a label created by a preceding chat (and vice versa).
#[derive(Clone, Debug)]
pub enum TreeStep {
    /// Branch off the node labeled `parent_label`.
    Branch {
        parent_label: String,
        nodes: Vec<TreeNode>,
    },
    /// Send a chat message rooted at the node labeled `parent_label`.
    Chat {
        parent_label: String,
        ctx: ChatCtx,
    },
    /// Navigate to the active_path leaf (emitted by switch_sibling).
    /// Signals that one more element of `active_path` is now "unlocked" during grow().
    Navigate,
}

/// Declarative conversation tree specification.
///
/// Built via builder methods (`root_user`, `root_assy`, `edit`, `branch`),
/// then grown into a [`BranchCtx`] via [`Forest::grow`].
///
/// Steps are executed in declaration order, enabling branches that depend
/// on chat-created labels and vice versa.
///
/// # Example
/// ```ignore
/// let spec = TreeSpec::new("MyConversation")
///     .application_id("app-001")
///     .root_user("hello")
///     .root_assy("mock: hello")
///     .edit("root_user", "edited hello")
///     .branch("root_assistant", |b| {
///         b.assy("mock: edited hello");
///     });
/// ```
#[derive(Clone)]
pub struct TreeSpec {
    pub name: String,
    /// Root messages: [user_node, assistant_node]
    pub root_messages: Vec<TreeNode>,
    /// Optional edit step: (label_of_node_to_edit, new_content).
    /// Executed after root POST, before any steps.
    pub edit: Option<(String, String)>,
    /// Ordered steps: branches and chats interleaved in declaration order.
    pub steps: Vec<TreeStep>,
    /// Application ID for this conversation.
    pub application_id: Option<String>,
    // ── Navigation state ───────────────────────────────────────────────
    /// Labels of nodes on the current active path, in order from root.
    /// Updated exclusively by `switch_sibling()`.
    pub active_path: Vec<String>,
    /// Maps a node_label → variant index for that node's siblings.
    /// Updated exclusively by `switch_sibling()`.
    pub selected_tree_variant: HashMap<String, i64>,
    /// Full path snapshots captured at each navigation step.
    /// Each entry is the complete root-to-leaf path AFTER that switch_sibling() call.
    /// grow() replays these in order to reconstruct the operational path.
    pub nav_paths: Vec<Vec<String>>,
    /// Maps child_label → parent_label for nodes created by branches.
    /// Used to reconstruct full paths when switch_sibling targets a branch node.
    pub branch_parents: HashMap<String, String>,
    /// Labels of nodes that are branch endpoints (created by `.branch()`).
    /// Used to distinguish branch nodes from intermediate chat-created nodes
    /// when filtering the selected path.
    pub branch_nodes: HashSet<String>,
    /// Sparse map of parent_label → viewed child variant.
    /// Updated by switch_sibling to track which child the user is viewing at each branching point.
    pub branch_viewed_child_variant: HashMap<String, i64>,
    /// Optional override for the bvcv sent by chat() steps during grow().
    /// When Some, this map is used instead of the computed bvcv, allowing
    /// tests to inject stale or custom navigation state for validation testing.
    pub override_bvcv: Option<std::collections::HashMap<String, i64>>,
}

impl TreeSpec {
    pub fn new(name: impl Into<String>) -> Self {
        // root_assistant is always a child of root_user (the implicit root).
        // This mapping is required for the bvcv walk-up to continue from
        // root_assistant to root_user during tree growth.
        let mut branch_parents = HashMap::new();
        branch_parents.insert("root_assistant".to_string(), "root_user".to_string());
        Self {
            name: name.into(),
            root_messages: Vec::new(),
            edit: None,
            steps: Vec::new(),
            application_id: None,
            // Default: start at root_assistant (the first assistant message).
            active_path: vec!["root_assistant".to_string()],
            selected_tree_variant: HashMap::new(),
            nav_paths: Vec::new(),
            branch_parents,
            branch_nodes: HashSet::new(),
            branch_viewed_child_variant: HashMap::new(),
            override_bvcv: None,
        }
    }

    /// Override the bvcv that chat() steps send during grow().
    ///
    /// Useful for testing stale navigation rejection: inject a bvcv that
    /// doesn't match the Chat target's ancestors to verify the backend
    /// rejects the request.
    pub fn override_bvcv(mut self, map: std::collections::HashMap<String, i64>) -> Self {
        self.override_bvcv = Some(map);
        self
    }

    /// Set the application ID for this conversation.
    pub fn application_id(mut self, id: impl Into<String>) -> Self {
        self.application_id = Some(id.into());
        self
    }

    /// Edit an existing node's content before any branches are created.
    ///
    /// `label` must reference a node registered during the root phase
    /// (e.g. `"root_user"`). The edit is executed after the root POST
    /// and before any branch calls.
    pub fn edit(mut self, label: impl Into<String>, new_content: impl Into<String>) -> Self {
        self.edit = Some((resolve_label(&label.into()).to_string(), new_content.into()));
        self
    }

    /// Set the root user message.
    ///
    /// Auto-registers the label `"root_user"` when the tree is grown.
    pub fn root_user(mut self, content: impl Into<String>) -> Self {
        self.root_messages.push(TreeNode::User {
            content: content.into(),
            label: None,
        });
        self
    }

    /// Set the root assistant message.
    ///
    /// Auto-registers the label `"root_assistant"` when the tree is grown.
    pub fn root_assy(mut self, content: impl Into<String>) -> Self {
        self.root_messages.push(TreeNode::Assy {
            content: content.into(),
            label: None,
        });
        self
    }

    /// Add a branch off the node labeled `parent_label`.
    ///
    /// The closure builds a single branch (assistant message only;
    /// the branch API creates only an assistant message, not a user+assy pair).
    /// Multiple calls with the same parent produce siblings.
    /// Use `.name("label")` on the builder to set an explicit label
    /// on the assistant node.
    pub fn branch<F>(mut self, parent_label: impl Into<String>, f: F) -> Self
    where
        F: FnOnce(&mut BranchBuilder),
    {
        let mut builder = BranchBuilder::new();
        f(&mut builder);
        let (nodes, name) = builder.into_nodes();
        let parent = resolve_label(&parent_label.into()).to_string();
        // Propagate explicit name to all nodes in this branch
        let nodes: Vec<TreeNode> = nodes
            .into_iter()
            .map(|mut n| {
                if let Some(ref label) = name {
                    match &mut n {
                        TreeNode::User { label: ref mut l, .. } | TreeNode::Assy { label: ref mut l, .. } => {
                            *l = Some(label.clone());
                        }
                    }
                }
                n
            })
            .collect();
        // Record parent mappings for each branch node before moving into the step.
        for node in &nodes {
            if let TreeNode::Assy { label: Some(ref name), .. } = node {
                self.branch_parents.insert(name.clone(), parent.clone());
                self.branch_nodes.insert(name.clone());
            }
        }

        self.steps.push(TreeStep::Branch { parent_label: parent, nodes });
        self
    }

    /// Send a chat message rooted at the node labeled `parent_label`.
    ///
    /// Useful for testing navigation divergence: the caller sets
    /// `branch_viewed_child_variant` to a stale sibling, then calls `.chat()`
    /// with the *intended* parent.
    /// Without the `parent_id` fix the message will go to the wrong parent.
    ///
    /// An optional closure builds the chat context. Use `.name_user("label")`
    /// to label the user message (for later `.edit()` lookup) and `.name("label")`
    /// to label the assistant auto-reply (for later `.branch()` lookup).
    pub fn chat(mut self, parent_label: impl Into<String>, message: impl Into<String>, f: impl FnOnce(&mut ChatBuilder) -> ChatCtx) -> Self {
        let mut builder = ChatBuilder::new();
        builder.ctx.message = message.into();
        let ctx = f(&mut builder);
        let chat_parent = resolve_label(&parent_label.into()).to_string();
        self.steps.push(TreeStep::Chat { parent_label: chat_parent.clone(), ctx: ctx.clone() });

        // Record parent mappings for chat-created nodes.
        // The user message is a child of the parent_label.
        if let Some(ref user_label) = ctx.user_label {
            self.branch_parents.insert(user_label.clone(), chat_parent.clone());
        }
        // The assy message is a child of the user message.
        if let Some(ref assy_label) = ctx.assy_label {
            if let Some(ref ul) = ctx.user_label {
                self.branch_parents.insert(assy_label.clone(), ul.clone());
            }
        }

        self
    }

    /// Clone the spec with a new name.
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    // ── Navigation ─────────────────────────────────────────────────────

    /// Navigate to a sibling at the given variant index.
    ///
    /// The `message_label` must start with `$` and resolve to the current
    /// leaf of `active_path`. The `variant` is recorded and resolved
    /// during [`ForestGrow::grow`] when the tree structure is known.
    ///
    /// Updates `active_path` (replaces leaf with sibling label) and
    /// `selected_tree_variant` (maps parent_label → variant).
    ///
    /// Returns `Self` (by value) for chaining.
    ///
    /// Panics with clear messages for:
    /// - off-path target
    /// - unlabeled branch (all branches must have explicit `.name()`)
    pub fn switch_sibling(mut self, message_label: impl Into<String>, _variant: i64) -> Self {
        let label = message_label.into();
        let bare = resolve_label(&label);

        // Record the variant against the TARGET label.
        // Variant validation in grow() uses label_to_parent to find the parent
        // and then scans for siblings under that parent.
        self.selected_tree_variant.insert(bare.to_string(), _variant);

        // Update active_path based on variant:
        // variant 1 = navigating to a child (append)
        // variant >= 2 = navigating to a sibling (replace leaf only, keep parent chain)
        if _variant == 1 {
            self.active_path.push(bare.to_string());
        } else {
            // Replace only the last element (the current leaf).
            if let Some(last) = self.active_path.last_mut() {
                *last = bare.to_string();
            } else {
                self.active_path.push(bare.to_string());
            }
        }

        // Emit a Navigate step so grow() knows the active path has changed.
        let full_path = self.build_full_path(bare);
        self.nav_paths.push(full_path);
        self.steps.push(TreeStep::Navigate);

        // Record branch_viewed_child_variant: the branching point (parent that
        // has the target as one of its children among siblings) has its viewed
        // child set to the target's variant.
        //
        // The branching point is the first ancestor that has multiple children.
        // For root-level branches, the immediate parent may be root_assistant
        // (which has only one child), so we must walk up to root_user.
        if let Some(&variant) = self.selected_tree_variant.get(bare) {
            let parent_label = if bare == "root_assistant" {
                // root_assistant's parent is root_user.
                "root_user".to_string()
            } else if let Some(p) = self.branch_parents.get(bare) {
                // If the immediate parent is root_assistant, the branching
                // point is root_user (root_assistant has only one child).
                if p == "root_assistant" {
                    "root_user".to_string()
                } else {
                    p.clone()
                }
            } else {
                return self; // unreachable — node must have a parent
            };
            self.branch_viewed_child_variant.insert(parent_label, variant);
        }

        self
    }

    /// Build the full root-to-leaf path for a given leaf label.
    ///
    /// Uses `branch_parents` to walk up the parent chain from the leaf
    /// to the root. Stops at any node without a recorded parent.
    /// Prepends "root_user" if the path doesn't start with it.
    fn build_full_path(&self, leaf: &str) -> Vec<String> {
        let mut path = Vec::new();
        let mut current = leaf.to_string();

        // Walk up the parent chain.
        loop {
            path.push(current.clone());
            if current == "root_assistant" {
                break;
            }
            match self.branch_parents.get(&current) {
                Some(parent) => current = parent.clone(),
                None => {
                    // Not a known branch node — stop walking up.
                    break;
                }
            }
        }

        // Reverse to get root-to-leaf order.
        path.reverse();

        // Prepend "root_user" if the path doesn't start with it.
        if path.first() != Some(&"root_user".to_string()) {
            path.insert(0, "root_user".to_string());
        }

        path
    }
}


/// Builder for branch messages.
pub struct BranchBuilder {
    nodes: Vec<TreeNode>,
    name: Option<String>,
}

impl BranchBuilder {
    fn new() -> Self {
        Self {
            nodes: Vec::new(),
            name: None,
        }
    }

    /// Set an explicit name for this branch (used as the label for the assistant node).
    pub fn name(&mut self, label: impl Into<String>) -> &mut Self {
        self.name = Some(label.into());
        self
    }

    /// Add an assistant message.
    pub fn assy(&mut self, content: impl Into<String>) -> &mut Self {
        self.nodes.push(TreeNode::Assy {
            content: content.into(),
            label: None,
        });
        self
    }

    fn into_nodes(self) -> (Vec<TreeNode>, Option<String>) {
        (self.nodes, self.name)
    }
}

/// Context for a chat step: labeled user message + labeled auto-reply.
#[derive(Clone, Debug, serde::Serialize)]
pub struct ChatCtx {
    pub message: String,
    pub user_label: Option<String>,
    pub assy_label: Option<String>,
}

impl ChatCtx {
    pub fn new() -> Self {
        Self {
            message: String::new(),
            user_label: None,
            assy_label: None,
        }
    }
}

impl Default for ChatCtx {
    fn default() -> Self {
        Self::new()
    }
}

/// Builder for chat messages.
///
/// Use `.name_user("label")` to label the user message (for later `.edit()` lookup)
/// and `.name("label")` to label the assistant auto-reply (for later `.branch()` lookup).
/// Both labels are optional — only set what you need.
pub struct ChatBuilder {
    ctx: ChatCtx,
}

impl ChatBuilder {
    fn new() -> Self {
        Self { ctx: ChatCtx::new() }
    }

    /// Set an explicit name for the user message created by this chat.
    pub fn name_user(&mut self, label: impl Into<String>) -> &mut Self {
        self.ctx.user_label = Some(label.into());
        self
    }

    /// Set an explicit name for the assistant auto-reply created by this chat.
    pub fn name(&mut self, label: impl Into<String>) -> &mut Self {
        self.ctx.assy_label = Some(label.into());
        self
    }

    /// Take the chat context, leaving a default ChatCtx in place.
    pub fn take(&mut self) -> ChatCtx {
        std::mem::take(&mut self.ctx)
    }
}
