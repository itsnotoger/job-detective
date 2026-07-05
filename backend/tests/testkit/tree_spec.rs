//! In-memory tree declaration for branching conversation tests.
//!
//! Provides [`TreeSpec`] for declaratively describing a conversation tree,
//! [`TreeNode`] for node types, and [`BranchCtx`] for per-conversation
//! label-to-UUID tracking.

use std::collections::HashMap;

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
    /// Callers pass bare labels (e.g. `"root_user"`); the `$` is added
    /// transparently.
    pub fn register(&mut self, label: impl Into<String>, id: impl Into<String>) {
        let bare = label.into();
        let prefixed = format!("${bare}");
        let id = id.into();
        self.label_to_id.insert(prefixed.clone(), id.clone());
        self.id_to_label.insert(id, bare);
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
}

impl TreeSpec {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            root_messages: Vec::new(),
            edit: None,
            steps: Vec::new(),
            application_id: None,
        }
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
        self.steps.push(TreeStep::Branch { parent_label: parent, nodes });
        self
    }

    /// Send a chat message rooted at the node labeled `parent_label`.
    ///
    /// Useful for testing navigation divergence: the caller sets `selected_path`
    /// to a stale sibling, then calls `.chat()` with the *intended* parent.
    /// Without the `parent_id` fix the message will go to the wrong parent.
    ///
    /// An optional closure builds the chat context. Use `.name_user("label")`
    /// to label the user message (for later `.edit()` lookup) and `.name("label")`
    /// to label the assistant auto-reply (for later `.branch()` lookup).
    pub fn chat(mut self, parent_label: impl Into<String>, message: impl Into<String>, f: impl FnOnce(&mut ChatBuilder) -> ChatCtx) -> Self {
        let mut builder = ChatBuilder::new();
        builder.ctx.message = message.into();
        let ctx = f(&mut builder);
        self.steps.push(TreeStep::Chat { parent_label: resolve_label(&parent_label.into()).to_string(), ctx });
        self
    }

    /// Clone the spec with a new name.
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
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
