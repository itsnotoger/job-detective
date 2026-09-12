//! In-memory tree declaration for branching conversation tests.
//!
//! Provides [`TreeSpec`] for declaratively describing a conversation tree,
//! [`TreeNode`] for node types, and [`BranchCtx`] for per-conversation
//! label-to-UUID tracking.

use std::collections::HashMap;

/// Implicit root user node (no parent, top of tree).
pub const ROOT_USER: &str = "$root_user";
/// Implicit root assistant node (child of root_user, variant=1).
pub const ROOT_ASSISTANT: &str = "$root_assistant";

/// Require the `$` prefix on a label and return it unchanged.
///
/// The `$` prefix signals that this string is a node reference, not
/// arbitrary text. It is required — bare labels are rejected with a
/// panic, so node references are always visible at call sites. The label
/// is returned as-is (the prefix is never stripped).
pub fn require_label_prefix(label: &str) -> &str {
    if !label.starts_with('$') {
        panic!(
            "label '{}' must start with '$' to signal a node reference (e.g. '$root_assistant')",
            label
        )
    }
    label
}

/// Require that message content does NOT start with `$`.
///
/// A leading `$` signals a node label, so content that starts with one is
/// ambiguous between "label" and "text" and is rejected with a panic.
/// Content is returned unchanged.
pub fn require_content_not_label(content: &str) -> &str {
    if content.starts_with('$') {
        panic!(
            "message content '{}' must not start with '$' (that signals a node label, not text)",
            content
        )
    }
    content
}

/// Delete semantics for the `.delete` spec step.
#[derive(Clone, Copy, Debug)]
pub enum DeleteMode {
    /// Delete the target and its entire descendant subtree. The parent's
    /// surviving children repack to dense 1..M and the view clamps to a
    /// survivor.
    Single,
    /// Delete the target's whole sibling set (every child of the target's
    /// parent) and all of their descendant subtrees. The parent's (empty)
    /// survivor set means the parent becomes a leaf.
    SiblingSet,
}

/// Arguments for the `.branch` spec step.
#[derive(Clone, Debug)]
pub struct BranchOp<'a> {
    /// Node to branch from (must be on the active path at this step).
    pub target: &'a str,
    /// Label for the new assistant sibling; `""` auto-labels at grow time.
    pub assy: &'a str,
    /// Content of the new assistant message.
    pub content: &'a str,
}

/// Arguments for the `.chat` spec step.
#[derive(Clone, Debug)]
pub struct ChatOp<'a> {
    /// Node to chat with (must be on the active path at this step).
    pub target: &'a str,
    /// Content of the user message.
    pub message: &'a str,
    /// Label for the created user message; `""` auto-labels at grow time.
    pub user: &'a str,
    /// Label for the assistant auto-reply; `""` auto-labels at grow time.
    pub assy: &'a str,
    /// The enabled tool NAMES sent with this chat request. The frontend
    /// ALWAYS sends the list (empty when none — it is a global enabled set,
    /// sent "dense in" like bvcv), so the testkit mirrors that: this field is
    /// sent on every chat POST, empty `[]` by default (byte-identical
    /// observable behavior to the no-tool path — the backend treats `[]` and
    /// absent as "no tools").
    pub tools: Vec<String>,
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
/// Children are stored as (label, variant) pairs; a node's variant is
/// assigned at `add` time (max sibling variant + 1) and repacked after subtree
/// deletes, so the mirror stays exact after deletes. This holds tree
/// *structure* (parent/children/variants), never navigation state (bvcv); the
/// active path is *derived* from this plus the tracked bvcv, never the reverse.
#[derive(Clone, Default)]
pub struct CreatedTree {
    parent_of: HashMap<String, String>,
    children: HashMap<String, Vec<(String, i64)>>,
}

impl CreatedTree {
    /// Record a newly created child under its parent, assigning it
    /// `variant = max(existing sibling variants) + 1`.
    pub fn add(&mut self, child: &str, parent: &str) {
        self.parent_of.insert(child.to_string(), parent.to_string());
        let siblings = self.children.entry(parent.to_string()).or_default();
        let variant = siblings.iter().map(|(_, v)| *v).max().unwrap_or(0) + 1;
        siblings.push((child.to_string(), variant));
    }

    /// The parent of a node, if it has one (root_user has none).
    pub fn parent_of(&self, child: &str) -> Option<&String> {
        self.parent_of.get(child)
    }

    /// The (label, variant) children of a node, in the order recorded.
    pub fn children_of(&self, parent: &str) -> Option<&Vec<(String, i64)>> {
        self.children.get(parent)
    }

    /// The set of nodes with ≥1 child — the keys of the children map.
    ///
    /// A key exists iff the node has at least one child: [`add`] creates the
    /// entry together with the first child, and [`remove_subtree`] drops the
    /// entry when the last child is removed (and
    /// [`restructure_after_delete`] drops the parent's entry when its last
    /// child is deleted, so a parent whose whole child set is removed becomes
    /// a leaf with no entry).
    /// This is the structural, role-free oracle of the dense bvcv contract:
    /// after every edit op, the backend response's key set must be exactly
    /// this set.
    pub fn nodes_with_children(&self) -> impl Iterator<Item = &String> + '_ {
        self.children.keys()
    }

    /// Remove a node and everything below it from the mirror.
    pub fn remove_subtree(&mut self, child: &str) {
        if let Some(parent) = self.parent_of.remove(child) {
            if let Some(siblings) = self.children.get_mut(&parent) {
                siblings.retain(|(label, _)| label != child);
                if siblings.is_empty() {
                    self.children.remove(&parent);
                }
            }
        }
        // Recurse into the removed node's own children.
        let own: Vec<String> = self
            .children
            .get(child)
            .cloned()
            .map(|kids| kids.into_iter().map(|(label, _)| label).collect())
            .unwrap_or_default();
        self.children.remove(child);
        for grandchild in own {
            self.remove_subtree(&grandchild);
        }
    }

    /// Restructure the mirror after a backend delete, mirroring the
    /// backend's subtree delete (verified against the handler): S = {target}
    /// (single mode) or all children of the target's parent P (sibling-set
    /// mode; a root target degenerates to S = [target]). Each top-level
    /// member of S and its entire descendant subtree is removed
    /// (`remove_subtree`); P's surviving children are then repacked to dense
    /// 1..M in variant order. This requires the complete mirror (every
    /// created node is labeled and tracked).
    pub fn restructure_after_delete(&mut self, target: &str, sibling_set: bool) {
        let Some(parent) = self.parent_of.get(target).cloned() else {
            // Root target: only a root LEAF is deletable (the backend rejects a
            // root with children). Drop it and its (empty) subtree.
            self.remove_subtree(target);
            return;
        };

        // Top-level delete set: the target (single) or all of P's children
        // (sibling-set). Each is a child of P.
        let siblings: Vec<(String, i64)> = self
            .children
            .get(&parent)
            .cloned()
            .expect("delete target's parent must have children in the mirror");
        let top_set: Vec<String> = if sibling_set {
            siblings.iter().map(|(l, _)| l.clone()).collect()
        } else {
            siblings.iter().filter(|(l, _)| l == target).map(|(l, _)| l.clone()).collect()
        };

        // Subtree-delete: remove each top-level member and everything below it.
        for member in &top_set {
            self.remove_subtree(member);
        }

        // Repack P's surviving children to dense 1..M in variant order.
        if let Some(survivors) = self.children.get_mut(&parent) {
            survivors.sort_by_key(|(_, v)| *v);
            for (i, entry) in survivors.iter_mut().enumerate() {
                entry.1 = (i as i64) + 1;
            }
            if survivors.is_empty() {
                self.children.remove(&parent);
            }
        }
    }

    /// Derive the viewed (active) path from tracked bvcv, walking root→leaf.
    ///
    /// At every node with children, pick the child whose variant equals
    /// `bvcv[node]` — direct index, no default. The tracked bvcv is dense:
    /// every node with ≥1 child carries an entry (including `=1`),
    /// wholesale-replaced from each backend response — so a node with
    /// children but no entry is a bvcv contract violation, and this panics
    /// loudly. A present entry with no matching child is stale navigation:
    /// a prior delete removed the subtree beneath this node and the view
    /// now points at a variant that no longer exists. This also panics
    /// instead of guessing — the fix is to add a `.switch_sibling` step
    /// that navigates to a live sibling before the operation that needs
    /// the target.
    pub fn derive_active_path(&self, bvcv: &HashMap<String, i64>) -> Vec<String> {
        let mut path = vec![ROOT_USER.to_string()];
        let mut current = ROOT_USER.to_string();
        loop {
            let Some(kids) = self.children.get(&current) else {
                break;
            };
            if kids.is_empty() {
                break;
            }
            let Some(&v) = bvcv.get(&current) else {
                let variants: Vec<i64> = kids.iter().map(|(_, variant)| *variant).collect();
                panic!(
                    "derive_active_path: node '{}' has children (variants: {:?}) but no \
                     tracked bvcv entry. The tracked bvcv is dense — every node with \
                     ≥1 child carries an entry, wholesale-replaced from each backend \
                     response — so a missing entry is a bvcv contract violation.",
                    current, variants
                );
            };
            match kids.iter().find(|(_, variant)| *variant == v) {
                Some((child, _)) => {
                    current = child.clone();
                    path.push(current.clone());
                }
                None => {
                    let available: Vec<i64> = kids.iter().map(|(_, variant)| *variant).collect();
                    panic!(
                        "derive_active_path: bvcv['{}'] = {} matches no child (available variants: {:?}). \
                         Stale navigation — a prior delete removed the subtree beneath '{}'. \
                         Add a .switch_sibling('$<sibling>', <variant>) step to navigate to a live sibling \
                         before the operation that targets the current path.",
                        current, v, available, current
                    );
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
    /// Labels are stored as-is: callers pass `$`-prefixed labels (e.g.
    /// `"$root_user"`), and both maps are keyed by the same prefixed form —
    /// `label_to_id` maps the prefixed label to the UUID, `id_to_label`
    /// maps the UUID back to the prefixed label. There is no auto-prepend
    /// and no bare-key duplicate.
    pub fn register(&mut self, label: impl Into<String>, id: impl Into<String>) {
        let label = label.into();
        let id = id.into();
        self.label_to_id.insert(label.clone(), id.clone());
        self.id_to_label.insert(id, label);
    }

    /// Look up a node ID by label.
    pub fn node_id(&self, label: &str) -> Option<&String> {
        self.label_to_id.get(label)
    }


    /// Resolve a label to its ID, or panic with a helpful message.
    ///
    /// Requires `$` prefix (e.g. `$root_assistant`) to signal a node
    /// reference — a missing prefix is an authoring error and panics. The
    /// `$`-prefixed label is used directly as the lookup key — [`register`]
    /// stores labels as-is.
    pub fn require_id(&self, label: &str) -> String {
        require_label_prefix(label);
        self.label_to_id
            .get(label)
            .cloned()
            .unwrap_or_else(|| {
                panic!(
                    "label '{}' not found in tree (available: {:?}) — the label was \
                     never registered during grow(). Declare it in the TreeSpec \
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
    /// The target label (with $ prefix, e.g. `$root_assistant`) that was switched to.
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
    /// Edit the content of the node identified by `target_label` (PUT, public API).
    Edit {
        target_label: String,
        new_content: String,
    },
    /// Delete the node identified by `target_label` (DELETE, public API).
    /// `sibling_set = true` deletes the target's whole sibling set (every child
    /// of the target's parent) and each member's descendant subtree
    /// (subtree delete); `false` deletes only the target and its descendant
    /// subtree. In both cases the parent's surviving children repack to dense
    /// 1..M and the view clamps to a survivor.
    Delete {
        target_label: String,
        sibling_set: bool,
    },
    /// Fork the visible conversation path at the node identified by
    /// `target_label` into a new conversation named `name` (POST /fork,
    /// public API). The forked conversation is an assertion target only;
    /// grow continues against the original conversation.
    Fork {
        target_label: String,
        name: String,
    },
    /// A *rejected* edit attempt: grow sends the same PUT a positive
    /// `Edit` step would (same payload) and asserts the backend responds
    /// 400 with an error message containing `expected_error`. The attempt
    /// leaves no trace (no bvcv sync, no restructure, no refetch) and grow
    /// continues.
    ExpectEditRejected {
        target_label: String,
        new_content: String,
        expected_error: String,
    },
    /// A *rejected* delete attempt: grow sends the same DELETE a positive
    /// `Delete` step would (same payload, `sibling_set` included) and
    /// asserts the backend responds 400 with an error message containing
    /// `expected_error`. No trace, grow continues.
    ExpectDeleteRejected {
        target_label: String,
        sibling_set: bool,
        expected_error: String,
    },
    /// A *rejected* fork attempt: grow sends the same POST /fork a positive
    /// `Fork` step would (same payload) and asserts the backend responds
    /// 400 with an error message containing `expected_error`. No
    /// conversation is created on rejection; no trace, grow continues.
    ExpectForkRejected {
        target_label: String,
        expected_error: String,
    },
    /// A *rejected* chat attempt: grow sends the same POST / a positive
    /// `Chat` step would (same payload) and asserts the backend responds
    /// 400 with an error message containing `expected_error`. No trace,
    /// grow continues.
    ExpectChatRejected {
        target_label: String,
        message: String,
        expected_error: String,
    },
    /// A *rejected* branch attempt: grow sends the same
    /// POST /conversations/{id}/branch a positive `Branch` step would
    /// (same payload) and asserts the backend responds 400 with an error
    /// message containing `expected_error`. No trace, grow continues.
    ExpectBranchRejected {
        target_label: String,
        expected_error: String,
    },
    /// Client-side navigation to a sibling (emitted by `switch_sibling`).
    /// No HTTP call: during grow it updates exactly one entry of the tracked
    /// dense bvcv (the target's parent → the new variant).
    Navigate,
}

/// Declarative conversation tree specification.
///
/// Built via builder methods (`root_user`, `root_assy`, `edit`, `branch`,
/// `chat`, `delete`, `fork`, `expect_edit_rejected`, `expect_delete_rejected`,
/// `expect_fork_rejected`, `expect_chat_rejected`, `expect_branch_rejected`,
/// `switch_sibling`), then grown into a
/// [`BranchCtx`] via [`Forest::grow`].
///
/// Steps are executed in declaration order, enabling branches that depend
/// on chat-created labels and vice versa. Every operation a frontend user
/// performs — edit, delete, fork, navigation, *rejected* attempts — is a
/// step, so the spec is the complete operation history of the conversation.
///
/// # Example
/// ```ignore
/// let spec = TreeSpec::new("MyConversation")
///     .application_id("app-001")
///     .root_user("hello")
///     .root_assy("mock: hello")
///     .edit("$root_user", "edited hello")
///     .branch(BranchOp {
///         target: "$root_assistant",
///         assy: "$alt",
///         content: "mock: edited hello",
///     });
/// ```
#[derive(Clone)]
pub struct TreeSpec {
    pub name: String,
    /// Root messages: [user_node, assistant_node]
    pub root_messages: Vec<TreeNode>,
    /// Ordered steps: branches, chats, edits, deletes, forks, and navigations
    /// interleaved in declaration order.
    pub steps: Vec<TreeStep>,
    /// Application ID for this conversation.
    pub application_id: Option<String>,
    /// The enabled tool NAMES for the conversation-creating (root) chat.
    /// Sent "dense in" on the root chat POST — the frontend ALWAYS sends the
    /// enabled list, empty `[]` when none, so default empty is byte-identical
    /// to the no-tool path. The mock native branch is driven by a
    /// `[MOCK_NATIVE_TOOL]` marker in the conversation's FIRST (root) user
    /// message plus a non-empty enabled set.
    pub root_tools: Vec<String>,
    /// Captured navigation operations from switch_sibling calls during spec
    /// construction. Replayed during grow() to rebuild navigation state incrementally.
    pub navigation_ops: Vec<NavOp>,
}

impl TreeSpec {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            root_messages: Vec::new(),
            steps: Vec::new(),
            application_id: None,
            // Enabled tool set for the root chat — empty (no tools) by default.
            root_tools: Vec::new(),
            // Captured navigation operations — empty until switch_sibling is called.
            navigation_ops: Vec::new(),
        }
    }

    /// Set the application ID for this conversation.
    pub fn application_id(mut self, id: impl Into<String>) -> Self {
        self.application_id = Some(id.into());
        self
    }

    /// Set the enabled tool NAMES for the conversation-creating (root) chat.
    ///
    /// Mirrors the frontend's global enabled set, which is ALWAYS sent on a
    /// chat request (empty list when none). Passing an empty iterator is
    /// equivalent to omitting it (byte-identical observable behavior). The
    /// mock provider's native tool-calling branch fires when the conversation's
    /// FIRST (root) user message contains `[MOCK_NATIVE_TOOL]` AND the enabled
    /// set is non-empty — so this is the testkit's seam for exercising the
    /// native tool loop (plan 0041).
    pub fn root_tools(mut self, tools: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.root_tools = tools.into_iter().map(|t| t.into()).collect();
        self
    }

    // ── Spec lifecycle ─────────────────────────────────────────────────

    /// Edit the content of the node labeled `label` (replayed as a public-API
    /// PUT during grow).
    ///
    /// `label` must reference a node created by an earlier spec step (e.g.
    /// `"$root_user"`). The target must be on the active (viewed) path at
    /// that point — grow panics pre-HTTP otherwise; navigate with
    /// `.switch_sibling` first if it is not.
    pub fn edit(mut self, label: impl Into<String>, new_content: impl Into<String>) -> Self {
        let new_content = new_content.into();
        require_content_not_label(&new_content);
        self.steps.push(TreeStep::Edit {
            target_label: require_label_prefix(&label.into()).to_string(),
            new_content,
        });
        self
    }

    /// Delete the node labeled `label` (replayed as a public-API DELETE
    /// during grow). The target must be VISIBLE at that point — on the
    /// active path, or a sibling of an on-path node (the backend imposes no
    /// path check on delete targets; a frontend user can delete any visible
    /// message). grow panics pre-HTTP otherwise.
    ///
    /// `mode` selects the delete semantics ([`DeleteMode::Single`]: the target
    /// and its entire descendant subtree; [`DeleteMode::SiblingSet`]: the
    /// target's whole sibling set and all of their descendant subtrees). In
    /// both cases the parent's surviving children repack to dense 1..M and the
    /// view clamps to a survivor. The target does NOT have to be the viewed
    /// sibling in either mode.
    pub fn delete(mut self, label: impl Into<String>, mode: DeleteMode) -> Self {
        self.steps.push(TreeStep::Delete {
            target_label: require_label_prefix(&label.into()).to_string(),
            sibling_set: matches!(mode, DeleteMode::SiblingSet),
        });
        self
    }

    /// Fork the visible conversation path at the node labeled `label` into a
    /// new conversation named `name` (replayed as a public-API POST /fork
    /// during grow).
    ///
    /// The forking point must be on the viewed path (not necessarily the
    /// leaf) — else the backend 400s. The forked conversation is a linear
    /// clone of root→forking point with fresh UUIDs (all variant 1) whose
    /// dense bvcv is the clone's all-1s map (every clone node except the
    /// last → 1), and is registered under `name` for assertions; grow
    /// continues against the original conversation (the fork persists the
    /// sent dense bvcv onto the source).
    pub fn fork(mut self, label: impl Into<String>, name: impl Into<String>) -> Self {
        self.steps.push(TreeStep::Fork {
            target_label: require_label_prefix(&label.into()).to_string(),
            name: name.into(),
        });
        self
    }

    /// Record a *rejected* edit attempt on the node labeled `label`.
    ///
    /// During grow the testkit sends the exact PUT a positive `.edit` step
    /// would (same bvcv payload) and asserts the backend rejects it with a
    /// 400 whose body contains `expected_error`. The attempt is what a
    /// frontend user could make (visibility-gated, like `.delete`) but it
    /// leaves no trace: no bvcv sync, no restructure, no refetch, no label
    /// registration — grow continues against the unchanged tree.
    pub fn expect_edit_rejected(
        mut self,
        label: impl Into<String>,
        new_content: impl Into<String>,
        expected_error: impl Into<String>,
    ) -> Self {
        let new_content = new_content.into();
        require_content_not_label(&new_content);
        self.steps.push(TreeStep::ExpectEditRejected {
            target_label: require_label_prefix(&label.into()).to_string(),
            new_content,
            expected_error: expected_error.into(),
        });
        self
    }

    /// Record a *rejected* delete attempt on the node labeled `label` with
    /// the given [`DeleteMode`] semantics.
    ///
    /// During grow the testkit sends the exact DELETE a positive `.delete`
    /// step would (same bvcv payload, `delete_sibling_set` field included)
    /// and asserts the backend rejects it with a 400 whose body contains
    /// `expected_error`. No trace; grow continues.
    pub fn expect_delete_rejected(
        mut self,
        label: impl Into<String>,
        mode: DeleteMode,
        expected_error: impl Into<String>,
    ) -> Self {
        self.steps.push(TreeStep::ExpectDeleteRejected {
            target_label: require_label_prefix(&label.into()).to_string(),
            sibling_set: matches!(mode, DeleteMode::SiblingSet),
            expected_error: expected_error.into(),
        });
        self
    }

    /// Record a *rejected* fork attempt at the node labeled `label`.
    ///
    /// During grow the testkit sends the exact POST /fork a positive `.fork`
    /// step would (same bvcv payload) and asserts the backend rejects it
    /// with a 400 whose body contains `expected_error`. No conversation is
    /// created on rejection; no trace; grow continues.
    pub fn expect_fork_rejected(
        mut self,
        label: impl Into<String>,
        expected_error: impl Into<String>,
    ) -> Self {
        self.steps.push(TreeStep::ExpectForkRejected {
            target_label: require_label_prefix(&label.into()).to_string(),
            expected_error: expected_error.into(),
        });
        self
    }

    /// Record a *rejected* chat attempt on the node labeled `label`.
    ///
    /// During grow the testkit sends the exact POST / a positive `.chat`
    /// step would (same bvcv payload, same `message`) and asserts the
    /// backend rejects it with a 400 whose body contains `expected_error`.
    /// The attempt is what a frontend user could make (visibility-gated,
    /// like `.delete`) but it leaves no trace: no bvcv sync, no label
    /// registration, no tree add — grow continues against the unchanged
    /// tree.
    pub fn expect_chat_rejected(
        mut self,
        label: impl Into<String>,
        message: impl Into<String>,
        expected_error: impl Into<String>,
    ) -> Self {
        let message = message.into();
        require_content_not_label(&message);
        self.steps.push(TreeStep::ExpectChatRejected {
            target_label: require_label_prefix(&label.into()).to_string(),
            message,
            expected_error: expected_error.into(),
        });
        self
    }

    /// Record a *rejected* branch attempt on the node labeled `label`.
    ///
    /// During grow the testkit sends the exact POST /conversations/{id}/branch
    /// a positive `.branch` step would (same bvcv payload) and asserts the
    /// backend rejects it with a 400 whose body contains `expected_error`.
    /// The attempt leaves no trace: no bvcv sync, no label registration, no
    /// tree add — grow continues against the unchanged tree.
    pub fn expect_branch_rejected(
        mut self,
        label: impl Into<String>,
        expected_error: impl Into<String>,
    ) -> Self {
        self.steps.push(TreeStep::ExpectBranchRejected {
            target_label: require_label_prefix(&label.into()).to_string(),
            expected_error: expected_error.into(),
        });
        self
    }

    /// Set the root user message.
    ///
    /// Auto-registers the label `"$root_user"` when the tree is grown.
    pub fn root_user(mut self, content: impl Into<String>) -> Self {
        let content = content.into();
        require_content_not_label(&content);
        self.root_messages.push(TreeNode::User {
            content,
            label: None,
        });
        self
    }

    /// Set the root assistant message.
    ///
    /// Auto-registers the label `"$root_assistant"` when the tree is grown.
    pub fn root_assy(mut self, content: impl Into<String>) -> Self {
        let content = content.into();
        require_content_not_label(&content);
        self.root_messages.push(TreeNode::Assy {
            content,
            label: None,
        });
        self
    }

    /// Add a branch off the node labeled `op.target`.
    ///
    /// A branch declares exactly ONE assistant sibling of the target
    /// (the branch API creates only an assistant message, not a user+assy
    /// pair). `op.assy` names the new assistant node for later steps —
    /// pass `""` to auto-label it at grow time (`{target}_branch_{i}`).
    /// Multiple separate `.branch()` calls with the same target (with a
    /// `switch_sibling()` between them to re-view the target) produce
    /// siblings.
    pub fn branch(mut self, op: BranchOp<'_>) -> Self {
        require_content_not_label(op.content);
        let node = TreeNode::Assy {
            content: op.content.to_string(),
            label: if op.assy.is_empty() {
                None
            } else {
                Some(require_label_prefix(op.assy).to_string())
            },
        };
        let resolved_target = require_label_prefix(op.target).to_string();
        self.steps.push(TreeStep::Branch {
            target_label: resolved_target,
            nodes: vec![node],
        });
        self
    }

    /// Send a chat message rooted at the node labeled `op.target`.
    ///
    /// Useful for testing navigation divergence: the caller sets
    /// `branch_viewed_child_variant` to a stale sibling, then calls `.chat()`
    /// with the *intended* target.
    /// Without the `parent_id` fix the message will go to the wrong parent.
    ///
    /// `op.user` names the created user message (for later `.edit()` lookup)
    /// and `op.assy` names the assistant auto-reply (for later `.branch()`
    /// lookup); pass `""` for either to auto-label at grow time
    /// (`{target}_chat_{n}_user` / `{target}_chat_{n}_assy`).
    pub fn chat(mut self, op: ChatOp<'_>) -> Self {
        require_content_not_label(op.message);
        let ctx = ChatCtx {
            message: op.message.to_string(),
            user_label: if op.user.is_empty() {
                None
            } else {
                Some(require_label_prefix(op.user).to_string())
            },
            assy_label: if op.assy.is_empty() {
                None
            } else {
                Some(require_label_prefix(op.assy).to_string())
            },
            // Always sent (empty `[]` when none) — mirrors the frontend's
            // global enabled set, which is dense-in on every chat request.
            tools: op.tools.clone(),
        };
        let resolved_target = require_label_prefix(op.target).to_string();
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
    /// Panics at spec time only if `message_label` lacks the `$` prefix
    /// ([`require_label_prefix`]); the visibility and variant gates run at
    /// replay time in `grow()`.
    pub fn switch_sibling(mut self, message_label: impl Into<String>, variant: i64) -> Self {
        let target = require_label_prefix(&message_label.into()).to_string();

        // Capture this navigation operation for replay during grow(). The bvcv key
        // (parent of the target) is derived at replay from the live CreatedTree.
        self.navigation_ops.push(NavOp {
            target,
            variant,
        });

        // Emit Navigate step so grow() can process visibility gate.
        self.steps.push(TreeStep::Navigate);

        self
    }

}


/// Context for a chat step: labeled user message + labeled auto-reply.
#[derive(Clone, Debug, serde::Serialize)]
pub struct ChatCtx {
    pub message: String,
    pub user_label: Option<String>,
    pub assy_label: Option<String>,
    /// Enabled tool names sent with the chat request (always sent, `[]` when
    /// none — mirrors the frontend's global enabled set).
    pub tools: Vec<String>,
}
