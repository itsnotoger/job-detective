use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize)]
pub struct ApiConversationMessage {
    pub id: String,
    pub conversation_id: String,
    pub role: String,
    pub content: Vec<crate::content::ContentBlock>,
    pub created_at: Option<NaiveDateTime>,
    pub parent_message_id: Option<String>,
    pub variant: i64,
    pub branch_viewed_child_variant: i64,
    pub run_id: Option<String>,
    pub stop_reason: Option<String>,
    pub provisional: bool,
    pub unseen: bool,
}

impl ApiConversationMessage {
    pub fn from_db_row(row: ConversationMessage, content: Vec<crate::content::ContentBlock>) -> Self {
        Self {
            id: row.id,
            conversation_id: row.conversation_id,
            role: row.role,
            content,
            created_at: row.created_at,
            parent_message_id: row.parent_message_id,
            variant: row.variant,
            branch_viewed_child_variant: row.branch_viewed_child_variant,
            run_id: row.run_id,
            stop_reason: row.stop_reason,
            provisional: row.provisional,
            unseen: row.revision > row.last_seen_revision,
        }
    }
}

pub struct ChainNode {
    pub id: String,
    pub role: String,
    pub blocks: Vec<crate::content::ContentBlock>,
    /// Non-assistant nodes MUST carry `None`: the schema's DEFAULT 'end_turn' (migration 0020) would satisfy the column but trip the role-based CHECK.
    pub stop_reason: Option<String>,
}

#[derive(Deserialize)]
pub struct ChatRequest {
    pub conversation_id: Option<String>,
    pub message: String,
    pub model_id: Option<String>,
    pub parent_id: Option<String>,
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
    #[serde(default)]
    pub tools: Option<Vec<String>>,
    #[serde(default)]
    pub generate_reasoning: Option<bool>,
    #[serde(default)]
    pub cache_ttl: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
}

#[derive(Serialize)]
pub struct ChatResponse {
    pub reply: Option<String>,
    pub conversation_id: String,
    pub model_id: String,
    pub user_message_id: String,
    pub assistant_message_id: String,
    pub variant: i64,
    pub selected_path_variants: Vec<(String, i64)>,
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
    pub new_messages: Vec<ApiConversationMessage>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApplicationInput {
    pub company_name: String,
    pub job_title: String,
    pub action_state: String,
    pub verdict_score: f64,
    pub company_score: f64,
    pub boilerplate: String,
    pub integrity: String,
    pub energy_draw: String,
    pub normalized_role: String,
    pub seniority: String,
    pub work_arrangement: String,
    pub employment_type: String,
    pub location: String,
    pub job_description_text: String,
    pub discovery_source: String,
    pub outcome: Option<String>,
    pub industry: Option<String>,
    pub company_size: Option<String>,
    pub applicants: Option<i64>,
    pub commute_minutes: Option<i64>,
    pub compensation_listed: Option<String>,
    pub job_posting_url: Option<String>,
    pub date_posted: Option<String>,
    pub date_applied: Option<String>,
    pub next_action: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageUpdate {
    pub stage: String,
    pub status: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgressUpdate {
    pub application_id: String,
    pub note: String,
    pub action_state: Option<String>,
    pub next_action: Option<String>,
    pub date_applied: Option<String>,
    pub date_first_response: Option<String>,
    pub stage_updates: Option<Vec<StageUpdate>>,
    pub sent_nudge: Option<bool>,
    pub trial_minutes_spent: Option<i64>,
    pub outcome: Option<String>,
    pub rejection_reason_enum: Option<String>,
    pub rejection_wording: Option<String>,
    pub offer_details: Option<String>,
    pub interview_key_takeaway: Option<String>,
    pub vibe_user_to_company_score: Option<f64>,
    pub vibe_company_to_user_score: Option<f64>,
    pub verdict_score: Option<f64>,
    pub boilerplate: Option<String>,
    pub integrity: Option<String>,
    pub energy_draw: Option<String>,
    pub application_method: Option<String>,
    pub referral_contact: Option<String>,
    pub resume_version: Option<String>,
    pub cover_letter_type: Option<String>,
    pub work_sample_sent: Option<String>,
    pub prep_time_minutes: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobDetailsEdit {
    pub application_id: String,
    pub note: Option<String>,
    #[serde(default, deserialize_with = "wrap_some")]
    pub normalized_role: Option<Option<String>>,
    #[serde(default, deserialize_with = "wrap_some")]
    pub industry: Option<Option<String>>,
    #[serde(default, deserialize_with = "wrap_some")]
    pub company_size: Option<Option<String>>,
    #[serde(default, deserialize_with = "wrap_some")]
    pub seniority: Option<Option<String>>,
    #[serde(default, deserialize_with = "wrap_some")]
    pub work_arrangement: Option<Option<String>>,
    #[serde(default, deserialize_with = "wrap_some")]
    pub location: Option<Option<String>>,
    #[serde(default, deserialize_with = "wrap_some")]
    pub employment_type: Option<Option<String>>,
    #[serde(default, deserialize_with = "wrap_some")]
    pub commute_minutes: Option<Option<i64>>,
    #[serde(default, deserialize_with = "wrap_some")]
    pub compensation_listed: Option<Option<String>>,
    #[serde(default, deserialize_with = "wrap_some")]
    pub applicants: Option<Option<i64>>,
    #[serde(default, deserialize_with = "wrap_some")]
    pub job_description_text: Option<Option<String>>,
    #[serde(default, deserialize_with = "wrap_some")]
    pub job_posting_url: Option<Option<String>>,
}

#[derive(FromRow, Serialize)]
pub struct ApplicationListItem {
    pub id: String,
    pub company_name: String,
    pub company_size: Option<String>,
    pub applicants: Option<i64>,
    pub industry: Option<String>,
    pub job_title: String,
    pub normalized_role: Option<String>,
    pub seniority: Option<String>,
    pub work_arrangement: Option<String>,
    pub location: Option<String>,
    pub commute_minutes: Option<i64>,
    pub employment_type: Option<String>,
    pub compensation_listed: Option<String>,
    pub job_description_text: Option<String>,
    pub job_posting_url: Option<String>,
    pub date_posted: Option<String>,
    pub date_applied: Option<String>,
    pub date_first_response: Option<String>,
    pub date_last_activity: Option<String>,
    pub created_at: Option<String>,
    pub discovery_source: Option<String>,
    pub application_method: Option<String>,
    pub referral_contact: Option<String>,
    pub resume_version: Option<String>,
    pub cover_letter_type: Option<String>,
    pub work_sample_sent: Option<String>,
    pub prep_time_minutes: Option<i64>,
    pub action_state: String,
    pub next_action: Option<String>,
    pub nudge_count: Option<i64>,
    pub date_last_nudge: Option<String>,
    pub stage_screen: Option<i64>,
    pub stage_interview_1: Option<i64>,
    pub stage_interview_2: Option<i64>,
    pub stage_interview_3: Option<i64>,
    pub stage_trial: Option<i64>,
    pub trial_effort_minutes: Option<i64>,
    pub revision: i64,
    pub outcome: Option<String>,
    pub rejection_reason_enum: Option<String>,
    pub rejection_wording: Option<String>,
    pub vibe_user_to_company_score: Option<f64>,
    pub vibe_company_to_user_score: Option<f64>,
    pub interview_key_takeaway: Option<String>,
    pub offer_details: Option<String>,
    pub activity_log: Option<String>,
    pub verdict_score: Option<f64>,
    pub company_score: Option<f64>,
    pub boilerplate: Option<String>,
    pub integrity: Option<String>,
    pub energy_draw: Option<String>,
}

#[derive(Debug, FromRow, Serialize, Deserialize)]
pub struct Application {
    pub id: String,
    pub company_name: String,
    pub company_size: Option<String>,
    pub applicants: Option<i64>,
    pub industry: Option<String>,
    pub job_title: String,
    pub normalized_role: Option<String>,
    pub seniority: Option<String>,
    pub work_arrangement: Option<String>,
    pub location: Option<String>,
    pub commute_minutes: Option<i64>,
    pub employment_type: Option<String>,
    pub compensation_listed: Option<String>,
    pub job_description_text: Option<String>,
    pub job_posting_url: Option<String>,
    pub date_posted: Option<String>,
    pub date_applied: Option<String>,
    pub date_first_response: Option<String>,
    pub date_last_activity: Option<String>,
    pub discovery_source: Option<String>,
    pub application_method: Option<String>,
    pub referral_contact: Option<String>,
    pub resume_version: Option<String>,
    pub cover_letter_type: Option<String>,
    pub work_sample_sent: Option<String>,
    pub prep_time_minutes: Option<i64>,
    pub action_state: String,
    pub next_action: Option<String>,
    pub nudge_count: Option<i64>,
    pub date_last_nudge: Option<String>,
    pub stage_screen: Option<i64>,
    pub stage_interview_1: Option<i64>,
    pub stage_interview_2: Option<i64>,
    pub stage_interview_3: Option<i64>,
    pub stage_trial: Option<i64>,
    pub trial_effort_minutes: Option<i64>,
    pub revision: i64,
    pub outcome: Option<String>,
    pub rejection_reason_enum: Option<String>,
    pub rejection_wording: Option<String>,
    pub vibe_user_to_company_score: Option<f64>,
    pub vibe_company_to_user_score: Option<f64>,
    pub interview_key_takeaway: Option<String>,
    pub offer_details: Option<String>,
    pub activity_log: Option<String>,
    pub verdict_score: Option<f64>,
    pub company_score: Option<f64>,
    pub boilerplate: Option<String>,
    pub integrity: Option<String>,
    pub energy_draw: Option<String>,
}

#[derive(Serialize)]
pub struct MostRecentConversationResponse {
    pub conversation_id: Option<String>,
}

/// HTTP PUT /applications/:id payload (frontend edit form). Unknown keys are silently ignored here —
/// an honest `fields_updated: 0` response pinned by integration tests; the strict LLM-tool update
/// surface lives in ProgressUpdate/JobDetailsEdit.
#[derive(Deserialize)]
pub struct ApplicationUpdate {
    pub company_name: Option<String>,
    #[serde(default, deserialize_with = "wrap_some")]
    pub company_score: Option<Option<f64>>,
    #[serde(default, deserialize_with = "wrap_some")]
    pub verdict_score: Option<Option<f64>>,
    pub discovery_source: Option<String>,
    pub resume_version: Option<String>,
    pub job_title: Option<String>,
    pub job_description_text: Option<String>,
    #[serde(default, deserialize_with = "wrap_some")]
    pub applicants: Option<Option<i32>>,
    pub cover_letter_type: Option<String>,
    pub date_applied: Option<String>,
}

fn wrap_some<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    Ok(Some(T::deserialize(deserializer)?))
}

#[derive(Deserialize, Clone)]
#[serde(untagged)]
pub enum StringFilter {
    One(String),
    Many(Vec<String>),
}

impl StringFilter {
    pub fn values(&self) -> Vec<String> {
        match self {
            Self::One(v) => vec![v.clone()],
            Self::Many(vs) => vs.clone(),
        }
    }

    pub fn is_empty_list(&self) -> bool {
        matches!(self, Self::Many(vs) if vs.is_empty())
    }
}

/// Maps a wire stage label to its stored tristate integer, mirroring update_progress's StageUpdate
/// mapping (not_applicable→0, scheduled→1, passed→2, failed→-1). Unknown labels are loud errors —
/// no silent fallback.
pub fn stage_label_to_value(label: &str) -> Result<i64, String> {
    match label {
        "not_applicable" => Ok(0),
        "scheduled" => Ok(1),
        "passed" => Ok(2),
        "failed" => Ok(-1),
        other => Err(format!(
            "stage filter value `{other}` is not a valid stage label — valid labels: not_applicable, scheduled, passed, failed"
        )),
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ApplicationQuery {
    pub company_name: Option<StringFilter>,
    pub job_title: Option<StringFilter>,
    pub employment_type: Option<StringFilter>,
    pub discovery_source: Option<StringFilter>,
    pub score_min: Option<f64>,
    pub score_max: Option<f64>,
    pub date_applied_from: Option<String>,
    pub date_applied_to: Option<String>,
    pub stage_screen: Option<StringFilter>,
    pub stage_interview_1: Option<StringFilter>,
    pub stage_interview_2: Option<StringFilter>,
    pub stage_interview_3: Option<StringFilter>,
    pub stage_trial: Option<StringFilter>,
    pub outcome: Option<StringFilter>,
    pub action_state: Option<StringFilter>,
    pub date_last_activity_older_than_days: Option<i64>,
}

impl ApplicationQuery {
    pub fn validate(&self) -> Result<(), String> {
        let string_filters: [(&str, Option<&StringFilter>); 11] = [
            ("company_name", self.company_name.as_ref()),
            ("job_title", self.job_title.as_ref()),
            ("employment_type", self.employment_type.as_ref()),
            ("discovery_source", self.discovery_source.as_ref()),
            ("stage_screen", self.stage_screen.as_ref()),
            ("stage_interview_1", self.stage_interview_1.as_ref()),
            ("stage_interview_2", self.stage_interview_2.as_ref()),
            ("stage_interview_3", self.stage_interview_3.as_ref()),
            ("stage_trial", self.stage_trial.as_ref()),
            ("outcome", self.outcome.as_ref()),
            ("action_state", self.action_state.as_ref()),
        ];
        for (field, filter) in string_filters {
            if let Some(f) = filter {
                if f.is_empty_list() {
                    return Err(format!(
                        "filter `{field}` was given an empty value list — pass at least one value or omit the field"
                    ));
                }
            }
        }
        let stage_filters: [(&str, Option<&StringFilter>); 5] = [
            ("stage_screen", self.stage_screen.as_ref()),
            ("stage_interview_1", self.stage_interview_1.as_ref()),
            ("stage_interview_2", self.stage_interview_2.as_ref()),
            ("stage_interview_3", self.stage_interview_3.as_ref()),
            ("stage_trial", self.stage_trial.as_ref()),
        ];
        for (field, filter) in stage_filters {
            if let Some(f) = filter {
                for v in f.values() {
                    stage_label_to_value(&v).map_err(|e| format!("filter `{field}`: {e}"))?;
                }
            }
        }
        if let Some(days) = self.date_last_activity_older_than_days {
            if days < 0 {
                return Err(format!("date_last_activity_older_than_days must be a non-negative integer (got {days})"));
            }
        }
        Ok(())
    }
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Default)]
pub enum OrderDirection {
    #[serde(rename = "asc")]
    #[default]
    Asc,
    #[serde(rename = "desc")]
    Desc,
}

pub const APPLICATION_ORDER_COLUMNS: &[&str] = &[
    "id",
    "company_name",
    "company_size",
    "applicants",
    "industry",
    "job_title",
    "normalized_role",
    "seniority",
    "work_arrangement",
    "location",
    "commute_minutes",
    "employment_type",
    "compensation_listed",
    "job_description_text",
    "job_posting_url",
    "date_posted",
    "date_applied",
    "date_first_response",
    "date_last_activity",
    "created_at",
    "discovery_source",
    "application_method",
    "referral_contact",
    "resume_version",
    "cover_letter_type",
    "work_sample_sent",
    "prep_time_minutes",
    "action_state",
    "next_action",
    "nudge_count",
    "date_last_nudge",
    "stage_screen",
    "stage_interview_1",
    "stage_interview_2",
    "stage_interview_3",
    "stage_trial",
    "trial_effort_minutes",
    "revision",
    "outcome",
    "rejection_reason_enum",
    "rejection_wording",
    "vibe_user_to_company_score",
    "vibe_company_to_user_score",
    "interview_key_takeaway",
    "offer_details",
    "activity_log",
    "verdict_score",
    "company_score",
    "boilerplate",
    "integrity",
    "energy_draw",
];

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct OrderBy {
    pub column: String,
    #[serde(default)]
    pub direction: OrderDirection,
}

impl OrderBy {
    pub fn validate(&self) -> Result<(), String> {
        if !APPLICATION_ORDER_COLUMNS.contains(&self.column.as_str()) {
            return Err(format!(
                "order_by column '{}' is not a stored applications column — allowed columns: {}. \
                 Computed/derived expressions are rejected; order by a stored date column instead",
                self.column,
                APPLICATION_ORDER_COLUMNS.join(", ")
            ));
        }
        Ok(())
    }
}

#[derive(FromRow, Serialize)]
pub struct ApplicationQueryRow {
    pub id: String,
    pub company_name: String,
    pub job_title: String,
    pub action_state: String,
    pub outcome: Option<String>,
    pub next_action: Option<String>,
    pub verdict_score: Option<f64>,
    pub company_score: Option<f64>,
    pub stage_screen: Option<i64>,
    pub stage_interview_1: Option<i64>,
    pub stage_interview_2: Option<i64>,
    pub stage_interview_3: Option<i64>,
    pub stage_trial: Option<i64>,
    pub date_posted: Option<String>,
    pub date_applied: Option<String>,
    pub date_first_response: Option<String>,
    pub date_last_activity: Option<String>,
    pub revision: i64,
}

#[derive(Deserialize)]
pub struct QueryToolRequest {
    pub query: String,
}

#[derive(Serialize)]
pub struct QueryToolResponse {
    pub data: Vec<serde_json::Value>,
    pub truncated: bool,
}

#[derive(Deserialize)]
pub struct ForkRequest {
    pub forking_point_id: String,
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
}

#[derive(Serialize)]
pub struct ForkResponse {
    pub id: String,
    pub selected_path_variants: Vec<(String, i64)>,
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
}

#[derive(Deserialize)]
pub struct BranchRequest {
    pub run_id: String,
    #[serde(default)]
    pub tools: Option<Vec<String>>,
    #[serde(default)]
    pub generate_reasoning: Option<bool>,
    #[serde(default)]
    pub cache_ttl: Option<String>,
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
}

#[derive(Serialize)]
pub struct BranchResponse {
    pub conversation_id: String,
    pub run_id: String,
    pub assistant_message_id: String,
    pub parent_message_id: Option<String>,
    pub variant: i64,
    pub reply: Option<String>,
    pub selected_path_variants: Vec<(String, i64)>,
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
    pub new_messages: Vec<ApiConversationMessage>,
}

#[derive(Deserialize, Clone)]
pub struct ToolResultPayload {
    pub tool_use_id: String,
    pub content: String,
}

#[derive(Deserialize)]
pub struct ContinueRequest {
    pub run_id: Option<String>,
    /// Unknown names are a validation error. The offered set must also include the run's continuation tool, or its pause becomes unanswerable (answers-validation error, or an is_error result at execution).
    #[serde(default)]
    pub tools: Option<Vec<String>>,
    #[serde(default)]
    pub answers: Vec<ToolResultPayload>,
    #[serde(default)]
    pub generate_reasoning: Option<bool>,
    #[serde(default)]
    pub cache_ttl: Option<String>,
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
}

#[derive(Serialize)]
pub struct ContinueResponse {
    pub conversation_id: String,
    pub run_id: String,
    pub final_leaf: ApiConversationMessage,
    pub completed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    pub new_messages: Vec<ApiConversationMessage>,
    pub selected_path_variants: Vec<(String, i64)>,
    pub branch_viewed_child_variant: HashMap<String, i64>,
}

#[derive(Deserialize)]
pub struct UpdateMessageRequest {
    pub content: String,
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
}

#[derive(Deserialize)]
pub struct DeleteMessageRequest {
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
    #[serde(default)]
    pub delete_sibling_set: bool,
}

#[derive(Deserialize)]
pub struct ViewRequest {
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
}

#[derive(Deserialize)]
pub struct RenameRequest {
    pub title: String,
}

#[derive(FromRow, Serialize, Deserialize)]
pub struct Conversation {
    pub id: String,
    pub title: String,
    pub model_id: Option<String>,
}

#[derive(FromRow, Serialize)]
pub struct ConversationMessage {
    pub id: String,
    pub conversation_id: String,
    pub role: String,
    pub created_at: Option<NaiveDateTime>,
    pub parent_message_id: Option<String>,
    pub variant: i64,
    pub branch_viewed_child_variant: i64,
    pub run_id: Option<String>,
    pub stop_reason: Option<String>,
    pub provisional: bool,
    pub revision: i64,
    pub last_seen_revision: i64,
}

#[derive(FromRow, Serialize)]
pub struct CalibrationQuestion {
    pub id: String,
    pub question: String,
    pub answer: String,
    pub background_included: bool,
    pub created_at: String,
    pub created_by: Option<String>,
    pub origin_conversation_id: Option<String>,
    pub origin_message_id: Option<String>,
}

#[derive(Deserialize)]
pub struct RecordCalibrationQuestion {
    pub question: String,
    pub answer: String,
    pub created_by: Option<String>,
}

#[derive(Deserialize)]
pub struct UpdateCalibrationAnswer {
    pub answer: String,
}

#[derive(Deserialize)]
pub struct DeriveBackgroundRequest {
    pub model_id: Option<String>,
    pub background: Option<String>,
    pub created_by: Option<String>,
    pub generate_reasoning: Option<bool>,
    #[serde(default)]
    pub cache_ttl: Option<String>,
}

#[derive(Serialize)]
pub struct DeriveBackgroundResponse {
    pub draft: String,
    pub model_id: String,
}

#[derive(Deserialize)]
pub struct ResolveBackgroundDraftRequest {}

#[derive(Serialize)]
pub struct ResolveBackgroundDraftResponse {
    pub ok: bool,
}
