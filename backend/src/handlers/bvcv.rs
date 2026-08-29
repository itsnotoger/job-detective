//! Shared dense `branch_viewed_child_variant` (bvcv) validator.
//!
//! One static query, four checks, one contract: **dense in, dense out**.
//!
//! Every edit op (chat, branch, edit, delete, fork) receives the COMPLETE
//! pre-op map: every node with ≥1 child → the viewed child's variant
//! (including `=1` entries). The backend never derives: no `unwrap_or(1)`,
//! no forward-derive walk, no default.
//!
//! The dense key set is all nodes with ≥1 child, **role-agnostic**: the
//! backend already stores assistant-keyed bvcv (delete's repoint writes the
//! deleted node's parent, an assistant when the deleted node is a user), and
//! assistants can have multiple children (a reparenting delete re-attaches
//! the deleted node's children to the grandparent).
//!
//! The validator fetches every node of the conversation with ONE static
//! query (`SELECT id, variant, parent_message_id FROM conversation_messages
//! WHERE conversation_id = ?`; root = `parent_message_id IS NULL`) and runs
//! four checks, in order:
//!
//! 1. **Unknown keys** (collect all): every key must be an existing node of
//!    this conversation.
//! 2. **Missing keys** (collect all): every node with ≥1 child must be a key.
//! 3. **Child exists** (per entry, first violation wins): the value must
//!    equal an actual child's variant. Leaf keys fail here.
//! 4. **Path consistency** (mode selected by [`PathCheck`]):
//!    - `TargetViewed(id)` (chat, branch, edit): up-walk `id`→root; at each
//!      step the payload entry for the chain parent (direct index — check 2
//!      guarantees presence) must equal the chain child's actual variant.
//!    - `SelectedPath` (fork): walk root→down *following* the payload — the
//!      selected path, total by checks 2-3 (it can never dangle) — and
//!      return it in [`ValidatedBvcv::selected_path`] so the forker can
//!      build the clone.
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
use crate::error::{AppError, AppResult};

/// Dense bvcv map: every node with ≥1 child → viewed child variant.
/// Leaf rows' `branch_viewed_child_variant` column values are ignored
/// (leaves have no children, so they carry no entry).
pub type BvcvMap = HashMap<String, i64>;

/// One node of the conversation, as fetched by the validator's single
/// static query. `parent_message_id` is `None` for the root.
#[derive(Debug, Clone, FromRow)]
pub struct BvcvRow {
    pub id: String,
    pub variant: i64,
    pub parent_message_id: Option<String>,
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
) -> AppResult<ValidatedBvcv> {
    let rows = sqlx::query_as!(
        BvcvRow,
        "SELECT id, variant, parent_message_id FROM conversation_messages WHERE conversation_id = ?",
        conv_id
    )
    .fetch_all(&state.db)
    .await
    .map_err(AppError::DatabaseError)?;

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
        return Err(AppError::ValidationError(format!(
            "branch_viewed_child_variant references unknown node(s) in conversation {}: {}",
            conv_id,
            unknown.join(", ")
        )));
    }

    // Check 2: missing keys — collect all.
    let mut missing: Vec<String> = children
        .keys()
        .filter(|p| !bvcv.contains_key(**p))
        .map(|p| (*p).clone())
        .collect();
    missing.sort();
    if !missing.is_empty() {
        return Err(AppError::ValidationError(format!(
            "branch_viewed_child_variant is missing entries for node(s) in conversation {}: {}",
            conv_id,
            missing.join(", ")
        )));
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
            return Err(AppError::ValidationError(format!(
                "branch_viewed_child_variant[{}] = {} but no child with that variant exists in conversation {}",
                key, variant, conv_id
            )));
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
                .ok_or_else(|| AppError::ValidationError(format!(
                    "branch_viewed_child_variant target {} not found in conversation {}",
                    target_id, conv_id
                )))?;
            loop {
                let parent_id = match &current.parent_message_id {
                    Some(p) => p,
                    None => break, // Reached root (no parent).
                };
                let viewed = bvcv
                    .get(parent_id)
                    .copied()
                    .ok_or_else(|| AppError::ValidationError(format!(
                        "branch_viewed_child_variant is missing entries for node(s) in conversation {}: {}",
                        conv_id, parent_id
                    )))?;
                if viewed != current.variant {
                    return Err(AppError::ValidationError(format!(
                        "branch_viewed_child_variant[{}] = {} does not match child's variant {}",
                        parent_id, viewed, current.variant
                    )));
                }
                current = rows.iter().find(|r| &r.id == parent_id).ok_or_else(|| {
                    AppError::ValidationError(format!(
                        "node {} references parent {} which does not exist in conversation {}",
                        current.id, parent_id, conv_id
                    ))
                })?;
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
                current = bvcv
                    .get(&row.id)
                    .and_then(|v| children.get(&row.id).and_then(|m| m.get(v)))
                    .copied();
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
