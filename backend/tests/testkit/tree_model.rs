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
    /// Run membership (plan 0094): each run-member label → its run id
    /// (`r_{head_id}`). A run member is a node that carries a run id in the
    /// backend — the run's head and internals (and, for a branch run, the
    /// branch-flow notice, which IS a member). A run-boundary notice (the 0089
    /// insight kind notice, the 0043 staleness notice — role `synthetic`,
    /// run_id NULL) is NOT a member and has no entry here. This is the
    /// mirror's run-membership model: [`restructure_after_delete`]'s
    /// run-member branch resolves the topmost node as the unique member whose
    /// parent is not in the run — a direct mirror of the backend's step-5
    /// query, with no role checks. Populated at the three grow sites (root
    /// chat, chat, branch) via [`record_run_members`](CreatedTree::record_run_members)
    /// and dropped by [`remove_subtree`](CreatedTree::remove_subtree).
    run_of: HashMap<String, String>,
    /// The set of node labels that are SYNTHETIC user-run-member notices (the
    /// 0089 insight kind notice): a `synthetic` child of a U node that carries
    /// the USER run's `run_id` (`'r_' || U.id`) — a member of the user run, not
    /// a run-boundary node. These are the ONLY synthetic nodes that are also
    /// branching points (plan 0102 DD3: the branch point moves from U to N, so
    /// the kind notice N is a parent shape — every assistant run under the U
    /// hangs off it). The 0043 staleness notice (run_id NULL) and the 0078
    /// branch-flow notice (a member of the NEW assistant run) are NOT in this
    /// set — they are run-boundary / assistant-run-member nodes, never branch
    /// points. Populated at the root-creation grow site (the only place a
    /// kind notice appears) and dropped by [`remove_subtree`].
    user_run_member_notices: std::collections::HashSet<String>,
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

    /// Mark a node as a SYNTHETIC user-run-member notice (the 0089 insight kind
    /// notice) — a `synthetic` child of a U node carrying the user run's
    /// `run_id` (`'r_' || U.id`). See [`user_run_member_notices`](CreatedTree::user_run_member_notices).
    pub fn mark_user_run_member(&mut self, node: &str) {
        self.user_run_member_notices.insert(node.to_string());
    }

    /// Whether a node is a synthetic user-run-member notice (a kind notice).
    pub fn is_user_run_member(&self, node: &str) -> bool {
        self.user_run_member_notices.contains(node)
    }

    /// Whether a node is a **branching-point node** (plan 0102 DD3): a U node
    /// (always), OR a synthetic user-run-member N (a kind notice — a synthetic
    /// child of a U node carrying the user run's `run_id`). This mirrors the
    /// backend's `is_branching_point` discriminator (bvcv.rs / tree.rs /
    /// tool_loop.rs): a synthetic node qualifies iff it is a user-run-member
    /// (run_id = `'r_' || <parent>.id`, parent a U node). Staleness and
    /// branch-flow notices are NOT branch points.
    pub fn is_branching_point(&self, node: &str) -> bool {
        if self.is_user(node) {
            return true;
        }
        if self.is_user_run_member(node) {
            // A kind notice is a branch point only when it is a child of a U
            // node (the structural invariant; it always is in practice).
            return matches!(self.parent_of(node), Some(p) if self.is_user(p));
        }
        false
    }

    /// Record run membership (plan 0094): map each member label to `run_id` in
    /// [`run_of`](CreatedTree::run_of). Called at the three grow sites (root
    /// chat, chat, branch) with the run's member labels and its run id
    /// (`r_{head_id}` — the same id the testkit mints for the delete URL). A
    /// run-boundary notice (run_id NULL in the backend — the 0089 insight kind
    /// notice, the 0043 staleness notice) is NOT passed here, so it never
    /// enters `run_of` and survives a run delete by construction (no member →
    /// never topmost). A branch-flow notice (a member) IS passed and is
    /// correctly deleted with its run.
    pub fn record_run_members(&mut self, members: &[String], run_id: &str) {
        for m in members {
            self.run_of.insert(m.clone(), run_id.to_string());
        }
    }

    /// The (label, variant) children of a node, in the order recorded.
    pub fn children_of(&self, parent: &str) -> Option<&Vec<(String, i64)>> {
        self.children.get(parent)
    }

    /// The set of branching-point nodes (U OR a user-run-member N) with ≥1
    /// child — the keys of the dense bvcv contract (plan 0050, generalized by
    /// plan 0102 DD3).
    ///
    /// A branching-point node carries a bvcv entry iff it has at least one
    /// child (a run). [`add`] creates the children entry together with the
    /// first child, and [`remove_subtree`] / [`restructure_after_delete`] drop
    /// it when the last child is removed (and drop the node's marks with the
    /// node), so a branching-point node whose whole child set is removed
    /// becomes a leaf with no entry. Run-internal (non-branching-point) nodes
    /// are EXCLUDED even though they have a child: their child is a forced
    /// linear successor, never a branch point. This is the structural,
    /// role-aware oracle of the dense bvcv contract: after every edit op, the
    /// backend response's key set must be exactly this set.
    pub fn nodes_with_children(&self) -> impl Iterator<Item = &String> + '_ {
        self.children.keys().filter(|node| self.is_branching_point(node))
    }

    /// Remove a node and everything below it from the mirror.
    pub fn remove_subtree(&mut self, child: &str) {
        // Drop the node's U mark (if any) — a removed U node can no longer
        // carry a bvcv entry.
        self.user_nodes.remove(child);
        // Drop the node's synthetic-notice mark (if any) — a removed notice is
        // no longer a run-boundary node in the mirror.
        self.synthetic_nodes.remove(child);
        // Drop the node's user-run-member mark (if any) — a removed kind
        // notice is no longer a branching point in the mirror (plan 0102 DD3).
        self.user_run_member_notices.remove(child);
        // Drop the node's run membership (if any) — a removed run member can no
        // longer be a member of any run (plan 0094). Without this, the topmost
        // scan in `restructure_after_delete` would hit a dangling member whose
        // parent is gone and panic.
        self.run_of.remove(child);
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
    ///   deletes the whole run. `topmost` is the UNIQUE run member whose parent
    ///   is not a member of the same run (or has no parent) — a DIRECT mirror
    ///   of the backend's run_id-based step-5 topmost query (no role checks,
    ///   no up-walk). The repack anchor is `topmost`'s parent: the U node for a
    ///   plain run, a run-boundary notice for an insight conversation's first
    ///   run. A run-boundary notice survives a run delete BY CONSTRUCTION (it
    ///   has no `run_of` entry → never a member → never `topmost`); a
    ///   branch-flow notice (a member) is correctly deleted with its run.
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
            // Run-member delete (runs route): a DIRECT mirror of the backend's
            // step-5 topmost query — NO role checks, NO up-walk. The topmost
            // node is the UNIQUE run member whose parent is NOT a member of the
            // same run (or has no parent). `run_id` comes straight off the
            // target's `run_of` entry (the mirror's run-membership model,
            // plan 0094). A run-boundary notice survives by construction: it
            // has no `run_of` entry (run_id NULL in the backend), so it is
            // never a member and never topmost; a branch-flow notice (a member)
            // is deleted with its run.
            let run_id = self.run_of.get(target).cloned().unwrap_or_else(|| {
                panic!(
                    "run member '{target}' has no run_of entry in the mirror — cannot \
                         resolve its run's topmost node"
                )
            });
            // Every member of this run, then the unique member whose parent is
            // not in the run (or has no parent) — the topmost node. The
            // backend's step-5 query guarantees exactly one; zero or more than
            // one is corruption, so panic loudly.
            let members: Vec<&String> = self.run_of.iter().filter(|(_, rid)| **rid == run_id).map(|(m, _)| m).collect();
            let topmosts: Vec<&String> = members
                .iter()
                .filter(|m| match self.parent_of.get(**m) {
                    None => true,
                    Some(p) => self.run_of.get(p) != Some(&run_id),
                })
                .copied()
                .collect();
            if topmosts.len() != 1 {
                panic!(
                    "run {run_id} has {} topmost members (expected exactly one): {:?} — \
                     run members: {:?}",
                    topmosts.len(),
                    topmosts,
                    members
                );
            }
            let topmost = topmosts[0].clone();
            // `anchor` is the topmost node's parent: the U node for a plain
            // run, a run-boundary notice for an insight conversation's first
            // run. It is the repack anchor and the sibling-set root.
            let anchor = self
                .parent_of
                .get(&topmost)
                .cloned()
                .unwrap_or_else(|| panic!("run {run_id} topmost node '{topmost}' has no parent in the mirror"));
            let siblings: Vec<(String, i64)> = self
                .children
                .get(&anchor)
                .cloned()
                .expect("run anchor (U node or notice) must have children in the mirror");
            let top_set = if sibling_set { siblings.iter().map(|(l, _)| l.clone()).collect() } else { vec![topmost] };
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
            let siblings: Vec<(String, i64)> =
                self.children.get(&parent).cloned().expect("delete target's parent must have children in the mirror");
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
    /// Two cases per node (plan 0050, generalized by plan 0102 DD3):
    /// - **branching-point key** (a U node, or a synthetic user-run-member N):
    ///   pick the child whose variant equals `bvcv[node]` — the viewed run's
    ///   variant. The tracked bvcv is dense over branching-point nodes: every
    ///   branching-point node with ≥1 child carries an entry,
    ///   wholesale-replaced from each backend response — so a branching-point
    ///   node with children but no entry is a bvcv contract violation, and
    ///   this panics loudly. A present entry with no matching child is stale
    ///   navigation: a prior delete removed the run and the view now points at
    ///   a variant that no longer exists. This also panics instead of
    ///   guessing — the fix is to add a `.switch_sibling` step that navigates
    ///   to a live sibling before the operation that needs the target.
    /// - **non-branching-point non-leaf**: a run-internal node has exactly ONE
    ///   child (the forced linear successor); take it. More than one child
    ///   under a non-branching-point parent is an ill-formed run shape (the
    ///   DB's UNIQUE(parent, variant) rejects it) — panic loudly.
    pub fn derive_active_path(&self, bvcv: &HashMap<String, i64>) -> Vec<String> {
        let mut path = vec![ROOT_USER.to_string()];
        let mut current = ROOT_USER.to_string();
        while let Some(kids) = self.children.get(&current) {
            if kids.is_empty() {
                break;
            }
            if self.is_branching_point(&current) {
                // Branching-point key: the bvcv value names the viewed run's variant.
                let Some(&v) = bvcv.get(&current) else {
                    let variants: Vec<i64> = kids.iter().map(|(_, variant)| *variant).collect();
                    panic!(
                        "derive_active_path: branching-point node '{}' has children (variants: {:?}) \
                         but no tracked bvcv entry. The tracked bvcv is dense over branching-point \
                         nodes — every branching-point node with ≥1 child carries an entry, \
                         wholesale-replaced from each backend response — so a missing entry is a \
                         bvcv contract violation.",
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
                // Non-branching-point non-leaf: a run-internal node has exactly one child.
                if kids.len() != 1 {
                    let variants: Vec<i64> = kids.iter().map(|(_, variant)| *variant).collect();
                    panic!(
                        "derive_active_path: non-branching-point node '{}' has {} children (variants: \
                         {:?}); a run-internal node must have exactly one child (linear run).",
                        current,
                        kids.len(),
                        variants
                    );
                }
                current = kids[0].0.clone();
                path.push(current.clone());
            }
        }
        path
    }
}
