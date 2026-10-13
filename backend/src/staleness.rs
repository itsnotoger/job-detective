//! 0043 application-staleness notices.
//!
//! Before every assistant generation in the chat handler, the active path is
//! scanned for `@@jd-app` markers (written by the `get_application` tool,
//! plan 0043 Inc 3). For every referenced application whose
//! `applications.revision` bumped after the model last observed it, a single
//! standalone `synthetic` notice node is inserted between the current
//! assistant leaf and the new user turn — a tail append, so the message
//! prefix and the system prompt stay untouched (prefix cache stable).
//!
//! Marker grammar (one self-contained line per application, spelled-out keys):
//! ```text
//! @@jd-app <uuid> read    observed:<n>
//! @@jd-app <uuid> write   observed:<n>
//! @@jd-app <uuid> notice  observed:<o> notified:<n>
//! @@jd-app <uuid> removed observed:<o>
//! ```
//! `observed:<n>` is the revision the model's knowledge is at; `notified:<n>`
//! is the revision the model was alerted to (notice/removed lines only).
//! Per uuid: `observed_rev = max observed` across ALL its lines;
//! `notified_rev = max notified` (absent → 0). A stale-app notice line is
//! injected iff `db_rev > observed_rev AND db_rev > notified_rev` (that line
//! stamps `notified := db_rev`, which is what a re-scan of the notice itself
//! sees). A tracked id absent from the DB gets a `removed` line (once per
//! path). Only applications with ≥1 marker on the path are tracked — a
//! never-referenced application produces no marker and no noise.
//!
//! The decision logic is pure (`parse_marker`, `scan_markers`,
//! `decide_notices`) and unit-tested without a DB; only `live_revisions` and
//! `compute_notice` touch the database.

use std::collections::HashMap;

use crate::content::{system_notice, ContentBlock};
use crate::db::{AppState, ProviderType};
use crate::error::AppError;

/// A parsed `@@jd-app` marker line: `(uuid, observed, notified, is_removed,
/// is_write)` — [`parse_marker`]'s return tuple.
pub type ParsedMarker = (String, Option<i64>, Option<i64>, bool, bool);

/// Parse one marker line into `(uuid, observed, notified, is_removed, is_write)`.
///
/// The line is split on whitespace. The first token MUST be `@@jd-app`
/// (else `None`); the second token is the uuid (empty → `None`); the third
/// token is the category (`read` / `write` / `notice` / `removed` — any other
/// third token → `None`). The remaining tokens are scanned for an
/// `observed:<n>` and a `notified:<n>` suffix parse; a token carrying one of
/// those prefixes whose suffix is not a valid `i64` makes the line invalid
/// (`None`) — no silent default. `read`/`write` lines carry `notified = None`;
/// `is_removed` is true iff the category is `removed`; `is_write` is true iff
/// the category is `write` (plan 0045: fork's path-derived membership scans
/// for `write` markers — create / update / take_ownership all stamp them).
pub fn parse_marker(line: &str) -> Option<ParsedMarker> {
    let mut tokens = line.split_whitespace();
    if tokens.next()? != "@@jd-app" {
        return None;
    }
    let uuid = tokens.next()?.to_string();
    if uuid.is_empty() {
        return None;
    }
    let category = tokens.next()?;
    let is_removed = category == "removed";
    let is_write = category == "write";
    if !matches!(category, "read" | "write" | "notice" | "removed") {
        return None;
    }
    let mut observed: Option<i64> = None;
    let mut notified: Option<i64> = None;
    for token in tokens {
        if let Some(suffix) = token.strip_prefix("observed:") {
            observed = Some(suffix.parse().ok()?);
        } else if let Some(suffix) = token.strip_prefix("notified:") {
            notified = Some(suffix.parse().ok()?);
        }
    }
    Some((uuid, observed, notified, is_removed, is_write))
}

/// The accumulated marker state for one application uuid on a path.
/// `observed` / `notified` are the max across all of the uuid's marker lines
/// (default 0 when absent); `removed_seen` records a `removed` line;
/// `write_seen` records a `write` line (plan 0045: fork's path-derived
/// membership re-links exactly the apps whose path carried a `write` marker).
#[derive(Default, Clone, Copy)]
pub struct AppRecord {
    pub observed: i64,
    pub notified: i64,
    pub removed_seen: bool,
    pub write_seen: bool,
}

/// Scan a list of per-message block lists for `@@jd-app` markers and
/// accumulate the per-uuid state. `Text` blocks are scanned by their `text`;
/// `ToolResult` blocks by their `content` (tool output is where the
/// `get_application` marker lives); `Reasoning` / `ToolUse` blocks are
/// skipped. Matching lines update the uuid's record with max semantics, and a
/// `removed` line sets `removed_seen`.
///
/// This is the core scan over raw block lists (the role / content_type are
/// irrelevant to it); `scan_markers` adapts the decoded-history shape onto it.
pub fn scan_block_lists(block_lists: &[&[ContentBlock]]) -> HashMap<String, AppRecord> {
    let mut records: HashMap<String, AppRecord> = HashMap::new();
    for blocks in block_lists {
        for block in *blocks {
            let text = match block {
                ContentBlock::Text { text } => text.as_str(),
                ContentBlock::ToolResult { content, .. } => content.as_str(),
                _ => continue,
            };
            for line in text.lines() {
                if let Some((uuid, observed, notified, is_removed, is_write)) = parse_marker(line) {
                    let rec = records.entry(uuid).or_default();
                    if let Some(o) = observed {
                        rec.observed = rec.observed.max(o);
                    }
                    if let Some(n) = notified {
                        rec.notified = rec.notified.max(n);
                    }
                    if is_removed {
                        rec.removed_seen = true;
                    }
                    if is_write {
                        rec.write_seen = true;
                    }
                }
            }
        }
    }
    records
}

/// Scan a decoded history for `@@jd-app` markers and accumulate the per-uuid
/// state. Each history entry is `(role, content_type, blocks)`; the role and
/// content_type are irrelevant to the scan — see `scan_block_lists`.
pub fn scan_markers(history: &[(String, String, Vec<ContentBlock>)]) -> HashMap<String, AppRecord> {
    let lists: Vec<&[ContentBlock]> = history.iter().map(|(_, _, blocks)| blocks.as_slice()).collect();
    scan_block_lists(&lists)
}

/// Test-only seam (0103, DD-A): parse the `[MOCK_FORCE_STALENESS: …]`
/// marker out of a decoded history.
///
/// Scans the `Text` blocks of ANY role (the DD5 scan path is
/// `[N_user, U1]`, so the marker cannot be restricted to the first user
/// message) for `[MOCK_FORCE_STALENESS: <uuid1>[, <uuid2>…]]` — the
/// format mirrors `[MOCK_APP_REFETCH: …]` (see `llm/mock.rs`). Returns
/// the uuids found, in scan order; malformed segments (empty or
/// non-UUID) are skipped, not errors (precedent: `parse_marker`'s
/// tolerance). Duplicates are harmless — `compute_notice` feeds them
/// into a `HashMap`.
pub(crate) fn parse_force_staleness(history: &[(String, String, Vec<ContentBlock>)]) -> Vec<String> {
    let lists: Vec<&[ContentBlock]> = history.iter().map(|(_, _, blocks)| blocks.as_slice()).collect();
    let mut uuids: Vec<String> = Vec::new();
    for blocks in lists.iter() {
        for block in blocks.iter() {
            let text = match block {
                ContentBlock::Text { text } => text.as_str(),
                _ => continue,
            };
            for line in text.lines() {
                if let Some(after) = line.split("[MOCK_FORCE_STALENESS:").nth(1) {
                    let payload = after.split(']').next().unwrap_or_default();
                    for segment in payload.split(',') {
                        let segment = segment.trim();
                        if !segment.is_empty() && uuid::Uuid::parse_str(segment).is_ok() {
                            uuids.push(segment.to_string());
                        }
                    }
                }
            }
        }
    }
    uuids
}

/// Decide which marker lines the notice carries. PURE.
///
/// `referenced` maps uuid → accumulated path state; `live` maps uuid →
/// current DB revision and contains ONLY applications that exist. Iteration
/// is sorted by uuid (deterministic output). Per uuid:
/// - `removed_seen` → skip (already notified of removal; once per path).
/// - in `live`: a `notice` line iff `db > observed && db > notified` (the
///   line stamps `notified := db`).
/// - not in `live` (tracked id deleted from the DB): a `removed` line.
pub fn decide_notices(referenced: &HashMap<String, AppRecord>, live: &HashMap<String, i64>) -> Vec<String> {
    let mut uuids: Vec<&String> = referenced.keys().collect();
    uuids.sort();
    let mut lines: Vec<String> = Vec::new();
    for uuid in uuids {
        let rec = &referenced[uuid];
        if rec.removed_seen {
            continue;
        }
        match live.get(uuid) {
            Some(db) => {
                if db > &rec.observed && db > &rec.notified {
                    lines.push(format!("@@jd-app {uuid} notice observed:{} notified:{}", rec.observed, db));
                }
            }
            None => {
                lines.push(format!("@@jd-app {uuid} removed observed:{}", rec.observed));
            }
        }
    }
    lines
}

/// The current DB revisions for the given application ids, as a uuid →
/// revision map containing ONLY rows that exist. One query with a dynamic
/// `IN` clause: the placeholder count is data-driven (the id set comes from
/// the path scan at runtime), so runtime binding is the legitimate shape
/// here — this is NOT a static `sqlx::query!` query.
async fn live_revisions(state: &AppState, uuids: &[String]) -> Result<HashMap<String, i64>, AppError> {
    if uuids.is_empty() {
        return Ok(HashMap::new());
    }
    let placeholders = vec!["?"; uuids.len()].join(", ");
    let sql = format!("SELECT id, revision FROM applications WHERE id IN ({placeholders})");
    // SqlSafeStr audit: the only dynamic piece is a repetition of literal
    // `?` placeholders (never a value); every id travels as a bind parameter
    // below, so the assembled string cannot carry injected SQL.
    let mut query = sqlx::query_as::<sqlx::Sqlite, (String, i64)>(sqlx::AssertSqlSafe(sql));
    for uuid in uuids {
        query = query.bind(uuid);
    }
    let rows = query.fetch_all(&state.db).await?;
    Ok(rows.into_iter().collect())
}

/// Compute the staleness notice for the active path, if any.
///
/// (a) Scan the path for markers — no apps referenced → `None` (no noise,
/// no DB hit). (b) Fetch the live revisions of the referenced ids. (c) Decide
/// the marker lines — none stale and none removed → `None`. (d) Otherwise
/// return a single `Text` block whose body is the one-line preamble followed
/// by one marker line per stale/removed app. The marker lines round-trip:
/// a subsequent scan re-parses the notice's own `notified`/`observed` values,
/// which is what keeps the notice from re-firing at the same revision.
pub async fn compute_notice(
    state: &AppState,
    history: &[(String, String, Vec<ContentBlock>)],
) -> Result<Option<Vec<ContentBlock>>, AppError> {
    let mut referenced = scan_markers(history);
    // Test-only seam (0103, DD-A): under the mock provider, a
    // `[MOCK_FORCE_STALENESS: …]` marker in the scanned history seeds a
    // default `{observed: 0, notified: 0}` record for each uuid, so the
    // REAL pipeline (`live_revisions` → `decide_notices`) fires a real
    // staleness notice without an actual `@@jd-app` marker on the path.
    // `or_default()` keeps a real marker's record when one exists (real
    // observation wins). On the non-mock path only the condition is
    // evaluated — the force scan never runs.
    if state.provider_type == ProviderType::Mock {
        for uuid in parse_force_staleness(history) {
            referenced.entry(uuid).or_default();
        }
    }
    if referenced.is_empty() {
        return Ok(None);
    }
    let uuids: Vec<String> = referenced.keys().cloned().collect();
    let live = live_revisions(state, &uuids).await?;
    let lines = decide_notices(&referenced, &live);
    if lines.is_empty() {
        return Ok(None);
    }
    // D7: the `[System notice]` preamble is owned by `system_notice` (the
    // single owner of the convention). The rendered text stays byte-identical
    // to the pre-D7 notice — `system_notice(body)` is exactly the old hand-
    // typed `String::from("[System notice] " + body)`.
    let mut body = system_notice("Application data changed since you last saw it:");
    for line in &lines {
        body.push('\n');
        body.push_str(line);
    }
    Ok(Some(vec![ContentBlock::Text { text: body }]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> ContentBlock {
        ContentBlock::Text { text: s.to_string() }
    }

    fn tool_result(content: &str) -> ContentBlock {
        ContentBlock::ToolResult { tool_use_id: "tu_1".to_string(), content: content.to_string(), is_error: false }
    }

    #[test]
    fn parse_marker_reads_all_four_categories() {
        let (uuid, observed, notified, removed, is_write) =
            parse_marker("@@jd-app 11111111-2222-3333-4444-555555555555 read observed:3").unwrap();
        assert_eq!(uuid, "11111111-2222-3333-4444-555555555555");
        assert_eq!(observed, Some(3));
        assert_eq!(notified, None);
        assert!(!removed);
        assert!(!is_write);

        let (uuid, observed, notified, removed, is_write) = parse_marker("@@jd-app u2 write observed:7").unwrap();
        assert_eq!(uuid, "u2");
        assert_eq!(observed, Some(7));
        assert_eq!(notified, None);
        assert!(!removed);
        assert!(is_write);

        let (uuid, observed, notified, removed, is_write) =
            parse_marker("@@jd-app u3 notice observed:1 notified:2").unwrap();
        assert_eq!(uuid, "u3");
        assert_eq!(observed, Some(1));
        assert_eq!(notified, Some(2));
        assert!(!removed);
        assert!(!is_write);

        let (uuid, observed, notified, removed, is_write) = parse_marker("@@jd-app u4 removed observed:5").unwrap();
        assert_eq!(uuid, "u4");
        assert_eq!(observed, Some(5));
        assert_eq!(notified, None);
        assert!(removed);
        assert!(!is_write);
    }

    #[test]
    fn parse_marker_rejects_non_marker_lines_and_bad_categories() {
        // Not a marker line at all.
        assert!(parse_marker("hello world").is_none());
        assert!(parse_marker("").is_none());
        // Wrong sentinel.
        assert!(parse_marker("@@jd-appl u1 read observed:1").is_none());
        // Bad category (a fourth token that is not a known category).
        assert!(parse_marker("@@jd-app u1 fetch observed:1").is_none());
        // Missing category entirely.
        assert!(parse_marker("@@jd-app u1").is_none());
        // Malformed suffix after a known prefix → the line is invalid,
        // never a silent default.
        assert!(parse_marker("@@jd-app u1 read observed:abc").is_none());
        assert!(parse_marker("@@jd-app u1 notice observed:1 notified:x").is_none());
    }

    #[test]
    fn scan_markers_accumulates_max_per_uuid_and_scans_tool_results() {
        let history: Vec<(String, String, Vec<ContentBlock>)> = vec![
            (
                "assistant".to_string(),
                "text".to_string(),
                vec![text("some prose\n@@jd-app u1 read observed:1\nmore prose")],
            ),
            (
                "tool_result".to_string(),
                "tool_result".to_string(),
                vec![
                    text("unrelated line"),
                    tool_result("@@jd-app u1 read observed:4\n{\"id\":\"u1\"}"),
                    // u2 appears twice → max observed = 2.
                    text("@@jd-app u2 read observed:2"),
                    text("@@jd-app u2 read observed:1"),
                ],
            ),
            (
                "assistant".to_string(),
                "text".to_string(),
                // Reasoning / ToolUse blocks are skipped, even with markers inside.
                vec![
                    ContentBlock::Reasoning { text: "@@jd-app u3 read observed:9".to_string(), signature: None },
                    ContentBlock::ToolUse {
                        id: "tu_x".to_string(),
                        name: "get_application".to_string(),
                        input: serde_json::json!({"id": "u3"}),
                    },
                ],
            ),
            (
                "synthetic".to_string(),
                "text".to_string(),
                // A prior notice line contributes both observed and notified.
                vec![text("@@jd-app u4 notice observed:1 notified:2")],
            ),
        ];

        let records = scan_markers(&history);

        let u1 = records.get("u1").unwrap();
        assert_eq!(u1.observed, 4); // max(1, 4)
        assert_eq!(u1.notified, 0);
        assert!(!u1.removed_seen);

        let u2 = records.get("u2").unwrap();
        assert_eq!(u2.observed, 2); // max(2, 1)
        assert_eq!(u2.notified, 0);

        // u3 lives only in skipped blocks → absent entirely.
        assert!(!records.contains_key("u3"));

        let u4 = records.get("u4").unwrap();
        assert_eq!(u4.observed, 1);
        assert_eq!(u4.notified, 2);
    }

    #[test]
    fn scan_markers_with_no_markers_is_empty() {
        let history: Vec<(String, String, Vec<ContentBlock>)> = vec![
            ("user".to_string(), "text".to_string(), vec![text("plain question")]),
            ("assistant".to_string(), "text".to_string(), vec![text("plain answer")]),
        ];
        assert!(scan_markers(&history).is_empty());
    }

    fn rec(observed: i64, notified: i64, removed_seen: bool) -> AppRecord {
        AppRecord {
            observed,
            notified,
            removed_seen,
            // The notice-decision tests never exercise write markers (plan
            // 0045) — the default `false` keeps the helper 3-arg.
            write_seen: false,
        }
    }

    #[test]
    fn decide_notices_fires_for_a_stale_app() {
        let mut referenced = HashMap::new();
        referenced.insert("u1".to_string(), rec(1, 0, false));
        let mut live = HashMap::new();
        live.insert("u1".to_string(), 2);

        let lines = decide_notices(&referenced, &live);
        assert_eq!(lines, vec!["@@jd-app u1 notice observed:1 notified:2".to_string()]);
    }

    #[test]
    fn decide_notices_is_quiet_when_observed_reaches_db() {
        let mut referenced = HashMap::new();
        referenced.insert("u1".to_string(), rec(2, 0, false));
        let mut live = HashMap::new();
        live.insert("u1".to_string(), 2);

        assert!(decide_notices(&referenced, &live).is_empty());
    }

    #[test]
    fn decide_notices_sorts_multiple_stale_apps_by_uuid() {
        let mut referenced = HashMap::new();
        referenced.insert("u-b".to_string(), rec(1, 0, false));
        referenced.insert("u-a".to_string(), rec(0, 0, false));
        let mut live = HashMap::new();
        live.insert("u-b".to_string(), 3);
        live.insert("u-a".to_string(), 5);

        let lines = decide_notices(&referenced, &live);
        assert_eq!(
            lines,
            vec![
                "@@jd-app u-a notice observed:0 notified:5".to_string(),
                "@@jd-app u-b notice observed:1 notified:3".to_string(),
            ]
        );
    }

    #[test]
    fn decide_notices_is_quiet_after_refetch_and_notice() {
        // A uuid with BOTH a notice line (notified=2) and a re-fetch marker
        // (observed=2) at db_rev=2: both axes reached the DB revision → quiet.
        let mut referenced = HashMap::new();
        referenced.insert("u1".to_string(), rec(2, 2, false));
        let mut live = HashMap::new();
        live.insert("u1".to_string(), 2);

        assert!(decide_notices(&referenced, &live).is_empty());
    }

    #[test]
    fn decide_notices_flags_a_removed_app_once() {
        // Tracked id absent from the live set, never removed-notified → one
        // removed line.
        let mut referenced = HashMap::new();
        referenced.insert("u1".to_string(), rec(1, 0, false));
        let live = HashMap::new();

        let lines = decide_notices(&referenced, &live);
        assert_eq!(lines, vec!["@@jd-app u1 removed observed:1".to_string()]);

        // Once the removed line is on the path (removed_seen), it is quiet.
        let mut referenced = HashMap::new();
        referenced.insert("u1".to_string(), rec(1, 0, true));
        assert!(decide_notices(&referenced, &live).is_empty());
    }

    const FORCE_APP: &str = "11111111-2222-3333-4444-555555555555";

    #[test]
    fn parse_force_staleness_extracts_uuids_and_skips_malformed_segments() {
        let history: Vec<(String, String, Vec<ContentBlock>)> = vec![
            (
                "user".to_string(),
                "text".to_string(),
                vec![text(&format!(
                    "[MOCK_FORCE_STALENESS: {FORCE_APP}, 22222222-3333-4444-5555-666666666666]"
                ))],
            ),
            (
                "synthetic".to_string(),
                "text".to_string(),
                // Malformed segments (empty, non-UUID) are skipped, not
                // errors — the valid ones still come through.
                vec![text(
                    "[MOCK_FORCE_STALENESS: ,33333333-4444-5555-6666-777777777777,not-a-uuid,,44444444-5555-6666-7777-888888888888 ]",
                )],
            ),
            (
                "tool_result".to_string(),
                "tool_result".to_string(),
                // Only Text blocks are scanned — a marker in a ToolResult
                // (or Reasoning / ToolUse) is invisible to the seam.
                vec![tool_result(&format!("[MOCK_FORCE_STALENESS: {FORCE_APP}]"))],
            ),
        ];

        assert_eq!(
            parse_force_staleness(&history),
            vec![
                FORCE_APP.to_string(),
                "22222222-3333-4444-5555-666666666666".to_string(),
                "33333333-4444-5555-6666-777777777777".to_string(),
                "44444444-5555-6666-7777-888888888888".to_string(),
            ]
        );
    }

    #[test]
    fn parse_force_staleness_is_empty_without_the_marker() {
        let history: Vec<(String, String, Vec<ContentBlock>)> = vec![
            (
                "user".to_string(),
                "text".to_string(),
                vec![text(&format!("plain question @@jd-app {FORCE_APP} read observed:1"))],
            ),
            ("assistant".to_string(), "text".to_string(), vec![text("plain answer")]),
        ];
        assert!(parse_force_staleness(&history).is_empty());
    }

    #[test]
    fn forced_uuid_with_default_record_fires_a_staleness_notice() {
        // The seam's contribution at the referenced-map level (what
        // `compute_notice` does for the mock provider): scan_markers finds
        // nothing (no `@@jd-app` marker on the path), and the force marker
        // seeds a default record — from there the pure `decide_notices`
        // fires a real notice line for a live revision.
        let history: Vec<(String, String, Vec<ContentBlock>)> = vec![(
            "user".to_string(),
            "text".to_string(),
            vec![text(&format!("analyze this [MOCK_FORCE_STALENESS: {FORCE_APP}]"))],
        )];
        let mut referenced = scan_markers(&history);
        assert!(referenced.is_empty());
        for uuid in parse_force_staleness(&history) {
            referenced.entry(uuid).or_default();
        }
        assert!(referenced.get(FORCE_APP).unwrap().observed == 0);

        let mut live = HashMap::new();
        live.insert(FORCE_APP.to_string(), 3);
        let lines = decide_notices(&referenced, &live);
        assert_eq!(lines, vec![format!("@@jd-app {FORCE_APP} notice observed:0 notified:3")]);
    }

    #[test]
    fn forced_uuid_with_a_real_marker_keeps_the_observed_revision() {
        // `or_default()` keeps a real marker's record when one exists — the
        // real observation wins over the forced default.
        let history: Vec<(String, String, Vec<ContentBlock>)> = vec![
            ("user".to_string(), "text".to_string(), vec![text(&format!("[MOCK_FORCE_STALENESS: {FORCE_APP}]"))]),
            ("assistant".to_string(), "text".to_string(), vec![text(&format!("@@jd-app {FORCE_APP} read observed:2"))]),
        ];
        let mut referenced = scan_markers(&history);
        for uuid in parse_force_staleness(&history) {
            referenced.entry(uuid).or_default();
        }
        assert!(referenced.get(FORCE_APP).unwrap().observed == 2);

        let mut live = HashMap::new();
        live.insert(FORCE_APP.to_string(), 3);
        let lines = decide_notices(&referenced, &live);
        assert_eq!(lines, vec![format!("@@jd-app {FORCE_APP} notice observed:2 notified:3")]);
    }
}
