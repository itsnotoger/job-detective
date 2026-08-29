//! Forest assertion methods.
//!
//! Contains the `ForestAssert` trait with typed assertions against DB state.

use super::Forest;

/// Trait for Forest assertion methods.
pub trait ForestAssert {
    /// Assert total message count across all conversations.
    ///
    /// Sums across ALL conversations in the forest: a fork scenario must
    /// assert per-tree via `Tree` instead of relying on this aggregate.
    fn assert_node_count(&self, expected: usize) -> &Self;

    /// Assert variant number for a node in the first conversation.
    fn assert_variant(&self, label: &str, expected: i64) -> &Self;

    /// Assert child count for a node in the first conversation.
    fn assert_child_count(&self, label: &str, expected: usize) -> &Self;

    /// Assert that reply content contains a substring.
    fn assert_reply_contains(&self, label: &str, substring: &str) -> &Self;

    /// Assert that reply content equals the expected string exactly.
    ///
    /// Use when a substring assertion cannot discriminate (the fragment
    /// appears nested inside a wrong output as well as in the right one).
    fn assert_reply_eq(&self, label: &str, expected: &str) -> &Self;

    /// Assert parent relationship in the first conversation.
    fn assert_parent(&self, child_label: &str, expected_parent_label: &str) -> &Self;

    /// Assert the first conversation's persisted dense bvcv map equals the
    /// expected (label → variant) entries **exactly** — missing or extra
    /// entries both fail. The expected list must be the COMPLETE dense key
    /// set (every node with ≥1 child, including `=1` entries); labels are
    /// resolved via the first conv's BranchCtx.
    fn assert_persisted_bvcv(&self, expected: &[(&str, i64)]) -> &Self;

    /// Assert the first conversation contains no message with the label.
    fn assert_absent(&self, label: &str) -> &Self;

    /// Assert that two specs produce the same tree structure.
    fn assert_same_structure(&self, spec_a: super::TreeSpec, spec_b: super::TreeSpec) -> &Self;
}

impl ForestAssert for Forest {
    fn assert_node_count(&self, expected: usize) -> &Self {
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

    fn assert_variant(&self, label: &str, expected: i64) -> &Self {
        let first_conv = self.first_conv_id();
        let ctx = self.branches.get(&first_conv)
            .unwrap_or_else(|| panic!("label '{}' not found in branches (conversation: {})", label, first_conv));
        let _id = ctx.node_id(label)
            .unwrap_or_else(|| panic!("label '{}' not found in tree (conversation: {})", label, first_conv));
        let tree = self.trees.get(&first_conv)
            .unwrap_or_else(|| panic!("tree for conversation {} not found", first_conv));
        tree.assert_variant(label, expected);
        self
    }

    fn assert_child_count(&self, label: &str, expected: usize) -> &Self {
        let first_conv = self.first_conv_id();
        let tree = self.trees.get(&first_conv)
            .unwrap_or_else(|| panic!("tree for conversation {} not found", first_conv));
        tree.assert_child_count(label, expected);
        self
    }

    fn assert_reply_contains(&self, label: &str, substring: &str) -> &Self {
        let first_conv = self.first_conv_id();
        let tree = self.trees.get(&first_conv)
            .unwrap_or_else(|| panic!("tree for conversation {} not found", first_conv));
        tree.assert_content(label, substring);
        self
    }

    fn assert_reply_eq(&self, label: &str, expected: &str) -> &Self {
        let first_conv = self.first_conv_id();
        let tree = self.trees.get(&first_conv)
            .unwrap_or_else(|| panic!("tree for conversation {} not found", first_conv));
        tree.assert_content_eq(label, expected);
        self
    }

    fn assert_parent(&self, child_label: &str, expected_parent_label: &str) -> &Self {
        let first_conv = self.first_conv_id();
        let tree = self.trees.get(&first_conv)
            .unwrap_or_else(|| panic!("tree for conversation {} not found", first_conv));
        tree.assert_parent(child_label, expected_parent_label);
        self
    }

    fn assert_persisted_bvcv(&self, expected: &[(&str, i64)]) -> &Self {
        let first_conv = self.first_conv_id();
        let tree = self
            .trees
            .get(&first_conv)
            .unwrap_or_else(|| panic!("tree for conversation {} not found", first_conv));
        let ctx = self
            .branches
            .get(&first_conv)
            .unwrap_or_else(|| panic!("no branches ctx for conversation {}", first_conv));
        let mut expected_map = std::collections::HashMap::new();
        for (label, variant) in expected {
            expected_map.insert(ctx.require_id(label), *variant);
        }
        if &expected_map != &tree.branch_viewed_child_variant {
            panic!(
                "assertion failed: persisted bvcv == {:?} (label→variant)\n  \
                 conversation: {}\n  expected (uuid-keyed): {:?}\n  actual:   {:?}",
                expected,
                first_conv,
                expected_map,
                tree.branch_viewed_child_variant,
            );
        }
        self
    }

    fn assert_absent(&self, label: &str) -> &Self {
        let first_conv = self.first_conv_id();
        let ctx = self
            .branches
            .get(&first_conv)
            .unwrap_or_else(|| panic!("no branches ctx for conversation {}", first_conv));
        let id = ctx.require_id(label);
        let tree = self
            .trees
            .get(&first_conv)
            .unwrap_or_else(|| panic!("tree for conversation {} not found", first_conv));
        if tree.messages.contains_key(&id) {
            panic!(
                "assertion failed: '{}' (id={}) should be absent, but it is present in the tree",
                label, &id[..id.len().min(8)]
            );
        }
        self
    }

    fn assert_same_structure(&self, spec_a: super::TreeSpec, spec_b: super::TreeSpec) -> &Self {
        let conv_a = self.name_to_id.get(&spec_a.name)
            .unwrap_or_else(|| panic!("conversation '{}' not found", spec_a.name));
        let conv_b = self.name_to_id.get(&spec_b.name)
            .unwrap_or_else(|| panic!("conversation '{}' not found", spec_b.name));
        let tree_a = self.trees.get(conv_a)
            .unwrap_or_else(|| panic!("tree for conversation '{}' not found", conv_a));
        let tree_b = self.trees.get(conv_b)
            .unwrap_or_else(|| panic!("tree for conversation '{}' not found", conv_b));

        if tree_a.message_count() != tree_b.message_count() {
            self.panic_assert(
                &format!("message count for '{}' == '{}'", spec_a.name, spec_b.name),
                tree_a.message_count(),
                tree_b.message_count(),
            );
        }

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

        let path_a = &tree_a.selected_path_variants;
        let path_b = &tree_b.selected_path_variants;
        let depth_a = path_a.len();
        let depth_b = path_b.len();
        if depth_a != depth_b {
            self.panic_assert(
                &format!("selected_path_variants depth for '{}' == '{}'", spec_a.name, spec_b.name),
                depth_a,
                depth_b,
            );
        }

        let leaf_depth_a = path_a.last().map(|(id, _)| {
            let mut d = 0usize;
            let mut current = tree_a.messages.get(id);
            while let Some(msg) = current {
                if msg.parent_message_id.is_none() { break; }
                d += 1;
                current = msg.parent_message_id.as_ref().and_then(|pid| tree_a.messages.get(pid));
            }
            d
        });
        let leaf_depth_b = path_b.last().map(|(id, _)| {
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
                &format!("selected_path_variants leaf depth for '{}' == '{}'", spec_a.name, spec_b.name),
                format!("{:?}", leaf_depth_a),
                format!("{:?}", leaf_depth_b),
            );
        }

        self
    }
}

// ── Helpers ────────────────────────────────────────────────────────────

impl Forest {
    fn panic_assert(&self, label: &str, expected: impl std::fmt::Display, actual: impl std::fmt::Display) -> ! {
        let first_conv = self.trees.keys().next().cloned().unwrap_or_default();
        panic!(
            "assertion failed: {}\n  conversation: {}\n  expected: {}\n  actual: {}",
            label, first_conv, expected, actual
        );
    }
}
