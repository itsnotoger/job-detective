use super::tree_spec::ROOT_USER;
use std::collections::HashMap;

#[derive(Clone, Default)]
pub struct CreatedTree {
    parent_of: HashMap<String, String>,
    children: HashMap<String, Vec<(String, i64)>>,
    user_nodes: std::collections::HashSet<String>,
    synthetic_nodes: std::collections::HashSet<String>,
    run_of: HashMap<String, String>,
    user_run_member_notices: std::collections::HashSet<String>,
}

impl CreatedTree {
    pub fn add(&mut self, child: &str, parent: &str) {
        self.parent_of.insert(child.to_string(), parent.to_string());
        let siblings = self.children.entry(parent.to_string()).or_default();
        let variant = siblings.iter().map(|(_, v)| *v).max().unwrap_or(0) + 1;
        siblings.push((child.to_string(), variant));
    }

    pub fn parent_of(&self, child: &str) -> Option<&String> {
        self.parent_of.get(child)
    }

    pub fn mark_user(&mut self, node: &str) {
        self.user_nodes.insert(node.to_string());
    }

    pub fn is_user(&self, node: &str) -> bool {
        self.user_nodes.contains(node)
    }

    pub fn mark_synthetic(&mut self, node: &str) {
        self.synthetic_nodes.insert(node.to_string());
    }

    pub fn is_synthetic(&self, node: &str) -> bool {
        self.synthetic_nodes.contains(node)
    }

    pub fn mark_user_run_member(&mut self, node: &str) {
        self.user_run_member_notices.insert(node.to_string());
    }

    pub fn is_user_run_member(&self, node: &str) -> bool {
        self.user_run_member_notices.contains(node)
    }

    pub fn is_branching_point(&self, node: &str) -> bool {
        if self.is_user(node) {
            return true;
        }
        if self.is_user_run_member(node) {
            return matches!(self.parent_of(node), Some(p) if self.is_user(p));
        }
        false
    }

    pub fn record_run_members(&mut self, members: &[String], run_id: &str) {
        for m in members {
            self.run_of.insert(m.clone(), run_id.to_string());
        }
    }

    pub fn children_of(&self, parent: &str) -> Option<&Vec<(String, i64)>> {
        self.children.get(parent)
    }

    pub fn nodes_with_children(&self) -> impl Iterator<Item = &String> + '_ {
        self.children.keys().filter(|node| self.is_branching_point(node))
    }

    pub fn remove_subtree(&mut self, child: &str) {
        self.user_nodes.remove(child);
        self.synthetic_nodes.remove(child);
        self.user_run_member_notices.remove(child);
        self.run_of.remove(child);
        if let Some(parent) = self.parent_of.remove(child) {
            if let Some(siblings) = self.children.get_mut(&parent) {
                siblings.retain(|(label, _)| label != child);
                if siblings.is_empty() {
                    self.children.remove(&parent);
                }
            }
        }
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

    pub fn restructure_after_delete(&mut self, target: &str, sibling_set: bool, run_member: bool) {
        let (anchor, top_set): (String, Vec<String>) = if run_member {
            let run_id = self.run_of.get(target).cloned().unwrap_or_else(|| {
                panic!(
                    "run member '{target}' has no run_of entry in the mirror — cannot \
                         resolve its run's topmost node"
                )
            });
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

        for member in &top_set {
            self.remove_subtree(member);
        }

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

    pub fn derive_active_path(&self, bvcv: &HashMap<String, i64>) -> Vec<String> {
        let mut path = vec![ROOT_USER.to_string()];
        let mut current = ROOT_USER.to_string();
        while let Some(kids) = self.children.get(&current) {
            if kids.is_empty() {
                break;
            }
            if self.is_branching_point(&current) {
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
