//! Prompt-cache marker support: the developer TTL setting (off/short/long) and
//! the branch-point input (user runs on the current path with ≥2 variant
//! children). Markers are wire-side only — computed per generation, never
//! stored in the DB.

use crate::content::ContentBlock;
use crate::error::{AppError, AppResult};
use crate::llm::{Message, MessageRole};
use sqlx::sqlite::SqlitePool;

/// Named per-provider TTL values (no magic strings at the call sites).
pub const ANTHROPIC_CACHE_TYPE: &str = "ephemeral";
/// `short` setting: Anthropic 5 min TTL (accepted literally per the reference,
/// so it is always emitted explicitly).
pub const ANTHROPIC_TTL_SHORT: &str = "5m";
/// `long` setting: Anthropic 1 h TTL.
pub const ANTHROPIC_TTL_LONG: &str = "1h";
/// OpenAI explicit-cache mode (both the top-level `prompt_cache_options` and
/// the per-breakpoint `prompt_cache_breakpoint`).
pub const OPENAI_CACHE_MODE: &str = "explicit";
/// `short` setting: OpenAI 30 min per-breakpoint TTL. (Always emitted
/// explicitly — the per-breakpoint ttl accepts 30m, unlike the top-level
/// `prompt_cache_options.ttl` which is 30m-only and therefore always omitted.)
pub const OPENAI_TTL_SHORT: &str = "30m";
/// `long` setting: OpenAI 12 h per-breakpoint TTL (the top-level
/// `prompt_cache_options.ttl` is 30m-only per the reference — it is omitted).
pub const OPENAI_TTL_LONG: &str = "12h";

/// The developer prompt-cache TTL setting (frontend top-bar `<select>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheTtl {
    /// Zero breakpoints on both dialects (also the user-facing escape hatch
    /// for picky servers). Anthropic: byte-identical to the pre-marker wire.
    /// OpenAI: `prompt_cache_options: {mode: "explicit"}` is still emitted —
    /// explicit mode with zero breakpoints actively suppresses the provider's
    /// implicit cache.
    Off,
    /// Always explicit values: Anthropic 5 min (`ttl: "5m"`), OpenAI 30 min
    /// (per-breakpoint `ttl: "30m"`).
    Short,
    /// Extended: Anthropic 1 h (`ttl: "1h"`), OpenAI 12 h (per-breakpoint
    /// `ttl: "12h"`).
    Long,
}

impl CacheTtl {
    /// `None` (absent) → the documented default `short`; invalid → a validation
    /// error naming the allowed values.
    pub fn parse(raw: Option<&str>) -> Result<Self, AppError> {
        match raw {
            None => Ok(Self::Short),
            Some(s) => match s {
                "off" => Ok(Self::Off),
                "short" => Ok(Self::Short),
                "long" => Ok(Self::Long),
                other => Err(AppError::ValidationError(format!(
                    "invalid cache_ttl `{other}` — allowed values: off, short, long"
                ))),
            },
        }
    }
}

/// One branch point: a user run on the current path with ≥2 variant children.
/// `node_ids` is the run's path segment (the U node and any synthetic notices
/// up to, not including, the first assistant/tool_use node) in path order; the
/// marker plan correlates the segment onto wire messages via `Message::source_id`.
/// `depth` is the U node's index in the path (higher = closer to the leaf; the
/// tie-break for equal variant counts).
#[derive(Clone)]
pub struct BranchPoint {
    pub node_ids: Vec<String>,
    pub variant_count: i64,
    pub depth: usize,
}

impl BranchPoint {
    /// The two selected branch points: highest variant count first, ties broken
    /// by depth (deeper wins). At most two; fewer when fewer runs qualify.
    pub fn select_top(points: &[BranchPoint]) -> Vec<&BranchPoint> {
        let mut ranked: Vec<&BranchPoint> = points.iter().collect();
        ranked.sort_by(|a, b| b.variant_count.cmp(&a.variant_count).then_with(|| b.depth.cmp(&a.depth)));
        ranked.truncate(2);
        ranked
    }
}

/// Variant child count per user run on the current path. `path_roles` is the
/// current path (ROOT→LEAF) as (node id, role) pairs. A run's anchor region is
/// {U} ∪ {synthetic children of U} ∪ {synthetic children of those}; the variant
/// count is the number of assistant/tool_use nodes parented into that region.
/// (Depth is bounded at two synthetic hops by the run structure verified in
/// `branching.rs`.) Only runs with ≥2 variants are returned.
pub async fn compute_branch_points(pool: &SqlitePool, path_roles: &[(String, String)]) -> AppResult<Vec<BranchPoint>> {
    let mut points = Vec::new();
    for (i, (id, role)) in path_roles.iter().enumerate() {
        if role != "user" {
            continue;
        }
        let variant_count = sqlx::query_scalar!(
            "SELECT COUNT(*) FROM conversation_messages h
             WHERE h.role IN ('assistant', 'tool_use')
               AND h.parent_message_id IN (
                 SELECT ? AS id
                 UNION SELECT id FROM conversation_messages WHERE parent_message_id = ? AND role = 'synthetic'
                 UNION SELECT n.id FROM conversation_messages n
                        JOIN conversation_messages np ON np.id = n.parent_message_id
                        WHERE np.parent_message_id = ? AND n.role = 'synthetic' AND np.role = 'synthetic'
               )",
            id.as_str(),
            id.as_str(),
            id.as_str()
        )
        .fetch_one(pool)
        .await
        .map_err(AppError::DatabaseError)?;
        if variant_count < 2 {
            continue;
        }
        // The run's path segment: from the U node up to (not including) the
        // first assistant/tool_use node — the run's notices (if any) ride in
        // the segment, the assistant head does not.
        let end = path_roles[i + 1..]
            .iter()
            .position(|(_, r)| matches!(r.as_str(), "assistant" | "tool_use"))
            .map(|k| i + 1 + k)
            .unwrap_or(path_roles.len());
        let node_ids: Vec<String> = path_roles[i..end].iter().map(|(nid, _)| nid.clone()).collect();
        points.push(BranchPoint { node_ids, variant_count, depth: i });
    }
    Ok(points)
}

/// The last markable block index within one wire message, or `None` when the
/// message can't carry a marker (its role is outside the dialect's eligible
/// set, or it has no markable block — thinking blocks and empty text are
/// unmarkable on both dialects).
fn last_markable_block(m: &Message, eligible_role: bool, markable: &dyn Fn(&ContentBlock) -> bool) -> Option<usize> {
    if !eligible_role {
        return None;
    }
    m.content.iter().rposition(markable)
}

/// The (wire message index, block index) positions of the slot 2–4 markers,
/// computed from the FINAL wire message list (post coalesce): the tail (walk
/// back from the end over ineligible / unmarkable messages) plus up to two
/// branch-point markers (the last eligible markable wire message whose
/// `source_id` falls in the run's node-id set). Coincident positions are
/// deduped; the result holds at most 3 positions (tail + 2 branches), so with
/// slot 1 the total never exceeds the provider 4-breakpoint cap.
pub fn message_marker_positions(
    messages: &[Message],
    branch_points: &[BranchPoint],
    eligible_role: &dyn Fn(MessageRole) -> bool,
    markable: &dyn Fn(&ContentBlock) -> bool,
) -> Vec<(usize, usize)> {
    let mut positions: Vec<(usize, usize)> = Vec::new();
    for (i, m) in messages.iter().enumerate().rev() {
        if let Some(b) = last_markable_block(m, eligible_role(m.role), markable) {
            positions.push((i, b));
            break;
        }
    }
    for bp in BranchPoint::select_top(branch_points) {
        let mut found = None;
        for (i, m) in messages.iter().enumerate() {
            let in_run = m.source_id.as_deref().map(|id| bp.node_ids.iter().any(|n| n == id)).unwrap_or(false);
            if in_run {
                if let Some(b) = last_markable_block(m, eligible_role(m.role), markable) {
                    found = Some((i, b));
                }
            }
        }
        if let Some(pos) = found {
            if !positions.contains(&pos) {
                positions.push(pos);
            }
        }
    }
    positions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_ttl_parse() {
        assert_eq!(CacheTtl::parse(None).unwrap(), CacheTtl::Short);
        assert_eq!(CacheTtl::parse(Some("off")).unwrap(), CacheTtl::Off);
        assert_eq!(CacheTtl::parse(Some("short")).unwrap(), CacheTtl::Short);
        assert_eq!(CacheTtl::parse(Some("long")).unwrap(), CacheTtl::Long);
        let err = CacheTtl::parse(Some("eternal")).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("eternal") && msg.contains("off, short, long"),
            "invalid value must name the input and the allowed values: {msg}"
        );
    }

    #[test]
    fn select_top_counts_desc_depth_tiebreak() {
        let a = BranchPoint { node_ids: vec!["u1".into()], variant_count: 2, depth: 0 };
        let b = BranchPoint { node_ids: vec!["u2".into()], variant_count: 3, depth: 1 };
        let c = BranchPoint { node_ids: vec!["u3".into()], variant_count: 3, depth: 5 };
        let d = BranchPoint { node_ids: vec!["u4".into()], variant_count: 1, depth: 9 };
        let all = [a.clone(), b.clone(), c.clone(), d.clone()];
        let top = BranchPoint::select_top(&all);
        assert_eq!(
            top.iter().map(|p| &p.node_ids).collect::<Vec<_>>(),
            vec![&vec!["u3".to_string()], &vec!["u2".to_string()]]
        );
    }
}
