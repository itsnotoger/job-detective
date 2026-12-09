use crate::content::ContentBlock;
use crate::error::{AppError, AppResult};
use crate::llm::{Message, MessageRole};
use sqlx::sqlite::SqlitePool;

pub const ANTHROPIC_CACHE_TYPE: &str = "ephemeral";
pub const ANTHROPIC_TTL_SHORT: &str = "5m";
pub const ANTHROPIC_TTL_LONG: &str = "1h";
pub const OPENAI_CACHE_MODE: &str = "explicit";
pub const OPENAI_TTL_SHORT: &str = "30m";
pub const OPENAI_TTL_LONG: &str = "12h";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheTtl {
    Off,
    Short,
    Long,
}

impl CacheTtl {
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

#[derive(Clone)]
pub struct BranchPoint {
    pub node_ids: Vec<String>,
    pub variant_count: i64,
    pub depth: usize,
}

impl BranchPoint {
    pub fn select_top(points: &[BranchPoint]) -> Vec<&BranchPoint> {
        let mut ranked: Vec<&BranchPoint> = points.iter().collect();
        ranked.sort_by(|a, b| b.variant_count.cmp(&a.variant_count).then_with(|| b.depth.cmp(&a.depth)));
        ranked.truncate(2);
        ranked
    }
}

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

fn last_markable_block(m: &Message, eligible_role: bool, markable: &dyn Fn(&ContentBlock) -> bool) -> Option<usize> {
    if !eligible_role {
        return None;
    }
    m.content.iter().rposition(markable)
}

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
