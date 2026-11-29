//! Two wire shapes for conversation messages: `ApiConversationMessage` (GET
//! payload / `new_messages`, content as regrouped blocks) vs
//! `ConversationMessage` (DB row, no content column — blocks live in
//! `content_blocks`), joined at the `from_db_row` boundary.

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
    /// Unseen marker: a view GET marks the viewed path's nodes seen in the same tx as the snapshot, so its payload OVERRIDES this to `false` for the viewed-path nodes (post-mark state); a relayed row carries the raw DB truth at relay time.
    pub unseen: bool,
}

impl ApiConversationMessage {
    /// Build the API shape from a DB row plus its regrouped content blocks
    /// (fetched separately from the `content_blocks` table — the DB row no
    /// longer carries a content column). Infallible: the regroup is already
    /// done and validated.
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

/// One node of a chat turn's in-memory chain: LLM failure = zero rows; tool failure = `is_error` tool_result and the run continues.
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
    /// The dense navigation contract: every BRANCHING-POINT node with ≥1 child — a U node, or a U's run-member N — maps to the viewed child's variant (including =1 entries); linear nodes carry 0; leaf rows carry no entry.
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
    /// The enabled tool NAMES sent dense in on every request; None or empty → no tools offered. Unknown tool names are a validation error, never silently filtered.
    #[serde(default)]
    pub tools: Option<Vec<String>>,
    /// The reasoning-generation toggle: `None` (absent) → the documented default `true`. On the OpenAI path it selects the request knob `reasoning_effort` (`null` on / `"none"` off). It only governs GENERATION — reasoning blocks are persisted and re-fed regardless.
    #[serde(default)]
    pub generate_reasoning: Option<bool>,
    /// The prompt-cache TTL setting: `off` | `short` (absent default) | `long`; an invalid literal is a validation error naming the allowed values. `off` affects cache markers only.
    #[serde(default)]
    pub cache_ttl: Option<String>,
    /// The conversation kind: `chat` (normal chat) or `insight` (insight mining); `None` (absent) → the documented default `'chat'`. Only consumed on conversation creation; an invalid literal is a validation error naming the allowed values.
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
    /// (post-op) — the dense bvcv as of after this operation.
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
    /// Additive — the existing `user_message_id` / `assistant_message_id` / `reply` fields are retained for backward compatibility.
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
    /// True iff at least one filter field is `Some`; double-checked at both entry points — the query tool is the only list surface (no list endpoint).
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
    /// (post-op) — the dense bvcv as of after this operation.
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
}

/// Branch the run addressed by `run_id`: head = the run's first non-U node; any run is branchable.
#[derive(Deserialize)]
pub struct BranchRequest {
    pub run_id: String,
    #[serde(default)]
    pub tools: Option<Vec<String>>,
    #[serde(default)]
    pub generate_reasoning: Option<bool>,
    /// The prompt-cache TTL setting (`off` | `short` absent default | `long`); see `ChatRequest::cache_ttl`.
    #[serde(default)]
    pub cache_ttl: Option<String>,
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
}

/// Fresh variant under the U node; internal members variant 0; the U's bvcv is repointed.
#[derive(Serialize)]
pub struct BranchResponse {
    pub conversation_id: String,
    pub run_id: String,
    /// The run's final text node (`new_messages.last().id`).
    pub assistant_message_id: String,
    pub parent_message_id: Option<String>,
    pub variant: i64,
    pub reply: Option<String>,
    pub selected_path_variants: Vec<(String, i64)>,
    /// (post-op) — the dense bvcv as of after this operation.
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
    pub new_messages: Vec<ApiConversationMessage>,
}

/// The `tool_result` that answers a pending continuation `tool_use`: `tool_use_id` must equal the pending `tool_use`'s id, and `content` is the answer text.
#[derive(Deserialize, Clone)]
pub struct ToolResultPayload {
    pub tool_use_id: String,
    pub content: String,
}

#[derive(Deserialize)]
pub struct ContinueRequest {
    /// `None` when the run has not started yet (no head, hence no `run_id`); exactly one of the two targeting forms is valid.
    pub run_id: Option<String>,
    /// The offered set must include the run's continuation tool (otherwise an error); unknown names are a validation error.
    #[serde(default)]
    pub tools: Option<Vec<String>>,
    /// The continuation answers: REQUIRED when the run's leaf is a pure continuation point, REJECTED otherwise; a single answer is the N=1 case (the rename `answer` → `answers` is NOT backward-compatible). A partial answer batch leaves the rest pending and the run re-pauses (a chained pause); empty/absent = the answer-less generic Continue.
    #[serde(default)]
    pub answers: Vec<ToolResultPayload>,
    #[serde(default)]
    pub generate_reasoning: Option<bool>,
    /// The prompt-cache TTL setting (`off` | `short` absent default | `long`); see `ChatRequest::cache_ttl`.
    #[serde(default)]
    pub cache_ttl: Option<String>,
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
}

#[derive(Serialize)]
pub struct ContinueResponse {
    pub conversation_id: String,
    pub run_id: String,
    /// The run's final leaf: terminal A or a new pause C — `new_messages.last()`.
    pub final_leaf: ApiConversationMessage,
    pub completed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    pub new_messages: Vec<ApiConversationMessage>,
    pub selected_path_variants: Vec<(String, i64)>,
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
    /// `'r_' || <head id>` on every run member (head, tool nodes, final text), NULL on U nodes; the format's canonical home is migration 0016's GLOB CHECK.
    pub run_id: Option<String>,
    pub stop_reason: Option<String>,
    pub provisional: bool,
    /// Bumped in its own tx on every content commit (db.rs); baseline from migration 0028.
    pub revision: i64,
    /// The view GET marks the viewed path seen in the same tx as the snapshot (also the view PUT's bvcv tx).
    pub last_seen_revision: i64,
}

// Calibration: derive stores keyed drafts and never writes user_background (the only background write is the resolve flag-set).

#[derive(FromRow, Serialize)]
pub struct CalibrationQuestion {
    pub id: String,
    pub question: String,
    pub answer: String,
    /// Set when a successful derive ran over this row (whole-library flag-set).
    pub background_included: bool,
    pub created_at: String,
    /// `'user'` (only when the frontend explicitly sends it), a model identifier, `'test'` (the integration suite), or NULL. Nullable, NO default: a `'user'` claim must never be filled in by accident.
    pub created_by: Option<String>,
    /// The conversation the question was recorded from (stamped by the backend in the record-on-answer path), or NULL (manual adds — the form is conversation-less). `ON DELETE SET NULL`: conversation delete kills the link, never the row.
    pub origin_conversation_id: Option<String>,
    /// The `tool_use` C-node of the answered `ask_calibration` call (stamped by the backend in the record-on-answer path) — the exact message the question was recorded from, stored for future deep-linking. NULL on manual adds (message-less) and after the origin message's delete (`ON DELETE SET NULL` — the 0032 conversation link survives).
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
    /// The prompt-cache TTL setting (`off` | `short` absent default | `long`); see `ChatRequest::cache_ttl`.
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
