//! Shared dense `branch_viewed_child_variant` (bvcv) validator.
//!
//! One static query, one contract: **dense in, dense out**.
//!
//! Every edit op (chat, branch, edit, delete, fork) receives the COMPLETE
//! pre-op map: every **branching-point node** with ≥1 child → the viewed
//! child's variant (including `=1` entries). The backend never derives: no
//! `unwrap_or(1)`, no forward-derive walk, no default.
//!
//! A **branching-point node** is a node that directly parents
//! a viewed child: a U node (`role = 'user'`) — the plain branch point — or a
//! user-run-member N (`role = 'synthetic'`, a direct child of a U with
//! `run_id = 'r_' || <U>.id`). The dense key set is EXACTLY the branching-point
//! nodes with ≥1 child: every other node (a run member — `tool_use` /
//! `tool_result` / `assistant` — a pass-through / truncation notice, a
//! chat-flow run-boundary notice) is linear and stores 0 and carries no key.
//! See [`is_branching_point`] for the discriminator.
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

pub type BvcvMap = HashMap<String, i64>;

#[derive(Debug, Clone, FromRow)]
pub struct BvcvRow {
    pub id: String,
    pub variant: i64,
    pub parent_message_id: Option<String>,
    pub role: String,
    /// The run_id token — branch-point semantics per [`is_branching_point`].
    pub run_id: Option<String>,
    pub provisional: bool,
    /// The stored dense bvcv value for this node (0 for non-branching-point
    /// nodes); read by [`stored_dense_bvcv`].
    pub branch_viewed_child_variant: i64,
}

/// A **branching-point node**: the node that directly parents the
/// assistant-run heads. Two shapes:
/// - a **U node** (`role = 'user'`) — the plain branch point;
/// - a **user-run-member N** (`role = 'synthetic'`, a DIRECT child of a U node,
///   `run_id = 'r_' || <that U>.id`). Its parent U is
///   the user run's head, so `run_id` references the branch point one level up.
///
/// A branch point is a legitimate bvcv key holder (its viewed child is the
/// viewed assistant run, or — for a U — the run-member N). Every OTHER node
/// (a run member, a pass-through / truncation notice, a chat-flow run-boundary
/// notice) is linear and never keyed. The discriminator is the `run_id` value
/// itself: a staleness / branch-flow / truncation notice carries its own
/// run's id (`'r_' || <head>.id`, a *third* node) or `NULL`, never
/// `'r_' || <parent>.id`, so it can never false-match.
fn is_branching_point(row: &BvcvRow, parent: Option<&BvcvRow>) -> bool {
    match row.role.as_str() {
        "user" => true,
        "synthetic" => match (row.run_id.as_deref(), parent) {
            (Some(rid), Some(p)) if p.role == "user" => rid == format!("r_{}", p.id),
            _ => false,
        },
        _ => false,
    }
}

/// The path check `validate_dense_bvcv` applies on top of the structural
/// checks (unknown keys, missing keys, dangling variants): `TargetViewed(id)`
/// requires the operation's target to lie on the viewed path (400 otherwise);
/// `SelectedPath` walks root→down following the payload and returns it in
/// `ValidatedBvcv.selected_path`; `None` applies no path check — the
/// operation may target a node NOT on the viewed path (delete: "navigate to
/// a different sibling" exists for that).
pub enum PathCheck<'a> {
    TargetViewed(&'a str),
    SelectedPath,
    None,
}

#[derive(Debug)]
pub struct ValidatedBvcv {
    pub rows: Vec<BvcvRow>,
    pub selected_path: Option<Vec<(String, i64)>>,
}

#[derive(Debug)]
pub enum BvcvValidationFailure {
    Database(sqlx::Error),
    Check { offending_node_id: Option<String>, message: String },
}

pub fn invariant_node_id(failure: &BvcvValidationFailure, conv_id: &str) -> String {
    match failure {
        BvcvValidationFailure::Check { offending_node_id, .. } => {
            offending_node_id.clone().unwrap_or_else(|| conv_id.to_string())
        }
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

pub async fn validate_dense_bvcv(
    state: &Arc<AppState>,
    conv_id: &str,
    bvcv: &BvcvMap,
    path_check: PathCheck<'_>,
) -> Result<ValidatedBvcv, BvcvValidationFailure> {
    let rows = sqlx::query_as!(
        BvcvRow,
        "SELECT id, variant, parent_message_id, role, run_id, provisional, branch_viewed_child_variant FROM conversation_messages WHERE conversation_id = ?",
        conv_id
    )
    .fetch_all(&state.db)
    .await
    .map_err(BvcvValidationFailure::Database)?;

    let mut children: HashMap<&String, HashMap<i64, &BvcvRow>> = HashMap::new();
    for r in &rows {
        if let Some(p) = &r.parent_message_id {
            children.entry(p).or_default().insert(r.variant, r);
        }
    }

    let by_id: HashMap<&str, &BvcvRow> = rows.iter().map(|r| (r.id.as_str(), r)).collect();

    let node_ids: HashSet<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    let mut unknown: Vec<String> = bvcv.keys().filter(|k| !node_ids.contains(k.as_str())).cloned().collect();
    unknown.sort();
    if !unknown.is_empty() {
        return Err(BvcvValidationFailure::Check {
            offending_node_id: None,
            message: format!(
                "branch_viewed_child_variant references unknown node(s) in conversation {}: {}",
                conv_id,
                unknown.join(", ")
            ),
        });
    }

    let branching_points_with_children: HashSet<&str> = rows
        .iter()
        .filter(|r| children.contains_key(&r.id))
        .filter(|r| {
            let parent = r.parent_message_id.as_deref().and_then(|p| by_id.get(p).copied());
            is_branching_point(r, parent)
        })
        .map(|r| r.id.as_str())
        .collect();
    let mut missing: Vec<String> =
        branching_points_with_children.iter().filter(|p| !bvcv.contains_key(**p)).map(|p| (*p).to_string()).collect();
    missing.sort();
    if !missing.is_empty() {
        return Err(BvcvValidationFailure::Check {
            offending_node_id: None,
            message: format!(
                "branch_viewed_child_variant is missing entries for branching-point node(s) in conversation {}: {}",
                conv_id,
                missing.join(", ")
            ),
        });
    }
    let mut extra: Vec<String> =
        bvcv.keys().filter(|k| !branching_points_with_children.contains(k.as_str())).cloned().collect();
    extra.sort();
    if !extra.is_empty() {
        return Err(BvcvValidationFailure::Check {
            offending_node_id: None,
            message: format!(
                "branch_viewed_child_variant has entries for node(s) that are not branching-point nodes with children in conversation {}: {}",
                conv_id,
                extra.join(", ")
            ),
        });
    }

    let mut keys: Vec<&String> = bvcv.keys().collect();
    keys.sort();
    for key in &keys {
        let variant = bvcv[*key];
        let child_exists = children.get(*key).map(|m| m.contains_key(&variant)).unwrap_or(false);
        if !child_exists {
            return Err(BvcvValidationFailure::Check {
                offending_node_id: Some(key.to_string()),
                message: format!(
                    "branch_viewed_child_variant[{}] = {} but no child with that variant exists in conversation {}",
                    key, variant, conv_id
                ),
            });
        }
    }

    let selected_path = match path_check {
        PathCheck::TargetViewed(target_id) => {
            // The "target not found" arm below is live for chat: a missing
            // `parent_id` is a leaf (its child COUNT=0 in `is_leaf`), so
            // validation runs `TargetViewed(nonexistent)` and 400s here. It
            // is dead for branch: the handler's target fetch guarantees the
            // target exists in this conversation before validation runs.
            let mut current = rows.iter().find(|r| r.id == target_id).ok_or_else(|| BvcvValidationFailure::Check {
                offending_node_id: Some(target_id.to_string()),
                message: format!(
                    "branch_viewed_child_variant target {} not found in conversation {}",
                    target_id, conv_id
                ),
            })?;
            while let Some(p) = &current.parent_message_id {
                let parent_id = p.clone();
                let parent = rows.iter().find(|r| r.id == parent_id).ok_or_else(|| BvcvValidationFailure::Check {
                    offending_node_id: None,
                    message: format!(
                        "node {} references parent {} which does not exist in conversation {}",
                        current.id, parent_id, conv_id
                    ),
                })?;
                let parent_parent = parent.parent_message_id.as_deref().and_then(|g| by_id.get(g).copied());
                if is_branching_point(parent, parent_parent) {
                    let viewed = bvcv.get(&parent_id).copied().ok_or_else(|| BvcvValidationFailure::Check {
                        offending_node_id: Some(parent_id.clone()),
                        message: format!(
                            "branch_viewed_child_variant is missing an entry for branching-point node {} (conversation {})",
                            parent_id, conv_id
                        ),
                    })?;
                    if viewed != current.variant {
                        return Err(BvcvValidationFailure::Check {
                            offending_node_id: Some(parent_id.clone()),
                            message: format!(
                                "branch_viewed_child_variant[{}] = {} does not match child's variant {}",
                                parent_id, viewed, current.variant
                            ),
                        });
                    }
                } else {
                    let is_synthetic = parent.role == "synthetic";
                    if current.variant != 0 && !(is_synthetic && current.variant == 1) {
                        return Err(BvcvValidationFailure::Check {
                            offending_node_id: None,
                            message: format!(
                                "node {} is a child of non-branching-point node {} but has variant {} (expected 0, or 1 under a synthetic notice)",
                                current.id, parent_id, current.variant
                            ),
                        });
                    }
                    if bvcv.contains_key(&parent_id) {
                        return Err(BvcvValidationFailure::Check {
                            offending_node_id: Some(parent_id.clone()),
                            message: format!(
                                "non-branching-point node {} (conversation {}) must not carry a branch_viewed_child_variant key",
                                parent_id, conv_id
                            ),
                        });
                    }
                }
                current = parent;
            }
            None
        }
        PathCheck::SelectedPath => {
            let mut path: Vec<(String, i64)> = Vec::new();
            let mut current: Option<&BvcvRow> = rows.iter().find(|r| r.parent_message_id.is_none());
            while let Some(row) = current {
                path.push((row.id.clone(), row.variant));
                let row_parent = row.parent_message_id.as_deref().and_then(|p| by_id.get(p).copied());
                if is_branching_point(row, row_parent) {
                    current = bvcv.get(&row.id).and_then(|v| children.get(&row.id).and_then(|m| m.get(v))).copied();
                } else {
                    current = children.get(&row.id).and_then(|m| m.get(&0).or_else(|| m.get(&1))).copied();
                }
            }
            Some(path)
        }
        PathCheck::None => None,
    };

    Ok(ValidatedBvcv { rows, selected_path })
}

/// Read the STORED dense bvcv map for a conversation: every branching-point
/// node with ≥1 child → its stored `branch_viewed_child_variant`. This is the
/// authoritative post-op navigation state (the module header's dense in /
/// dense out invariant: "stored map == response map" after every edit op).
///
/// Used by the branch response, which must carry the post-op stored map —
/// NOT the run-start request payload — because a mid-run client view flush
/// (PUT /view) may have re-pointed the branch point (or other points) to a
/// different sibling after the run started.
pub async fn stored_dense_bvcv(state: &Arc<AppState>, conv_id: &str) -> AppResult<BvcvMap> {
    let rows = sqlx::query_as!(
        BvcvRow,
        "SELECT id, variant, parent_message_id, role, run_id, provisional, branch_viewed_child_variant FROM conversation_messages WHERE conversation_id = ?",
        conv_id
    )
    .fetch_all(&state.db)
    .await
    .map_err(AppError::DatabaseError)?;

    let mut children: HashMap<&String, HashSet<i64>> = HashMap::new();
    for r in &rows {
        if let Some(p) = &r.parent_message_id {
            children.entry(p).or_default().insert(r.variant);
        }
    }
    let by_id: HashMap<&str, &BvcvRow> = rows.iter().map(|r| (r.id.as_str(), r)).collect();

    let mut dense: BvcvMap = HashMap::new();
    for r in &rows {
        if !children.contains_key(&r.id) {
            continue;
        }
        let parent = r.parent_message_id.as_deref().and_then(|p| by_id.get(p).copied());
        if is_branching_point(r, parent) {
            dense.insert(r.id.clone(), r.branch_viewed_child_variant);
        }
    }
    Ok(dense)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invariant_node_id_reads_structured_field() {
        let failure = BvcvValidationFailure::Check {
            offending_node_id: Some("node-abc".into()),
            message: "no marker here at all".into(),
        };
        assert_eq!(invariant_node_id(&failure, "conv-1"), "node-abc");
    }

    #[test]
    fn invariant_node_id_ignores_message_marker() {
        let failure = BvcvValidationFailure::Check {
            offending_node_id: None,
            message: "branch_viewed_child_variant[DECOY] = 5 but no child exists".into(),
        };
        assert_eq!(invariant_node_id(&failure, "conv-1"), "conv-1");
    }
}
