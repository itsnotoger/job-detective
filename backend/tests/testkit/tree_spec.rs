//! In-memory tree declaration for branching conversation tests.
//!
//! Provides [`TreeSpec`] for declaratively describing a conversation tree,
//! [`TreeNode`] for node types, and [`BranchCtx`] for per-conversation
//! label-to-UUID tracking.

use std::collections::HashMap;

/// Implicit root user node (no parent, top of tree).
pub const ROOT_USER: &str = "root_user";
/// Implicit root assistant node (child of root_user, variant=1).
pub const ROOT_ASSISTANT: &str = "root_assistant";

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


// ── CreatedTree ────────────────────────────────────────────────────────

/// Structure-only view of the nodes a grow() has created, built
/// **incrementally** so every step sees exactly the tree that exists *then*.
///
/// Children are stored **in creation order**, so a node's variant is its
/// 1-indexed position among its siblings — no separate variant map is needed.
/// This holds tree *structure* (parent/children), never navigation state (bvcv);
/// the active path is *derived* from this plus the tracked bvcv, never the reverse.
#[derive(Clone, Default)]
pub struct CreatedTree {
    parent_of: HashMap<String, String>,
    children: HashMap<String, Vec<String>>,
}

impl CreatedTree {
    /// A freshly created tree holds only the implicit root pair.
    pub fn new() -> Self {
        let mut t = Self::default();
        t.add(ROOT_ASSISTANT, ROOT_USER);
        t
    }

    /// Record a newly created child under its parent (creation order).
    pub fn add(&mut self, child: &str, parent: &str) {
        self.parent_of.insert(child.to_string(), parent.to_string());
        self.children.entry(parent.to_string()).or_default().push(child.to_string());
    }

    /// The parent of a node, if it has one (root_user has none).
    pub fn parent_of(&self, child: &str) -> Option<&String> {
        self.parent_of.get(child)
    }

    /// Number of siblings a node has under its parent (0 for the root / unknown).
    pub fn sibling_count(&self, child: &str) -> usize {
        self.parent_of
            .get(child)
            .and_then(|p| self.children.get(p))
            .map(Vec::len)
            .unwrap_or(0)
    }

    /// Derive the viewed (active) path from tracked bvcv, walking root→leaf.
    ///
    /// At each node with a single child, follow it (no branching point). At a
    /// node with ≥2 children, pick `bvcv[node]` (default 1). An out-of-range
    /// variant is a genuine invariant violation and panics — it is never
    /// silently truncated.
    pub fn derive_active_path(&self, bvcv: &HashMap<String, i64>) -> Vec<String> {
        let mut path = vec![ROOT_USER.to_string()];
        let mut current = ROOT_USER.to_string();
        loop {
            let kids = self.children.get(&current);
            match kids {
                None => break,
                Some(k) if k.is_empty() => break,
                Some(k) if k.len() == 1 => {
                    current = k[0].clone();
                    path.push(current.clone());
                }
                Some(k) => {
                    let v = *bvcv.get(&current).unwrap_or(&1);
                    if v < 1 || (v as usize) > k.len() {
                        panic!(
                            "derive_active_path: variant {} at '{}' out of range ({} children)",
                            v,
                            current,
                            k.len()
                        );
                    }
                    current = k[(v - 1) as usize].clone();
                    path.push(current.clone());
                }
            }
        }
        path
    }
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
    /// Structure-only view of the nodes `grow()` created, held for post-grow
    /// `chat()`/`branch()` to walk up from a target to its ancestor chain when
    /// filtering the tracked bvcv to the nodes relevant to that target.
    ///
    /// This is tree *structure*, not navigation state — it never holds bvcv values.
    pub created_tree: CreatedTree,
}

impl BranchCtx {
    pub fn new(conversation_id: String) -> Self {
        Self {
            conversation_id,
            label_to_id: HashMap::new(),
            id_to_label: HashMap::new(),
            application_id: None,
            created_tree: CreatedTree::new(),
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
                    "label '{}' not found in tree (available: {:?}) — the label was \
                     never registered during grow(). Note that post-grow chat()/branch() \
                     do NOT register the nodes they create, so a label created by a \
                     previous post-grow op cannot be targeted; declare it in the TreeSpec \
                     and grow it instead",
                    label,
                    self.label_to_id.keys().collect::<Vec<_>>()
                )
            })
    }
}

// ── TreeSpec ───────────────────────────────────────────────────────────

/// A single navigation operation captured from switch_sibling.
///
/// Captured during spec construction so that navigation state can be
/// replayed during grow() instead of relying on the final spec_bvcv.
#[derive(Clone, Debug)]
pub struct NavOp {
    /// The target label (without $ prefix) that was switched to.
    pub target: String,
    /// The variant index that was set.
    pub variant: i64,
}

/// A single step in a tree specification.
///
/// Steps are executed in declaration order, so a branch can reference
/// a label created by a preceding chat (and vice versa).
#[derive(Clone, Debug)]
pub enum TreeStep {
    /// Branch off the node identified by `target_label` (the assy message being branched from).
    Branch {
        target_label: String,
        nodes: Vec<TreeNode>,
    },
    /// Send a chat message rooted at the node identified by `target_label`.
    Chat {
        target_label: String,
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
    /// Captured navigation operations from switch_sibling calls during spec
    /// construction. Replayed during grow() to rebuild navigation state incrementally.
    pub navigation_ops: Vec<NavOp>,
}

impl TreeSpec {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            root_messages: Vec::new(),
            edit: None,
            steps: Vec::new(),
            application_id: None,
            // Captured navigation operations — empty until switch_sibling is called.
            navigation_ops: Vec::new(),
        }
    }

    /// Set the application ID for this conversation.
    pub fn application_id(mut self, id: impl Into<String>) -> Self {
        self.application_id = Some(id.into());
        self
    }

    // ── Spec lifecycle ─────────────────────────────────────────────────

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

    /// Add a branch off the node labeled `target_label`.
    ///
    /// The closure builds a single branch (assistant message only;
    /// the branch API creates only an assistant message, not a user+assy pair)
    /// and declares exactly ONE assistant — declaring more panics at
    /// spec-construction time. Multiple separate `.branch()` calls with the
    /// same target (with a `switch_sibling()` between them to re-view the
    /// target) produce siblings.
    /// Use `.name("label")` on the builder to set an explicit label
    /// on the assistant node.
    pub fn branch<F>(mut self, target_label: impl Into<String>, f: F) -> Self
    where
        F: FnOnce(&mut BranchBuilder),
    {
        let mut builder = BranchBuilder::new();
        f(&mut builder);
        let (nodes, name) = builder.into_nodes();
        let resolved_target = resolve_label(&target_label.into()).to_string();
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
        self.steps.push(TreeStep::Branch { target_label: resolved_target, nodes });
        self
    }

    /// Send a chat message rooted at the node labeled `target_label`.
    ///
    /// Useful for testing navigation divergence: the caller sets
    /// `branch_viewed_child_variant` to a stale sibling, then calls `.chat()`
    /// with the *intended* target.
    /// Without the `parent_id` fix the message will go to the wrong parent.
    ///
    /// An optional closure builds the chat context. Use `.name_user("label")`
    /// to label the user message (for later `.edit()` lookup) and `.name("label")`
    /// to label the assistant auto-reply (for later `.branch()` lookup).
    pub fn chat(mut self, target_label: impl Into<String>, message: impl Into<String>, f: impl FnOnce(&mut ChatBuilder) -> ChatCtx) -> Self {
        let mut builder = ChatBuilder::new();
        builder.ctx.message = message.into();
        let ctx = f(&mut builder);
        let resolved_target = resolve_label(&target_label.into()).to_string();
        self.steps.push(TreeStep::Chat { target_label: resolved_target, ctx });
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
    /// `message_label` names a member of a sibling group (the message whose
    /// visibility you are toggling); its parent is the branching point.
    /// `variant` is the 1-indexed sibling to view within that group.
    ///
    /// Captures a `NavOp` for replay during [`ForestGrow::grow`], which sets
    /// `bvcv[parent] = variant`. Navigation state only — does not touch the
    /// structural [`CreatedTree`] and, per P1, is never written to the DB.
    ///
    /// Returns `Self` (by value) for chaining.
    ///
    /// Panics with clear messages for:
    /// - unlabeled branch (all branches must have explicit `.name()`)
    pub fn switch_sibling(mut self, message_label: impl Into<String>, variant: i64) -> Self {
        let label = message_label.into();
        let bare = resolve_label(&label);

        // Capture this navigation operation for replay during grow(). The bvcv key
        // (parent of the target) is derived at replay from the live CreatedTree.
        self.navigation_ops.push(NavOp {
            target: bare.to_string(),
            variant,
        });

        // Emit Navigate step so grow() can process visibility gate.
        self.steps.push(TreeStep::Navigate);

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
    ///
    /// A branch step supports exactly ONE assistant per target. After the
    /// first node is created the viewed child moves to the new sibling, so a
    /// second node at the same target would be off-path and the backend
    /// would reject it with a confusing error. Declaring a second node is
    /// therefore a spec-construction error and panics immediately. To branch
    /// twice at the same target, issue two separate `branch()` calls with a
    /// `switch_sibling()` between them (re-viewing the target first).
    pub fn assy(&mut self, content: impl Into<String>) -> &mut Self {
        if !self.nodes.is_empty() {
            panic!(
                "branch supports a single assistant per target; \
                 to branch twice at the same target, issue two separate branch() calls \
                 with a switch_sibling() between them"
            );
        }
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
