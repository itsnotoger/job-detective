//! Value-level coalescing for raw import wire rows, run before deserializing
//! into `models::ImportApplicationInput`. Only unambiguous values are
//! transformed (enum case/trim folding, year-first dates, pure-digit numeric
//! strings), each transformation reports, and values that cannot be honestly
//! interpreted are hard-rejected exhaustively in one pass. Free text stays
//! raw; value ranges are the DB CHECK constraints' wall - never clamped,
//! except the one cross-field created_at <= date_applied clamp.

use serde_json::{Map, Value};

const GROUPS: [(&str, &[&str]); 8] = [
    (
        "identity_class",
        &[
            "company_name",
            "job_title",
            "normalized_role",
            "seniority",
            "work_arrangement",
            "employment_type",
            "industry",
            "company_size",
        ],
    ),
    (
        "posting",
        &[
            "job_description_text",
            "job_posting_url",
            "date_posted",
            "applicants",
            "commute_minutes",
            "compensation_listed",
            "location",
        ],
    ),
    (
        "prep",
        &[
            "discovery_source",
            "application_method",
            "referral_contact",
            "resume_version",
            "cover_letter_type",
            "work_sample_sent",
            "prep_time_minutes",
            "trial_minutes_spent",
        ],
    ),
    ("journey", &["action_state", "outcome", "next_action", "date_applied", "date_first_response"]),
    ("stages", &["stage_screen", "stage_interview_1", "stage_interview_2", "stage_interview_3", "stage_trial"]),
    (
        "ending_vibe",
        &[
            "rejection_reason_enum",
            "rejection_wording",
            "offer_details",
            "interview_key_takeaway",
            "vibe_user_to_company_score",
            "vibe_company_to_user_score",
        ],
    ),
    ("assessment", &["verdict_score", "company_score", "boilerplate", "integrity", "energy_draw"]),
    ("stamps", &["created_at", "date_last_activity", "nudge_count", "date_last_nudge"]),
];

fn is_known_group(name: &str) -> bool {
    GROUPS.iter().any(|(group, _)| *group == name)
}

fn group_of_leaf(leaf: &str) -> Option<&'static str> {
    GROUPS.iter().find(|(_, leaves)| leaves.contains(&leaf)).map(|(name, _)| *name)
}

fn leaves_of_group(name: &str) -> &'static [&'static str] {
    GROUPS.iter().find(|(group, _)| *group == name).map(|(_, leaves)| *leaves).unwrap_or(&[])
}

/// Reason-class token in the R1 report grammar `[coalesced] field: 'from' ->
/// 'to' (class)`; the `[coalesced]` prefix keeps it clear of `@@jd-app`
/// staleness markers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReasonClass {
    EnumFold,
    EnumCatchAll,
    DateNormalized,
    NumericCoerced,
    DateClamped,
}

impl ReasonClass {
    fn token(self) -> &'static str {
        match self {
            Self::EnumFold => "enum-fold",
            Self::EnumCatchAll => "enum-catch-all",
            Self::DateNormalized => "date-normalized",
            Self::NumericCoerced => "numeric-coerced",
            Self::DateClamped => "date-clamped",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoalesceEvent {
    pub field: String,
    pub from: String,
    pub to: String,
    pub class: ReasonClass,
}

impl CoalesceEvent {
    pub fn r1_line(&self) -> String {
        format!("[coalesced] {}: '{}' -> '{}' ({})", self.field, self.from, self.to, self.class.token())
    }
}

/// The outcome of coalescing one import row.
#[derive(Debug, Clone, PartialEq)]
pub struct CoalescedRow {
    /// The normalized wire object. Keys whose values were hard-rejected are
    /// removed, so an empty `rejections` makes `row` ready to deserialize
    /// into `models::ImportApplicationInput` as-is.
    pub row: Value,
    pub events: Vec<CoalesceEvent>,
    /// Exhaustive hard errors, aimed at the LLM model rather than the end
    /// user, so it can correct its whole row in one pass.
    pub rejections: Vec<String>,
}

/// Which coalescing policy a wire field is subject to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FieldKind {
    /// Subject to case/trim folding + catch-all-or-reject.
    Enum,
    /// Subject to year-first format sniffing + ISO normalization.
    Date,
    /// Pure-digit string coercion; everything else falls through to serde.
    Integer,
    /// Same coercion as Integer.
    Real,
    /// Raw-only: no vocabulary exists to coalesce onto.
    FreeText,
}

fn catch_all_value(field: &str) -> Option<&'static str> {
    match field {
        "discovery_source" => Some("other"),
        "company_size" => Some("unknown"),
        "rejection_reason_enum" => Some("unknown"),
        _ => None,
    }
}

/// The DB CHECK whitelist (migration 0001) per enum field; entries must stay
/// lowercase snake_case so trim+lowercase folding cannot collide.
fn enum_vocab(field: &str) -> Option<&'static [&'static str]> {
    match field {
        "seniority" => Some(&["entry", "mid", "senior", "lead_mgmt", "general"]),
        "work_arrangement" => Some(&["onsite", "hybrid", "remote"]),
        "employment_type" => Some(&["full_time", "part_time", "contract", "shift_temp"]),
        "discovery_source" => Some(&["linkedin", "indeed", "company_site", "referral", "agency", "walk_in", "other"]),
        "application_method" => Some(&["easy_apply", "ats_portal", "direct_email", "in_person"]),
        "cover_letter_type" => Some(&["none", "template", "light_edit", "tailored"]),
        "action_state" => Some(&["to_apply", "our_turn", "their_turn", "closed", "reopened"]),
        "outcome" => Some(&["offer_accepted", "offer_declined", "rejected", "withdrawn", "ghosted"]),
        "rejection_reason_enum" => Some(&[
            "automated",
            "filled_internally",
            "underqualified",
            "overqualified",
            "salary_mismatch",
            "location_schedule",
            "cancelled",
            "unknown",
        ]),
        "company_size" => Some(&["1-10", "11-50", "51-250", "251-1000", "1000+", "unknown"]),
        "boilerplate" | "energy_draw" => Some(&["low", "medium", "high"]),
        "integrity" => Some(&["performed", "mixed", "substantiated"]),
        "stage_screen" | "stage_interview_1" | "stage_interview_2" | "stage_interview_3" | "stage_trial" => {
            Some(&crate::models::STAGE_LABELS)
        }
        _ => None,
    }
}

fn classify(field: &str) -> Option<FieldKind> {
    match field {
        "seniority"
        | "work_arrangement"
        | "employment_type"
        | "discovery_source"
        | "application_method"
        | "cover_letter_type"
        | "action_state"
        | "outcome"
        | "rejection_reason_enum"
        | "company_size"
        | "boilerplate"
        | "integrity"
        | "energy_draw"
        | "stage_screen"
        | "stage_interview_1"
        | "stage_interview_2"
        | "stage_interview_3"
        | "stage_trial" => Some(FieldKind::Enum),
        "date_posted"
        | "date_applied"
        | "date_first_response"
        | "date_last_activity"
        | "created_at"
        | "date_last_nudge" => Some(FieldKind::Date),
        "applicants" | "commute_minutes" | "prep_time_minutes" | "nudge_count" | "trial_minutes_spent" => {
            Some(FieldKind::Integer)
        }
        "verdict_score" | "company_score" | "vibe_user_to_company_score" | "vibe_company_to_user_score" => {
            Some(FieldKind::Real)
        }
        "company_name"
        | "job_title"
        | "normalized_role"
        | "industry"
        | "location"
        | "job_description_text"
        | "job_posting_url"
        | "compensation_listed"
        | "referral_contact"
        | "resume_version"
        | "work_sample_sent"
        | "next_action"
        | "rejection_wording"
        | "offer_details"
        | "interview_key_takeaway" => Some(FieldKind::FreeText),
        _ => None,
    }
}

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a bool",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

fn render_vocab(vocab: &[&str]) -> String {
    vocab.iter().map(|v| format!("'{v}'")).collect::<Vec<_>>().join(", ")
}

fn event(field: &str, from: &str, to: impl Into<String>, class: ReasonClass) -> CoalesceEvent {
    CoalesceEvent { field: field.to_string(), from: from.to_string(), to: to.into(), class }
}

/// The write path must fail the whole call when `rejections` is non-empty,
/// passing every rejection through raw; when it is empty, `row` deserializes
/// straight into `models::ImportApplicationInput`.
pub fn coalesce_import_input(input: &Value) -> CoalescedRow {
    let mut events = Vec::new();
    let mut rejections = Vec::new();
    let mut row = Map::new();

    let map = match input {
        Value::Object(map) => map,
        other => {
            return CoalescedRow {
                row: Value::Null,
                events,
                rejections: vec![format!("import input must be a JSON object, got {}", json_type_name(other))],
            };
        }
    };

    let activity_log_entry = match map.get("activity_log_entry") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.trim().is_empty() => {
            rejections
                .push("activity_log_entry must not be blank: omit it instead of sending an empty string".to_string());
            None
        }
        Some(Value::String(s)) => Some(s.clone()),
        Some(other) => {
            rejections.push(format!("activity_log_entry expects a string, got {}", json_type_name(other)));
            None
        }
    };

    for (group_name, group_value) in map {
        if group_name == "activity_log_entry" {
            continue;
        }
        if !is_known_group(group_name) {
            rejections.push(format!(
                "unknown group '{group_name}': the import wire shape is eight group objects - identity_class, posting, prep, journey, stages, ending_vibe, assessment, stamps; id, revision and activity_log are machine-managed and never accepted"
            ));
            continue;
        }
        if group_value.is_null() {
            continue;
        }
        let Value::Object(leaves) = group_value else {
            rejections.push(format!("group '{group_name}' expects an object, got {}", json_type_name(group_value)));
            continue;
        };
        let members = leaves_of_group(group_name);
        let mut out_leaves = Map::new();
        for (leaf, value) in leaves {
            match (classify(leaf), group_of_leaf(leaf)) {
                (Some(kind), Some(owner)) if owner == group_name => {
                    if value.is_null() {
                        out_leaves.insert(leaf.clone(), Value::Null);
                        continue;
                    }
                    let transformed = match kind {
                        FieldKind::FreeText => Ok((value.clone(), None)),
                        FieldKind::Enum => match value {
                            Value::String(s) => transform_enum(leaf, s),
                            other => Err(format!("field '{leaf}' expects a string, got {}", json_type_name(other))),
                        },
                        FieldKind::Date => match value {
                            Value::String(s) => transform_date(leaf, s),
                            other => Err(format!("field '{leaf}' expects a string, got {}", json_type_name(other))),
                        },
                        FieldKind::Integer | FieldKind::Real => transform_numeric(leaf, value),
                    };
                    match transformed {
                        Ok((v, Some(ev))) => {
                            events.push(ev);
                            out_leaves.insert(leaf.clone(), v);
                        }
                        Ok((v, None)) => {
                            out_leaves.insert(leaf.clone(), v);
                        }
                        Err(msg) => rejections.push(msg),
                    }
                }
                (_, Some(owner)) => {
                    rejections.push(format!("field '{leaf}' belongs to the '{owner}' group, not '{group_name}'"))
                }
                (_, None) => rejections.push(format!(
                    "unknown field '{leaf}' in group '{group_name}': this group accepts {}",
                    render_vocab(members)
                )),
            }
        }
        if !out_leaves.is_empty() {
            row.insert(group_name.to_string(), Value::Object(out_leaves));
        }
    }

    clamp_created_at_to_applied(&mut row, &mut events);
    if let Some(activity_log_entry) = activity_log_entry {
        row.insert("activity_log_entry".to_string(), Value::String(activity_log_entry));
    }

    CoalescedRow { row: Value::Object(row), events, rejections }
}

fn clamp_created_at_to_applied(row: &mut Map<String, Value>, events: &mut Vec<CoalesceEvent>) {
    let field_of =
        |group: &str, leaf: &str| row.get(group).and_then(|g| g.get(leaf)).and_then(|v| v.as_str()).map(str::to_string);
    let (Some(applied), Some(created)) = (field_of("journey", "date_applied"), field_of("stamps", "created_at")) else {
        return;
    };
    if created > applied {
        events.push(event("created_at", &created, &applied, ReasonClass::DateClamped));
        if let Some(group) = row.get_mut("stamps").and_then(|g| g.as_object_mut()) {
            group.insert("created_at".to_string(), Value::String(applied));
        }
    }
}

fn transform_enum(field: &str, raw: &str) -> Result<(Value, Option<CoalesceEvent>), String> {
    let Some(vocab) = enum_vocab(field) else {
        return Err(format!("internal: field '{field}' classified as an enum but carries no vocabulary"));
    };
    let folded = raw.trim().to_lowercase();
    if vocab.contains(&folded.as_str()) {
        if folded == raw {
            Ok((Value::String(folded), None))
        } else {
            Ok((Value::String(folded.clone()), Some(event(field, raw, folded, ReasonClass::EnumFold))))
        }
    } else if let Some(catch) = catch_all_value(field) {
        Ok((Value::String(catch.to_string()), Some(event(field, raw, catch, ReasonClass::EnumCatchAll))))
    } else {
        Err(format!(
            "field '{field}': value '{raw}' is not one of [{}]; this enum has no catch-all, so the value is refused rather than guessed",
            render_vocab(vocab)
        ))
    }
}

/// date_first_response's verbatim requirement is about value derivation (the
/// write path must not route it through carries_employer_side_evidence), not
/// format; all six date columns normalize uniformly.
fn transform_date(field: &str, raw: &str) -> Result<(Value, Option<CoalesceEvent>), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("field '{field}': empty date value; omit the field instead of sending an empty string"));
    }
    let (date_part, time_part) = match trimmed.find(['T', ' ']) {
        Some(i) => (&trimmed[..i], Some(&trimmed[i..])),
        None => (trimmed, None),
    };
    if let Some(t) = time_part {
        validate_time(field, raw, t)?;
    }
    let date = parse_ymd(field, raw, date_part)?;
    let normalized = date.format("%Y-%m-%d").to_string();
    let ev =
        if normalized == raw { None } else { Some(event(field, raw, normalized.clone(), ReasonClass::DateNormalized)) };
    Ok((Value::String(normalized), ev))
}

fn parse_ymd(field: &str, raw: &str, date_part: &str) -> Result<chrono::NaiveDate, String> {
    let dashes = date_part.matches('-').count();
    let slashes = date_part.matches('/').count();
    if dashes > 0 && slashes > 0 {
        return Err(format!("field '{field}': date '{raw}' mixes '-' and '/' separators"));
    }
    let parts: Vec<&str> = date_part.split(['-', '/']).collect();
    let all_digits = parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
    // split always yields at least one part. A wrong-width or non-numeric
    // leading all-digit component ("12/11/26") is an ambiguous numeric
    // date, not a format error; anything else is unrecognized.
    if parts.len() != 3 || !all_digits || parts[0].len() != 4 {
        if parts[0].chars().all(|c| c.is_ascii_digit()) && parts[0].len() != 4 {
            return Err(format!(
                "field '{field}': date '{raw}' is an ambiguous numeric date; only year-first order (YYYY-MM-DD or YYYY/MM/DD) is accepted, and the import path does not guess day/month order"
            ));
        }
        return Err(format!(
            "field '{field}': date '{raw}' is not a recognized format; accepted: YYYY-MM-DD or YYYY/MM/DD, optionally with a HH:MM[:SS] time component (dropped, reported)"
        ));
    }
    let year: u32 =
        parts[0].parse().map_err(|_| format!("field '{field}': date '{raw}' has an unreadable year component"))?;
    let month: u32 =
        parts[1].parse().map_err(|_| format!("field '{field}': date '{raw}' has an unreadable month component"))?;
    let day: u32 =
        parts[2].parse().map_err(|_| format!("field '{field}': date '{raw}' has an unreadable day component"))?;
    chrono::NaiveDate::from_ymd_opt(year as i32, month, day)
        .ok_or_else(|| format!("field '{field}': date '{raw}' is not a real calendar date (month or day out of range)"))
}

fn validate_time(field: &str, raw: &str, time_part: &str) -> Result<(), String> {
    let body = time_part
        .strip_prefix(['T', ' '])
        .ok_or_else(|| format!("field '{field}': date '{raw}' has a malformed time component"))?;
    let parts: Vec<&str> = body.split(':').collect();
    let shape_ok = match parts.len() {
        2 => parts[0].len() <= 2 && parts[1].len() == 2,
        3 => parts[0].len() <= 2 && parts[1].len() == 2 && parts[2].len() == 2,
        _ => false,
    };
    if !shape_ok || !parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) {
        return Err(format!(
            "field '{field}': date '{raw}' has a malformed time component '{time_part}'; accepted: HH:MM or HH:MM:SS"
        ));
    }
    Ok(())
}

fn transform_numeric(field: &str, value: &Value) -> Result<(Value, Option<CoalesceEvent>), String> {
    let Value::String(s) = value else {
        return Ok((value.clone(), None));
    };
    if s.is_empty() || !s.chars().all(|c| c.is_ascii_digit()) {
        return Ok((value.clone(), None));
    }
    match s.parse::<i64>() {
        Ok(n) => Ok((Value::Number(n.into()), Some(event(field, s, n.to_string(), ReasonClass::NumericCoerced)))),
        Err(_) => Err(format!("field '{field}': pure-digit string '{s}' overflows i64 and cannot be coerced")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const WIRE_FIELDS: [&str; 48] = [
        "company_name",
        "job_title",
        "normalized_role",
        "seniority",
        "work_arrangement",
        "employment_type",
        "industry",
        "company_size",
        "job_description_text",
        "job_posting_url",
        "date_posted",
        "applicants",
        "commute_minutes",
        "compensation_listed",
        "location",
        "discovery_source",
        "application_method",
        "referral_contact",
        "resume_version",
        "cover_letter_type",
        "work_sample_sent",
        "prep_time_minutes",
        "trial_minutes_spent",
        "action_state",
        "outcome",
        "next_action",
        "date_applied",
        "date_first_response",
        "stage_screen",
        "stage_interview_1",
        "stage_interview_2",
        "stage_interview_3",
        "stage_trial",
        "rejection_reason_enum",
        "rejection_wording",
        "offer_details",
        "interview_key_takeaway",
        "vibe_user_to_company_score",
        "vibe_company_to_user_score",
        "verdict_score",
        "company_score",
        "boilerplate",
        "integrity",
        "energy_draw",
        "created_at",
        "date_last_activity",
        "nudge_count",
        "date_last_nudge",
    ];

    fn coalesce(input: serde_json::Value) -> CoalescedRow {
        coalesce_import_input(&input)
    }

    #[test]
    fn enum_case_and_trim_folding_is_reported() {
        let out = coalesce(json!({ "identity_class": { "seniority": "  SENIOR ", "work_arrangement": "hybrid" } }));
        assert!(out.rejections.is_empty(), "{:?}", out.rejections);
        assert_eq!(out.row["identity_class"]["seniority"], json!("senior"));
        assert_eq!(out.events.len(), 1);
        assert_eq!(out.events[0].class, ReasonClass::EnumFold);
        assert_eq!(out.events[0].r1_line(), "[coalesced] seniority: '  SENIOR ' -> 'senior' (enum-fold)");
        // "hybrid" is already canonical: no event for it.
        assert_eq!(out.row["identity_class"]["work_arrangement"], json!("hybrid"));

        // A non-string enum value is a type rejection, not a fold.
        let out = coalesce(json!({ "identity_class": { "seniority": 5 } }));
        assert_eq!(out.rejections.len(), 1);
        assert!(out.rejections[0].contains("expects a string, got a number"), "{}", out.rejections[0]);
    }

    #[test]
    fn catch_all_table_maps_only_its_three_fields() {
        assert_eq!(catch_all_value("discovery_source"), Some("other"));
        assert_eq!(catch_all_value("company_size"), Some("unknown"));
        assert_eq!(catch_all_value("rejection_reason_enum"), Some("unknown"));
        assert_eq!(catch_all_value("cover_letter_type"), None);
        assert_eq!(catch_all_value("seniority"), None);
        assert_eq!(catch_all_value("stage_screen"), None);

        // The 'from' of a catch-all event preserves the original raw value.
        let out = coalesce(json!({
            "prep": { "discovery_source": " StackOverflow " },
            "identity_class": { "company_size": "1-billion" },
            "ending_vibe": { "rejection_reason_enum": "layoffs" }
        }));
        assert!(out.rejections.is_empty(), "{:?}", out.rejections);
        assert_eq!(out.row["prep"]["discovery_source"], json!("other"));
        assert_eq!(out.row["identity_class"]["company_size"], json!("unknown"));
        assert_eq!(out.row["ending_vibe"]["rejection_reason_enum"], json!("unknown"));
        assert!(out.events.iter().all(|e| e.class == ReasonClass::EnumCatchAll));
        assert_eq!(out.events.len(), 3);
        let ev = out.events.iter().find(|e| e.field == "discovery_source");
        assert_eq!(ev.map(|e| e.from.as_str()), Some(" StackOverflow "), "the catch-all event preserves the raw value");
    }

    #[test]
    fn enums_without_catch_all_reject_exhaustively_in_one_pass() {
        let out = coalesce(json!({
            "identity_class": { "seniority": "principal" },
            "journey": { "action_state": "done", "outcome": "burned_out" },
            "stages": { "stage_screen": "na" },
            "prep": { "cover_letter_type": "ghostwritten" }
        }));
        assert_eq!(out.rejections.len(), 5, "{:?}", out.rejections);
        assert!(out.events.is_empty());
        assert!(
            out.row.is_null() || out.row.as_object().is_none_or(|m| m.is_empty()),
            "rejected keys must not enter the row"
        );
        // Each rejection names the field and enumerates the accepted vocabulary.
        for (field, needle) in [
            ("seniority", "lead_mgmt"),
            ("action_state", "to_apply"),
            ("outcome", "ghosted"),
            ("stage_screen", "not_applicable"),
            ("cover_letter_type", "tailored"),
        ] {
            let hit = out
                .rejections
                .iter()
                .find(|r| r.contains(&format!("field '{field}'")))
                .unwrap_or_else(|| panic!("no rejection for {field}: {:?}", out.rejections));
            assert!(hit.contains(needle), "{field} rejection must list its vocabulary: {hit}");
            assert!(hit.contains("no catch-all"), "{field} rejection must state why: {hit}");
        }
    }

    #[test]
    fn unambiguous_dates_normalize_to_iso_date_only() {
        let out = coalesce(json!({
            "posting": { "date_posted": "2021-2-1" },
            "journey": { "date_applied": "2021/03/05", "date_first_response": "2021-05-06 10:30:00" },
            "stamps": { "date_last_activity": "2021-5-6T05:00", "created_at": "2021-03-05", "date_last_nudge": "  2021-05-06  " }
        }));
        assert!(out.rejections.is_empty(), "{:?}", out.rejections);
        assert_eq!(out.row["posting"]["date_posted"], json!("2021-02-01"));
        assert_eq!(out.row["journey"]["date_applied"], json!("2021-03-05"));
        assert_eq!(out.row["journey"]["date_first_response"], json!("2021-05-06"));
        assert_eq!(out.row["stamps"]["date_last_activity"], json!("2021-05-06"));
        // Already-canonical values produce no event.
        assert_eq!(out.row["stamps"]["created_at"], json!("2021-03-05"));
        assert_eq!(out.row["stamps"]["date_last_nudge"], json!("2021-05-06"));
        let mut normalized: Vec<&str> = out.events.iter().map(|e| e.field.as_str()).collect();
        normalized.sort();
        assert_eq!(
            normalized,
            ["date_applied", "date_first_response", "date_last_activity", "date_last_nudge", "date_posted"],
            "only the five non-canonical dates report: {normalized:?}"
        );
        assert!(out.events.iter().all(|e| e.class == ReasonClass::DateNormalized));
    }

    #[test]
    fn ambiguous_and_impossible_dates_are_rejected() {
        let out = coalesce(json!({
            "posting": { "date_posted": "12/11/26" },
            "journey": { "date_applied": "2021-02-30", "date_first_response": "tuesday" },
            "stamps": { "date_last_activity": "2021-13-01", "created_at": "2021-02/01" }
        }));
        assert_eq!(out.rejections.len(), 5, "{:?}", out.rejections);
        let expected = [
            ("date_posted", "ambiguous numeric date", "12/11/26"),
            ("date_applied", "not a real calendar date", "2021-02-30"),
            ("date_first_response", "not a recognized format", "tuesday"),
            ("date_last_activity", "not a real calendar date", "2021-13-01"),
            ("created_at", "mixes", "2021-02/01"),
        ];
        for (field, fragment, raw) in expected {
            let marker = format!("field '{field}'");
            let hits: Vec<&String> = out
                .rejections
                .iter()
                .filter(|r| r.contains(&marker) && r.contains(fragment) && r.contains(raw))
                .collect();
            assert_eq!(hits.len(), 1, "expected exactly one rejection for {field} ({fragment}): {:?}", out.rejections);
        }
    }

    #[test]
    fn created_at_is_clamped_to_date_applied_and_reported() {
        let out = coalesce(json!({
            "journey": { "date_applied": "2024-03-10" },
            "stamps": { "created_at": "2024-03-20" }
        }));
        assert!(out.rejections.is_empty(), "{:?}", out.rejections);
        assert_eq!(out.row["stamps"]["created_at"], json!("2024-03-10"));
        assert_eq!(out.events.len(), 1);
        assert_eq!(out.events[0].class, ReasonClass::DateClamped);
        assert_eq!(out.events[0].r1_line(), "[coalesced] created_at: '2024-03-20' -> '2024-03-10' (date-clamped)");

        let out = coalesce(json!({
            "journey": { "date_applied": "2024-03-10" },
            "stamps": { "created_at": "2024-03-10" }
        }));
        assert!(out.events.is_empty());

        let out = coalesce(json!({
            "journey": { "date_applied": "2024-03-10" },
            "stamps": { "created_at": "2024-03-20 08:00:00" }
        }));
        assert!(out.rejections.is_empty(), "{:?}", out.rejections);
        assert_eq!(out.events.len(), 2, "{:?}", out.events);
        assert_eq!(out.events[0].class, ReasonClass::DateNormalized);
        assert_eq!(out.events[1].class, ReasonClass::DateClamped);
        assert_eq!(out.row["stamps"]["created_at"], json!("2024-03-10"));

        // The import write path owns the created_at fallback.
        let out = coalesce(json!({ "stamps": { "created_at": "2024-03-20" } }));
        assert!(out.events.is_empty());
        assert_eq!(out.row["stamps"]["created_at"], json!("2024-03-20"));
    }

    #[test]
    fn activity_log_entry_passes_through_raw_while_blank_or_typed_values_reject() {
        let out = coalesce(json!({ "activity_log_entry": "  found via referral  " }));
        assert!(out.rejections.is_empty(), "{:?}", out.rejections);
        assert_eq!(out.row["activity_log_entry"], json!("  found via referral  "));
        assert!(out.events.is_empty());

        let out = coalesce(json!({ "activity_log_entry": "   " }));
        assert_eq!(out.rejections.len(), 1, "{:?}", out.rejections);
        assert!(out.rejections[0].contains("activity_log_entry must not be blank"), "{}", out.rejections[0]);

        let out = coalesce(json!({ "activity_log_entry": 5 }));
        assert_eq!(out.rejections.len(), 1, "{:?}", out.rejections);
        assert!(
            out.rejections[0].contains("activity_log_entry expects a string, got a number"),
            "{}",
            out.rejections[0]
        );

        let out = coalesce(json!({ "activity_log_entry": null, "identity_class": { "company_name": "Note Co" } }));
        assert!(out.rejections.is_empty(), "{:?}", out.rejections);
        assert!(out.row.get("activity_log_entry").is_none(), "{:?}", out.row);
    }

    #[test]
    fn pure_digit_numeric_strings_coerce_and_report() {
        let out = coalesce(json!({
            "posting": { "applicants": "42", "commute_minutes": "-3" },
            "prep": { "trial_minutes_spent": "0", "prep_time_minutes": "3.0" },
            "assessment": { "verdict_score": "7" },
            "stamps": { "nudge_count": 12 }
        }));
        assert!(out.rejections.is_empty(), "{:?}", out.rejections);
        assert_eq!(out.row["posting"]["applicants"], json!(42));
        assert_eq!(out.row["prep"]["trial_minutes_spent"], json!(0));
        assert_eq!(out.row["assessment"]["verdict_score"], json!(7));
        assert_eq!(out.row["posting"]["commute_minutes"], json!("-3"));
        assert_eq!(out.row["prep"]["prep_time_minutes"], json!("3.0"));
        assert_eq!(out.row["stamps"]["nudge_count"], json!(12));
        assert_eq!(out.events.len(), 3);
        assert!(out.events.iter().all(|e| e.class == ReasonClass::NumericCoerced));
    }

    #[test]
    fn overflowing_numeric_string_rejects() {
        let out = coalesce(json!({ "posting": { "applicants": "99999999999999999999" } }));
        assert_eq!(out.rejections.len(), 1);
        assert!(out.rejections[0].contains("overflows i64"), "{}", out.rejections[0]);
        // An empty string is not a pure-digit string: it falls through to serde.
        let out = coalesce(json!({ "posting": { "applicants": "" } }));
        assert!(out.rejections.is_empty());
        assert_eq!(out.row["posting"]["applicants"], json!(""));
    }

    #[test]
    fn unknown_fields_reject_exhaustively() {
        let out = coalesce(json!({
            "id": "x",
            "revision": 1,
            "activity_log": "y",
            "identity_class": { "trial_effort_minutes": 5, "company_name": "Acme" },
            "journey": { "company_name": "x" }
        }));
        assert_eq!(out.rejections.len(), 5, "{:?}", out.rejections);
        assert_eq!(out.rejections.iter().filter(|r| r.contains("unknown group")).count(), 3);
        assert!(out
            .rejections
            .iter()
            .any(|r| r.contains("unknown field 'trial_effort_minutes' in group 'identity_class'")));
        assert!(out
            .rejections
            .iter()
            .any(|r| r.contains("field 'company_name' belongs to the 'identity_class' group, not 'journey'")));
        assert_eq!(out.row["identity_class"]["company_name"], json!("Acme"));
        assert!(out.row.get("journey").is_none(), "a group with no accepted leaves is not emitted: {:?}", out.row);
    }

    #[test]
    fn null_is_equivalent_to_absent() {
        let out = coalesce(json!({
            "identity_class": { "seniority": null, "company_name": null },
            "posting": { "date_posted": null, "applicants": null },
            "assessment": { "verdict_score": null }
        }));
        assert!(out.rejections.is_empty(), "{:?}", out.rejections);
        assert!(out.events.is_empty());
        assert_eq!(
            out.row,
            json!({
                "identity_class": { "seniority": null, "company_name": null },
                "posting": { "date_posted": null, "applicants": null },
                "assessment": { "verdict_score": null }
            })
        );
    }

    #[test]
    fn classify_covers_exactly_the_48_field_wire_shape() {
        for field in WIRE_FIELDS {
            assert!(classify(field).is_some(), "{field} must be a wire field");
        }
        for not_a_field in ["id", "revision", "activity_log", "trial_effort_minutes", "", "Company_Name"] {
            assert!(classify(not_a_field).is_none(), "{not_a_field} must not be a wire field");
        }
        // Every enum-classified field carries a vocabulary; every vocabulary
        // field is enum-classified.
        for field in WIRE_FIELDS {
            assert_eq!(
                classify(field) == Some(FieldKind::Enum),
                enum_vocab(field).is_some(),
                "vocab/classify disagree on {field}"
            );
        }
        assert_eq!(GROUPS.len(), 8);
        let mut flattened: Vec<&str> = GROUPS.iter().flat_map(|(_, leaves)| leaves.iter().copied()).collect();
        flattened.sort();
        let mut wire: Vec<&str> = WIRE_FIELDS.to_vec();
        wire.sort();
        assert_eq!(flattened, wire, "GROUPS leaves must equal the 48 wire fields");
        for (group, _) in GROUPS {
            assert!(is_known_group(group), "{group} must be a known group");
            assert!(classify(group).is_none(), "{group} is a group name, not a wire field");
        }
    }

    #[test]
    fn r1_lines_never_use_the_staleness_marker_grammar() {
        let out = coalesce(json!({
            "identity_class": { "seniority": "SENIOR" },
            "posting": { "applicants": "42", "date_posted": "2021-2-1" },
            "prep": { "discovery_source": "stackoverflow" }
        }));
        assert!(out.rejections.is_empty(), "unexpected rejections: {:?}", out.rejections);
        assert_eq!(out.events.len(), 4);
        for ev in &out.events {
            let line = ev.r1_line();
            assert!(line.starts_with("[coalesced] "), "{line}");
            assert!(!line.contains("@@jd-app"), "{line}");
        }
    }

    #[test]
    fn non_object_input_rejects() {
        for input in [json!("rows"), json!([]), json!(null), json!(7)] {
            let out = coalesce(input.clone());
            assert_eq!(out.rejections.len(), 1, "{input}");
            assert_eq!(out.row, Value::Null);
            assert!(out.events.is_empty());
        }
        for input in
            [json!({ "identity_class": "rows" }), json!({ "identity_class": [] }), json!({ "identity_class": 7 })]
        {
            let out = coalesce(input.clone());
            assert_eq!(out.rejections.len(), 1, "{input}");
            assert!(out.rejections[0].contains("expects an object"), "{}", out.rejections[0]);
            assert!(out.events.is_empty());
        }
    }
}
