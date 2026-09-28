use super::tree_spec::ROOT_USER;
use std::collections::HashMap;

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
    /// The set of node labels that are turn user (U) nodes — the ONLY nodes
    /// that carry a dense bvcv entry (plan 0050: bvcv keys are exactly the U
    /// nodes with ≥1 child; run-internal nodes have one forced child and
    /// never branch).
    user_nodes: std::collections::HashSet<String>,
    /// The set of node labels that are synthetic run-boundary notices (role
    /// `synthetic`): the 0089 insight kind notice (creation flow) and the 0043
    /// staleness notice (chat flow). Both persist with `run_id NULL` — a
    /// run-boundary node, NOT a run member — and the run head hangs OFF the
    /// notice (the first non-synthetic, non-U node below the U). Tracking this
    /// set lets [`run_anchor`](super::forest_grow::run_anchor) resolve the real
    /// run head by skipping the notice rather than returning it.
    synthetic_nodes: std::collections::HashSet<String>,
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

    /// Mark a node as a turn user (U) node (plan 0050). U nodes are the only
    /// nodes that carry a dense bvcv entry; this is what narrows
    /// [`nodes_with_children`] to the U-key rule and switches
    /// [`derive_active_path`] to the U-key / unique-child two-case step.
    pub fn mark_user(&mut self, node: &str) {
        self.user_nodes.insert(node.to_string());
    }

    /// Whether a node is a turn user (U) node.
    pub fn is_user(&self, node: &str) -> bool {
        self.user_nodes.contains(node)
    }

    /// Mark a node as a synthetic run-boundary notice (role `synthetic`).
    /// See [`synthetic_nodes`](CreatedTree::synthetic_nodes).
    pub fn mark_synthetic(&mut self, node: &str) {
        self.synthetic_nodes.insert(node.to_string());
    }

    /// Whether a node is a synthetic run-boundary notice.
    pub fn is_synthetic(&self, node: &str) -> bool {
        self.synthetic_nodes.contains(node)
    }

    /// The (label, variant) children of a node, in the order recorded.
    pub fn children_of(&self, parent: &str) -> Option<&Vec<(String, i64)>> {
        self.children.get(parent)
    }

    /// The set of U (role=user) nodes with ≥1 child — the keys of the dense
    /// bvcv contract (plan 0050).
    ///
    /// A U node carries a bvcv entry iff it has at least one child (a run).
    /// [`add`] creates the children entry together with the first child, and
    /// [`remove_subtree`] / [`restructure_after_delete`] drop it when the last
    /// child is removed (and drop the U mark with the node), so a U node whose
    /// whole child set is removed becomes a leaf with no entry. Run-internal
    /// (non-U) nodes are EXCLUDED even though they have a child: their child
    /// is a forced linear successor, never a branch point. This is the
    /// structural, role-aware oracle of the dense bvcv contract: after every
    /// edit op, the backend response's key set must be exactly this set.
    pub fn nodes_with_children(&self) -> impl Iterator<Item = &String> + '_ {
        self.children
            .keys()
            .filter(|node| self.user_nodes.contains(*node))
    }

    /// Remove a node and everything below it from the mirror.
    pub fn remove_subtree(&mut self, child: &str) {
        // Drop the node's U mark (if any) — a removed U node can no longer
        // carry a bvcv entry.
        self.user_nodes.remove(child);
        // Drop the node's synthetic-notice mark (if any) — a removed notice is
        // no longer a run-boundary node in the mirror.
        self.synthetic_nodes.remove(child);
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
    /// backend's subtree delete (verified against the handler).
    ///
    /// The delete's top-level set and repack anchor depend on whether the
    /// target is a run member (plan 0050):
    /// - **Run member** (`run_member == true`): the backend's runs route
    ///   deletes the whole run. Walk up to the run's U node; the head (the
    ///   run member directly below the U) is the top-level set in single mode,
    ///   and all of the U node's children (every sibling run) in sibling-set
    ///   mode. The repack anchor is the U node.
    /// - **U node** (`run_member == false`): the messages-route delete — the
    ///   target's parent P is the repack anchor; top-level set is {target}
    ///   (single) or all of P's children (sibling-set; a root target
    ///   degenerates to [target]).
    ///
    /// In every case each top-level member and its entire descendant subtree
    /// is removed (`remove_subtree`), then the anchor's surviving children are
    /// repacked to dense 1..M in variant order. This requires the complete
    /// mirror (every created node is labeled and tracked).
    pub fn restructure_after_delete(&mut self, target: &str, sibling_set: bool, run_member: bool) {
        // Resolve (anchor, top_set). `anchor` is the parent whose surviving
        // children get repacked; `top_set` is the set of top-level nodes (each
        // a child of `anchor`) to remove, with their subtrees.
        let (anchor, top_set): (String, Vec<String>) = if run_member {
            // Run-member delete (runs route): anchor = the run's U node. Walk
            // up from the target until the parent is a U node; `head` is then
            // the run head (the run member directly below the U).
            let mut head = target.to_string();
            loop {
                let parent = self
                    .parent_of
                    .get(&head)
                    .cloned()
                    .unwrap_or_else(|| {
                        panic!(
                            "run member '{target}' has no parent in the mirror — cannot \
                             resolve its run anchor (a U node is not a run member)"
                        )
                    });
                if self.is_user(&parent) {
                    break;
                }
                head = parent;
            }
            // `head` is the run head (directly below the U); its parent is the
            // U node — the repack anchor and the sibling-set root.
            let anchor = self
                .parent_of
                .get(&head)
                .cloned()
                .expect("run head's parent (the U node) must be in the mirror");
            let siblings: Vec<(String, i64)> = self
                .children
                .get(&anchor)
                .cloned()
                .expect("run's U node must have children in the mirror");
            let top_set = if sibling_set {
                siblings.iter().map(|(l, _)| l.clone()).collect()
            } else {
                vec![head]
            };
            (anchor, top_set)
        } else {
            // U-node delete (messages route): the target's parent P is the
            // anchor. A root target (no parent) degenerates to a lone
            // remove_subtree (only a root LEAF is deletable — the backend
            // rejects a root with children).
            let parent = match self.parent_of.get(target).cloned() {
                Some(p) => p,
                None => {
                    self.remove_subtree(target);
                    return;
                }
            };
            let siblings: Vec<(String, i64)> = self
                .children
                .get(&parent)
                .cloned()
                .expect("delete target's parent must have children in the mirror");
            let top_set = if sibling_set {
                siblings.iter().map(|(l, _)| l.clone()).collect()
            } else {
                siblings.iter().filter(|(l, _)| l == target).map(|(l, _)| l.clone()).collect()
            };
            (parent, top_set)
        };

        // Subtree-delete: remove each top-level member and everything below it.
        for member in &top_set {
            self.remove_subtree(member);
        }

        // Repack the anchor's surviving children to dense 1..M in variant order.
        if let Some(survivors) = self.children.get_mut(&anchor) {
            survivors.sort_by_key(|(_, v)| *v);
            for (i, entry) in survivors.iter_mut().enumerate() {
                entry.1 = (i as i64) + 1;
            }
            if survivors.is_empty() {
                self.children.remove(&anchor);
            }
        }
    }

    /// Derive the viewed (active) path from tracked bvcv, walking root→leaf.
    ///
    /// Two cases per node (plan 0050):
    /// - **U key** (a turn user node): pick the child whose variant equals
    ///   `bvcv[node]` — the viewed run's variant. The tracked bvcv is dense
    ///   over U nodes: every U node with ≥1 child carries an entry,
    ///   wholesale-replaced from each backend response — so a U node with
    ///   children but no entry is a bvcv contract violation, and this panics
    ///   loudly. A present entry with no matching child is stale navigation:
    ///   a prior delete removed the run and the view now points at a variant
    ///   that no longer exists. This also panics instead of guessing — the fix
    ///   is to add a `.switch_sibling` step that navigates to a live sibling
    ///   before the operation that needs the target.
    /// - **non-U non-leaf**: a run-internal node has exactly ONE child (the
    ///   forced linear successor); take it. More than one child under a non-U
    ///   parent is an ill-formed run shape (the DB's UNIQUE(parent, variant)
    ///   rejects it) — panic loudly.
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
            if self.user_nodes.contains(&current) {
                // U key: the bvcv value names the viewed run's variant.
                let Some(&v) = bvcv.get(&current) else {
                    let variants: Vec<i64> = kids.iter().map(|(_, variant)| *variant).collect();
                    panic!(
                        "derive_active_path: U node '{}' has children (variants: {:?}) but no \
                         tracked bvcv entry. The tracked bvcv is dense over U nodes — every \
                         U node with ≥1 child carries an entry, wholesale-replaced from each \
                         backend response — so a missing entry is a bvcv contract violation.",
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
                            "derive_active_path: bvcv['{}'] = {} matches no child (available \
                             variants: {:?}). Stale navigation — a prior delete removed the run \
                             beneath '{}'. Add a .switch_sibling('$<sibling>', <variant>) step to \
                             navigate to a live sibling before the operation that targets the \
                             current path.",
                            current, v, available, current
                        );
                    }
                }
            } else {
                // Non-U non-leaf: a run-internal node has exactly one child.
                if kids.len() != 1 {
                    let variants: Vec<i64> = kids.iter().map(|(_, variant)| *variant).collect();
                    panic!(
                        "derive_active_path: non-U node '{}' has {} children (variants: {:?}); \
                         a run-internal node must have exactly one child (linear run).",
                        current, kids.len(), variants
                    );
                }
                current = kids[0].0.clone();
                path.push(current.clone());
            }
        }
        path
    }
}
