//! Shared dense `branch_viewed_child_variant` (bvcv) validator.
//!
//! One static query, four checks, one contract: **dense in, dense out**.
//!
//! Every edit op (chat, branch, edit, delete, fork) receives the COMPLETE
//! pre-op map: every U node (`role = 'user'`) with ≥1 child → the viewed
//! head's variant (including `=1` entries). The backend never derives: no
//! `unwrap_or(1)`, no forward-derive walk, no default.
//!
//! The dense key set is EXACTLY the U nodes with ≥1 child (plan 0050): a U
//! node is the only kind of node with a viewed child (its head), so non-U run
//! members (`tool_use` / `tool_result` / `assistant`) store 0 and carry no key.
//!
//! The validator fetches every node of the conversation with ONE static
//! query (`SELECT id, variant, parent_message_id, role FROM
//! conversation_messages WHERE conversation_id = ?`; root =
//! `parent_message_id IS NULL`) and runs four checks, in order:
//!
//! 1. **Unknown keys** (collect all): every key must be an existing node of
//!    this conversation.
//! 2. **Exact key set** (collect all): the key set must be EXACTLY the U
//!    nodes (`role = 'user'`) with ≥1 child — reject missing U parents and
//!    extra (non-U run member, or U leaf) keys alike.
//! 3. **Child exists** (per entry, first violation wins): the value must
//!    equal an actual child's variant. Leaf keys fail here.
//! 4. **Path consistency** (mode selected by [`PathCheck`]):
//!    - `TargetViewed(id)` (chat, branch, edit): up-walk `id`→root; at each
//!      step a U parent's payload entry (check 2 guarantees presence) must
//!      equal the chain child's variant, and a non-U parent's child must carry
//!      variant 0 — or variant 1 under a synthetic staleness notice (the
//!      branch-flow run head, plan 0078 B) — with no payload key on the
//!      non-U parent.
//!    - `SelectedPath` (fork): walk root→down — U nodes follow the payload's
//!      viewed head, non-U nodes their unique child (variant 0, or variant 1
//!      under a synthetic notice) — total by checks 2-3
//!      (it can never dangle) — and return it in
//!      [`ValidatedBvcv::selected_path`] so the forker can build the clone.
//!    - `None` (delete; chat root/creation): no path check. A delete may
//!      target a node that is NOT on the viewed path (that is what
//!      "navigate to a different sibling" exists for) — the delete handler
//!      owns the path rules itself (viewed-leaf rejection, repoint).
//!
//! **Invariant (dense in / dense out).** After every edit op: response key
//! set == {n : n has children, post-op}; stored map == response map;
//! testkit internal map (wholesale-replaced from the response) == stored.
//! After client-only navigation: stored *values* lag (the last edit's state)
//! but the *key set* stays complete — size assertions valid at all times;
//! value equality after edit ops.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use sqlx::FromRow;

use crate::db::AppState;
use crate::error::AppError;

/// Dense bvcv map: every node with ≥1 child → viewed child variant.
/// Leaf rows' `branch_viewed_child_variant` column values are ignored
/// (leaves have no children, so they carry no entry).
pub type BvcvMap = HashMap<String, i64>;

/// One node of the conversation, as fetched by the validator's single
/// static query. `parent_message_id` is `None` for the root. `role` is the
/// actor axis (plan 0050): `user` marks a U node (the only nodes that carry a
/// bvcv key); the tool rows carry `tool_use` / `tool_result` and `assistant`
/// marks a final text node.
#[derive(Debug, Clone, FromRow)]
pub struct BvcvRow {
    pub id: String,
    pub variant: i64,
    pub parent_message_id: Option<String>,
    pub role: String,
}

/// Check 4's mode: what (if anything) to verify about the viewed path.
pub enum PathCheck<'a> {
    /// The op acts on this target; check 4 up-walks it to the root and
    /// requires every chain step to be viewed (chat, branch, edit).
    /// Precondition: the target exists in this conversation — each handler
    /// verifies that before calling.
    TargetViewed(&'a str),
    /// The op consumes the viewed path (fork): check 4 walks root→down
    /// following the payload and returns it in
    /// [`ValidatedBvcv::selected_path`].
    SelectedPath,
    /// No path check — checks 1-3 only (delete; chat root/creation).
    None,
}

/// Result of a successful [`validate_dense_bvcv`]: every node of the
/// conversation, plus — in `SelectedPath` mode (fork) — the selected path
/// walked root→down following the payload.
#[derive(Debug)]
pub struct ValidatedBvcv {
    /// All nodes of the conversation: id, variant, parent (`None` = root).
    pub rows: Vec<BvcvRow>,
    /// `SelectedPath` mode only (fork): the selected path in root→down
    /// order, each entry `(message id, source variant)`. `None` otherwise —
    /// the up-walk is validation-only.
    pub selected_path: Option<Vec<(String, i64)>>,
}

/// Failure of [`validate_dense_bvcv`]: either a genuine database error from
/// the prerequisite read, or a validation-check failure. The check failure
/// carries the offending node id (when the check names exactly one node) so
/// callers (e.g. `invariant_node_id`) read it structurally, never by parsing
/// the message.
#[derive(Debug)]
pub enum BvcvValidationFailure {
    /// A genuine database error during the prerequisite read (→ 500).
    Database(sqlx::Error),
    /// A validation check failed.
    Check {
        /// The offending node id when the check names exactly one node (check 3's
        /// dangling-variant case); `None` for multi-node checks (1/2) or when the
        /// failure has no single node. Diagnostic only.
        offending_node_id: Option<String>,
        /// The human-readable message (the previous `ValidationError` payload).
        message: String,
    },
}

/// Resolve the diagnostic node id for an invariant violation: the offending
/// node when the failure names exactly one, else the conversation id. Read
/// structurally from the failure — NOT parsed from the message.
pub fn invariant_node_id(failure: &BvcvValidationFailure, conv_id: &str) -> String {
    match failure {
        BvcvValidationFailure::Check { offending_node_id, .. } => {
            offending_node_id.clone().unwrap_or_else(|| conv_id.to_string())
        }
        // Unreachable from /validate (its earlier DB fetches 500 first), but the
        // failure names no single node, so fall back to the conversation id.
        BvcvValidationFailure::Database(_) => conv_id.to_string(),
    }
}

impl From<BvcvValidationFailure> for AppError {
    fn from(f: BvcvValidationFailure) -> Self {
        match f {
            BvcvValidationFailure::Database(e) => AppError::DatabaseError(e),
            BvcvValidationFailure::Check { message, .. } => AppError::ValidationError(message),
        }
    }
}

/// Validate a dense bvcv payload against the conversation's current tree.
///
/// `path_check` selects check 4's mode: `TargetViewed` (chat: `parent_id`,
/// branch: branch target, edit: `msg_id`) up-walks the target to the root;
/// `SelectedPath` (fork) walks root→down following the payload and returns
/// the selected path in [`ValidatedBvcv::selected_path`]; `None` (delete;
/// chat root/creation) runs checks 1-3 only.
///
/// Precondition: for `TargetViewed`, the target exists in this conversation
/// — each handler verifies that before calling.
pub async fn validate_dense_bvcv(
    state: &Arc<AppState>,
    conv_id: &str,
    bvcv: &BvcvMap,
    path_check: PathCheck<'_>,
) -> Result<ValidatedBvcv, BvcvValidationFailure> {
    let rows = sqlx::query_as!(
        BvcvRow,
        "SELECT id, variant, parent_message_id, role FROM conversation_messages WHERE conversation_id = ?",
        conv_id
    )
    .fetch_all(&state.db)
    .await
    .map_err(BvcvValidationFailure::Database)?;

    // parent id → (child variant → child node)
    let mut children: HashMap<&String, HashMap<i64, &BvcvRow>> = HashMap::new();
    for r in &rows {
        if let Some(p) = &r.parent_message_id {
            children.entry(p).or_default().insert(r.variant, r);
        }
    }

    // Check 1: unknown keys — collect all.
    let node_ids: HashSet<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    let mut unknown: Vec<String> = bvcv
        .keys()
        .filter(|k| !node_ids.contains(k.as_str()))
        .cloned()
        .collect();
    unknown.sort();
    if !unknown.is_empty() {
        // Names a LIST of keys, not a single node.
        return Err(BvcvValidationFailure::Check {
            offending_node_id: None,
            message: format!(
                "branch_viewed_child_variant references unknown node(s) in conversation {}: {}",
                conv_id,
                unknown.join(", ")
            ),
        });
    }

    // Check 2: the key set must be EXACTLY the U nodes with ≥1 child
    // (role='user' AND ≥1 child) — plan 0050's dense contract. Reject both
    // directions: a U parent that should be keyed but isn't (missing), and a
    // key that is not such a U parent (extra — a non-U run member, or a U
    // leaf).
    let u_with_children: HashSet<&str> = rows
        .iter()
        .filter(|r| r.role == "user" && children.contains_key(&r.id))
        .map(|r| r.id.as_str())
        .collect();
    let mut missing: Vec<String> = u_with_children
        .iter()
        .filter(|p| !bvcv.contains_key(**p))
        .map(|p| (*p).to_string())
        .collect();
    missing.sort();
    if !missing.is_empty() {
        // Names a LIST of keys, not a single node.
        return Err(BvcvValidationFailure::Check {
            offending_node_id: None,
            message: format!(
                "branch_viewed_child_variant is missing entries for U node(s) in conversation {}: {}",
                conv_id,
                missing.join(", ")
            ),
        });
    }
    let mut extra: Vec<String> = bvcv
        .keys()
        .filter(|k| !u_with_children.contains(k.as_str()))
        .cloned()
        .collect();
    extra.sort();
    if !extra.is_empty() {
        // Names a LIST of keys, not a single node.
        return Err(BvcvValidationFailure::Check {
            offending_node_id: None,
            message: format!(
                "branch_viewed_child_variant has entries for node(s) that are not U nodes with children in conversation {}: {}",
                conv_id,
                extra.join(", ")
            ),
        });
    }

    // Check 3: child exists — per entry, first violation wins (sorted key
    // order, so the first violation is deterministic).
    let mut keys: Vec<&String> = bvcv.keys().collect();
    keys.sort();
    for key in &keys {
        let variant = bvcv[*key];
        let child_exists = children
            .get(*key)
            .map(|m| m.contains_key(&variant))
            .unwrap_or(false);
        if !child_exists {
            // Names exactly one node: the dangling key.
            return Err(BvcvValidationFailure::Check {
                offending_node_id: Some(key.to_string()),
                message: format!(
                    "branch_viewed_child_variant[{}] = {} but no child with that variant exists in conversation {}",
                    key, variant, conv_id
                ),
            });
        }
    }

    // Check 4: path consistency (mode selected by `path_check`).
    let selected_path = match path_check {
        // Up-walk target→root. At each step the chain parent has ≥1 child
        // (the chain child), so check 2 guarantees its payload entry — direct
        // index, no default.
        PathCheck::TargetViewed(target_id) => {
            // The "target not found" arm below is live for chat: a missing
            // `parent_id` is a leaf (its child COUNT=0 in `is_leaf`), so
            // validation runs `TargetViewed(nonexistent)` and 400s here. It
            // is dead for branch: the handler's target fetch guarantees the
            // target exists in this conversation before validation runs.
            let mut current = rows
                .iter()
                .find(|r| &r.id == target_id)
                .ok_or_else(|| BvcvValidationFailure::Check {
                    // Names exactly one node: the missing target.
                    offending_node_id: Some(target_id.to_string()),
                    message: format!(
                        "branch_viewed_child_variant target {} not found in conversation {}",
                        target_id, conv_id
                    ),
                })?;
            loop {
                let parent_id = match &current.parent_message_id {
                    Some(p) => p.clone(),
                    None => break, // Reached root (no parent).
                };
                let parent = rows.iter().find(|r| r.id == parent_id).ok_or_else(|| {
                    // Names TWO nodes (the child and the missing parent).
                    BvcvValidationFailure::Check {
                        offending_node_id: None,
                        message: format!(
                            "node {} references parent {} which does not exist in conversation {}",
                            current.id, parent_id, conv_id
                        ),
                    }
                })?;
                if parent.role == "user" {
                    // U parent: the payload entry (guaranteed by check 2) must
                    // name this child's variant — the viewed head (1..M).
                    let viewed = bvcv
                        .get(&parent_id)
                        .copied()
                        .ok_or_else(|| BvcvValidationFailure::Check {
                            // Names exactly one node: the U parent.
                            offending_node_id: Some(parent_id.clone()),
                            message: format!(
                                "branch_viewed_child_variant is missing an entry for U node {} (conversation {})",
                                parent_id, conv_id
                            ),
                        })?;
                    if viewed != current.variant {
                        // Names exactly one node: the U parent key.
                        return Err(BvcvValidationFailure::Check {
                            offending_node_id: Some(parent_id.clone()),
                            message: format!(
                                "branch_viewed_child_variant[{}] = {} does not match child's variant {}",
                                parent_id, viewed, current.variant
                            ),
                        });
                    }
                } else {
                    // Non-U parent: either a run member or a synthetic
                    // staleness notice (plan 0078 B). The child carries
                    // variant 0 (a run-internal member, or the next turn's U
                    // node under a chat-flow notice) — OR variant 1 when the
                    // parent is a branch-flow notice (the run head hangs off
                    // the notice at variant 1). The non-U parent itself never
                    // carries a payload key.
                    let is_synthetic = parent.role == "synthetic";
                    if current.variant != 0 && !(is_synthetic && current.variant == 1) {
                        // Names TWO nodes (the child and its non-U parent).
                        return Err(BvcvValidationFailure::Check {
                            offending_node_id: None,
                            message: format!(
                                "node {} is a child of non-U node {} but has variant {} (expected 0, or 1 under a synthetic notice)",
                                current.id, parent_id, current.variant
                            ),
                        });
                    }
                    if bvcv.contains_key(&parent_id) {
                        // Names exactly one node: the non-U parent.
                        return Err(BvcvValidationFailure::Check {
                            offending_node_id: Some(parent_id.clone()),
                            message: format!(
                                "non-U node {} (conversation {}) must not carry a branch_viewed_child_variant key",
                                parent_id, conv_id
                            ),
                        });
                    }
                }
                current = parent;
            }
            None
        }
        // Fork: root→down walk following the payload — the selected path.
        // A node has children ⟺ it is a payload key (checks 1-2), and its
        // viewed child exists (check 3) — the walk can never dangle.
        PathCheck::SelectedPath => {
            let mut path: Vec<(String, i64)> = Vec::new();
            let mut current: Option<&BvcvRow> =
                rows.iter().find(|r| r.parent_message_id.is_none());
            while let Some(row) = current {
                path.push((row.id.clone(), row.variant));
                if row.role == "user" {
                    // U node: follow the viewed head — the payload key names
                    // the head's variant (check 2 guarantees the key, check 3
                    // the child exists).
                    current = bvcv
                        .get(&row.id)
                        .and_then(|v| children.get(&row.id).and_then(|m| m.get(v)))
                        .copied();
                } else {
                    // Non-U node (a run member or a synthetic staleness
                    // notice, plan 0078 B): follow its unique child —
                    // run-internal linearity, variant 0 (a run member's child,
                    // or the next turn's U node under a chat-flow notice), or
                    // variant 1 (the run head under a branch-flow notice). A
                    // leaf has no child → the walk stops.
                    current = children
                        .get(&row.id)
                        .and_then(|m| m.get(&0).or_else(|| m.get(&1)))
                        .copied();
                }
            }
            Some(path)
        }
        // Delete / chat root: no path check (checks 1-3 only).
        PathCheck::None => None,
    };

    Ok(ValidatedBvcv {
        rows,
        selected_path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The id comes from the structured FIELD, not the message: a message
    /// with no `branch_viewed_child_variant[...]` marker still yields the
    /// field's id (G1: no string parsing of the message).
    #[test]
    fn invariant_node_id_reads_structured_field() {
        let failure = BvcvValidationFailure::Check {
            offending_node_id: Some("node-abc".into()),
            message: "no marker here at all".into(),
        };
        assert_eq!(invariant_node_id(&failure, "conv-1"), "node-abc");
    }

    /// Even with a decoy marker in the message, the id is NOT parsed from
    /// the message — it falls back to the conversation id. The old
    /// string-parser would have returned "DECOY" here.
    #[test]
    fn invariant_node_id_ignores_message_marker() {
        let failure = BvcvValidationFailure::Check {
            offending_node_id: None,
            message: "branch_viewed_child_variant[DECOY] = 5 but no child exists".into(),
        };
        assert_eq!(invariant_node_id(&failure, "conv-1"), "conv-1");
    }
}
