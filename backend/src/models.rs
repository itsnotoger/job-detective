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

/// LLM failure = zero rows; tool failure = `is_error` tool_result and the run continues.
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
pub struct ApplicationInput {
    pub company: String,
    pub company_score: Option<i32>,
    pub llm_score: Option<i32>,
    pub source: Option<String>,
    pub resume_version: Option<String>,
    pub job_title: Option<String>,
    pub job_description: Option<String>,
    pub applicants: Option<i32>,
    pub cover_letter: Option<String>,
    pub response_delay: Option<i32>,
    pub initial_response: Option<String>,
    pub interview_invite: Option<bool>,
    pub code_challenge: Option<bool>,
    pub first_interview: Option<bool>,
    pub tech_interview: Option<bool>,
    pub declined_referred: Option<bool>,
    pub score: Option<i32>,
    pub reasons: Option<String>,
    pub job_type: Option<String>,
    pub extra_stats: Option<String>,
}

#[derive(FromRow, Serialize)]
pub struct ApplicationListItem {
    pub id: String,
    pub company: String,
    pub company_score: Option<i64>,
    pub llm_score: Option<i64>,
    pub source: Option<String>,
    pub resume_version: Option<String>,
    pub job_title: Option<String>,
    pub job_description: Option<String>,
    pub applicants: Option<i64>,
    pub cover_letter: Option<String>,
    pub response_delay: Option<i64>,
    pub initial_response: Option<String>,
    pub interview_invite: Option<bool>,
    pub code_challenge: Option<bool>,
    pub first_interview: Option<bool>,
    pub tech_interview: Option<bool>,
    pub declined_referred: Option<bool>,
    pub score: Option<i64>,
    pub reasons: Option<String>,
    pub job_type: Option<String>,
    pub extra_stats: Option<String>,
    pub revision: i64,
    pub created_at: Option<NaiveDateTime>,
}

#[derive(FromRow, Serialize, Deserialize)]
pub struct Application {
    pub id: String,
    pub company: String,
    pub company_score: Option<i64>,
    pub llm_score: Option<i64>,
    pub source: Option<String>,
    pub resume_version: Option<String>,
    pub job_title: Option<String>,
    pub job_description: Option<String>,
    pub applicants: Option<i64>,
    pub cover_letter: Option<String>,
    pub response_delay: Option<i64>,
    pub initial_response: Option<String>,
    pub interview_invite: Option<bool>,
    pub code_challenge: Option<bool>,
    pub first_interview: Option<bool>,
    pub tech_interview: Option<bool>,
    pub declined_referred: Option<bool>,
    pub score: Option<i64>,
    pub reasons: Option<String>,
    pub job_type: Option<String>,
    pub extra_stats: Option<String>,
    pub revision: i64,
}

#[derive(Serialize)]
pub struct MostRecentConversationResponse {
    pub conversation_id: Option<String>,
}

#[derive(Deserialize)]
pub struct ApplicationUpdate {
    pub company: Option<String>,
    #[serde(default, deserialize_with = "wrap_some")]
    pub company_score: Option<Option<i32>>,
    #[serde(default, deserialize_with = "wrap_some")]
    pub llm_score: Option<Option<i32>>,
    pub source: Option<String>,
    pub resume_version: Option<String>,
    pub job_title: Option<String>,
    pub job_description: Option<String>,
    #[serde(default, deserialize_with = "wrap_some")]
    pub applicants: Option<Option<i32>>,
    pub cover_letter: Option<String>,
    #[serde(default, deserialize_with = "wrap_some")]
    pub response_delay: Option<Option<i32>>,
    pub initial_response: Option<String>,
    pub interview_invite: Option<bool>,
    pub code_challenge: Option<bool>,
    pub first_interview: Option<bool>,
    pub tech_interview: Option<bool>,
    pub declined_referred: Option<bool>,
    #[serde(default, deserialize_with = "wrap_some")]
    pub score: Option<Option<i32>>,
    pub reasons: Option<String>,
    pub job_type: Option<String>,
    pub extra_stats: Option<String>,
}

fn wrap_some<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    Ok(Some(T::deserialize(deserializer)?))
}

#[derive(Deserialize, Default)]
pub struct ApplicationQuery {
    pub company: Option<String>,
    pub job_title: Option<String>,
    pub job_type: Option<String>,
    pub source: Option<String>,
    pub score_min: Option<i32>,
    pub score_max: Option<i32>,
    pub apply_date_from: Option<String>,
    pub apply_date_to: Option<String>,
    pub interview_invite: Option<bool>,
    pub code_challenge: Option<bool>,
    pub first_interview: Option<bool>,
    pub tech_interview: Option<bool>,
    pub declined_referred: Option<bool>,
}

impl ApplicationQuery {
    pub fn has_any_filter(&self) -> bool {
        self.company.is_some()
            || self.job_title.is_some()
            || self.job_type.is_some()
            || self.source.is_some()
            || self.score_min.is_some()
            || self.score_max.is_some()
            || self.apply_date_from.is_some()
            || self.apply_date_to.is_some()
            || self.interview_invite.is_some()
            || self.code_challenge.is_some()
            || self.first_interview.is_some()
            || self.tech_interview.is_some()
            || self.declined_referred.is_some()
    }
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
    /// The offered set must include the run's continuation tool (otherwise an error); unknown names are a validation error.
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
