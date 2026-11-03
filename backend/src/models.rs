//! Conversation data model: tree + navigation state.
//!
//! The database stores conversations as a **tree** (parent_message_id creates
//! the hierarchy; variant tracks sibling branches). The two-axis model
//! (plan 0050): `role` is the actor axis (user / assistant / tool_use /
//! tool_result), `content_type` the kind axis (text / tool_use / tool_result).
//! A turn is `U → [C → R]* → A`; a **run** is the `U → [C → R]* → A` chain
//! below one U node, addressed by `run_id` (`'r_' || head id`, NULL on U
//! nodes). Navigation state follows the dense contract (plan 0102 DD3): every
//! BRANCHING-POINT node with ≥1 child — a U node OR a user-run-member N — maps
//! to the viewed child's variant (including `=1` entries); every non-branching
//! row stores 0 and carries no key.
//!
//! Conversion boundaries:
//! - Tree → Path: tree::walk_selected_path (conversations.rs, branching.rs, chat.rs, forking.rs)
//! - Path → Tree: handle_chat (chat.rs), branch_message (branching.rs)
//! - Both models: ConversationWithMessages (conversations.rs)

use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use std::collections::HashMap;

/// The wire shape of a persisted conversation message — the FULL DB row with
/// `content` DECODED into the canonical content-block array (the GET
/// /conversations/:id load shape, plan 0041 Phase 3). Plan 0099 inc 4
/// (O7-enrich): relayed run message lines and the run responses'
/// `new_messages` / `final_leaf` carry THIS shape, so the frontend can feed a
/// relayed line into the same tree-building functions (`buildTree` /
/// `messageById` / `resolveRunAnchor`) it uses for a loaded message with zero
/// transformation — byte-compatibility with the load path is the invariant.
#[derive(Debug, Clone, Serialize)]
pub struct ApiConversationMessage {
    pub id: String,
    pub conversation_id: String,
    pub role: String,
    /// Decoded canonical content-block array (the DB `content` column).
    pub content: Vec<crate::content::ContentBlock>,
    /// Node kind: "text" / "tool_use" / "tool_result".
    pub content_type: String,
    pub created_at: Option<NaiveDateTime>,
    pub parent_message_id: Option<String>,
    pub variant: i64,
    pub branch_viewed_child_variant: i64,
    /// The run this node belongs to: `'r_' || <head id>` on every run member
    /// (head, tool nodes, final text), NULL on U nodes.
    pub run_id: Option<String>,
    /// Raw provider stop/finish reason on assistant turns (non-NULL, a known
    /// value); NULL on every other role (plan 0099 D13).
    pub stop_reason: Option<String>,
    /// Provisional node (plan 0123 Inc 4, Option B): a run-start placeholder
    /// of an in-flight branch generation (persisted at run start, promoted
    /// when the run's first round lands). The frontend renders it with all
    /// message chrome hidden and adopts it by id.
    pub provisional: bool,
    /// Unseen marker (plan 0124 Inc 1): `revision > last_seen_revision`,
    /// computed server-side at the DB→API boundary (the 0111 D4 no-clock
    /// rule, generalized to the node). A view GET marks the viewed path's
    /// nodes seen in the same tx as the snapshot, so its payload OVERRIDES
    /// this to `false` for the viewed-path nodes (post-mark state); a relayed
    /// row carries the raw DB truth at relay time.
    pub unseen: bool,
}

impl ApiConversationMessage {
    /// Strict conversion from a DB row: `content` is DECODED (a clear error,
    /// never a default, when unparseable). Shared by the load path (GET
    /// /conversations/:id) and the run relay, so the relayed shape is byte-
    /// compatible with the load shape by construction.
    pub fn from_db_row(row: ConversationMessage) -> crate::error::AppResult<Self> {
        let content = crate::content::decode_content(&row.content)?;
        Ok(Self {
            id: row.id,
            conversation_id: row.conversation_id,
            role: row.role,
            content,
            content_type: row.content_type,
            created_at: row.created_at,
            parent_message_id: row.parent_message_id,
            variant: row.variant,
            branch_viewed_child_variant: row.branch_viewed_child_variant,
            run_id: row.run_id,
            stop_reason: row.stop_reason,
            provisional: row.provisional,
            // The raw DB derivation at read time; a view GET re-derives for
            // the viewed-path nodes AFTER its same-tx seen-mark (they read
            // pre-mark here and are shown seen in the payload).
            unseen: row.revision > row.last_seen_revision,
        })
    }
}

/// One node of a chat turn's in-memory chain, accumulated before any DB write
/// (divergence E: an LLM failure mid-loop writes zero rows — an `Err` out of
/// `run_tool_loop` aborts the whole request before anything persists). Note
/// the distinction (plan 0069): a TOOL-EXECUTION failure no longer aborts —
/// it becomes a failed `tool_result` node (`is_error: true`) and the run
/// continues, so divergence E holds only for LLM errors. `role` and
/// `content_type` are the DB discriminator values; `blocks` is the canonical
/// content-block array to persist. The chain is a linear tail: node 0 hangs
/// off the parent, each later node off the previous. The run portion
/// (tool nodes + final text) is produced by `run_tool_loop`
/// (handlers/chat.rs); the chat/branch handlers prepend the turn's user node
/// and persist the whole tail.
pub struct ChainNode {
    pub id: String,
    pub role: String,
    pub content_type: String,
    pub blocks: Vec<crate::content::ContentBlock>,
    /// Raw provider stop/finish reason (plan 0099 D13): `Some(raw)` on an
    /// `assistant` node (the run's A or truncated-A leaf), `None` on every
    /// other node type (U / C / R / synthetic). Written verbatim to the
    /// `stop_reason` column — the role-based CHECK requires NULL on every
    /// non-assistant row, so the non-assistant nodes MUST carry `None` here
    /// (an omitted column would default to 'end_turn' and trip the CHECK).
    pub stop_reason: Option<String>,
}

// Models
#[derive(Deserialize)]
pub struct ChatRequest {
    pub conversation_id: Option<String>,
    pub message: String,
    pub model_id: Option<String>,
    pub parent_id: Option<String>,
    /// Dense map: every node with ≥1 child → the viewed child's variant
    /// (including =1 entries). Leaf rows carry no entry.
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
    /// The enabled tool NAMES (the global enabled set, sent "dense in" on
    /// every request, bvcv-style). None or empty → no tools are offered to the
    /// model. Unknown names are a validation error (no silent ignore).
    #[serde(default)]
    pub tools: Option<Vec<String>>,
    /// The reasoning-generation toggle (plan 0052): `None` (absent) → the
    /// documented default `true`. On the OpenAI path it selects the request
    /// knob `reasoning_effort` (`null` on / `"none"` off). It only governs
    /// GENERATION — reasoning blocks are persisted and re-fed regardless.
    #[serde(default)]
    pub generate_reasoning: Option<bool>,
    /// The conversation kind (plan 0046 D3): `Some("chat"|"insight")`,
    /// `None` (absent) → the documented default `'chat'`. Only consumed on
    /// conversation creation; an invalid literal is a validation error naming
    /// the allowed values (no silent fallback).
    #[serde(default)]
    pub kind: Option<String>,
}

#[derive(Serialize)]
pub struct ChatResponse {
    /// The final text (`Some`) on a completion; `None` when the run paused at a
    /// continuation C-leaf (D6) — the wire carries `"reply": null` (no
    /// `skip_serializing_if`: the null is the explicit "paused, not complete"
    /// marker, distinct from `ContinueResponse.reply` which is absent at a
    /// pause).
    pub reply: Option<String>,
    pub conversation_id: String,
    pub model_id: String,
    pub user_message_id: String,
    pub assistant_message_id: String,
    /// Variant of the newly created assistant message.
    pub variant: i64,
    /// Root→leaf message IDs with their variant positions: `[[id, variant], ...]`.
    pub selected_path_variants: Vec<(String, i64)>,
    /// Dense map: every node with ≥1 child (post-op) → the viewed child's variant.
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
    /// The full newly-persisted chain in order: the user text node, then the
    /// tool-loop tail (`assistant(tool_use) → user(tool_result) → …`), ending
    /// with the final `assistant(text)` node. Additive — the existing
    /// `user_message_id` / `assistant_message_id` / `reply` fields are retained
    /// for backward compatibility. Each entry is the FULL persisted row (the
    /// load shape, plan 0099 inc 4 O7-enrich).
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

/// `GET /applications` list projection — the FULL [`Application`] field set
/// plus `created_at`, ordered `created_at DESC` (newest first). Plan 0042 D2
/// widens the list to the full row so the front-door table and its expand are
/// zero-fetch (no per-row `GET /applications/:id`). Every column already
/// exists on the `applications` table (`Application` reads them via
/// `FromRow`); this is a projection widening, not a schema change. Field
/// types mirror `Application` exactly (INTEGER → `i64`, BOOLEAN → `bool`,
/// TEXT → `String`, every nullable column `Option`); `created_at` is the
/// list-view timestamp the lean projection already carried.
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

/// The full `applications` row: `id` + every [`ApplicationInput`] field.
/// Field types mirror the column types exactly — INTEGER columns are read as
/// `i64` (sqlx's `query_as!` maps INTEGER → i64), the BOOLEAN status flags →
/// bool, TEXT → String, and every nullable column is `Option`.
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

/// The most-recently-active resolver's response (plan 0044, Inc 4): the
/// conversation linked to the job with the newest last message — a
/// zero-message conversation ranks by its own `created_at` (D4) — or `null`
/// when the job is known but linked to no conversation (D3: "none" is a
/// legitimate 200, not an error).
#[derive(Serialize)]
pub struct MostRecentConversationResponse {
    pub conversation_id: Option<String>,
}

/// `PUT /applications/:id` partial-update payload. Text and boolean fields
/// are `Option`: a field present in the JSON (even as an empty string) sets
/// the column; a field absent (or `null`) leaves the column unchanged. The
/// numeric fields are tri-state `Option<Option<i32>>` (0121 D9): **absent** =
/// leave the column unchanged, an **explicit `null`** = set the column to
/// NULL (clear it), a **value** = set the column. `#[serde(default,
/// deserialize_with)]` keeps the three cases distinct — a plain `Option`
/// would collapse absent and explicit `null` into one `None`.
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

/// Tri-state deserializer for [`ApplicationUpdate`]'s numeric fields (0121
/// D9): wraps a PRESENT field's value in the outer `Some` — present `null`
/// → `Some(None)` (clear the column), present value → `Some(Some(v))` (set
/// it). An ABSENT field never invokes this function: `#[serde(default)]`
/// supplies the outer `None` (leave the column unchanged).
fn wrap_some<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    Ok(Some(T::deserialize(deserializer)?))
}

/// `query_applications` filter payload (plan 0043 Inc 6) — the structured
/// property filters the native tool accepts (NOT raw SQL). Every field is
/// `Option` (absent or `null` = no constraint on that property); at least
/// one field must be `Some` — the tool rejects an all-`None` filter set
/// before any DB call (the plan's "no list endpoint" rule).
///
/// Semantics: `company` / `job_title` / `job_type` / `source` are
/// case-insensitive substring matches (SQLite `LIKE`); `score_min` /
/// `score_max` bound the `score` column (NULL-score rows are naturally
/// excluded); `apply_date_from` / `apply_date_to` bound `apply_date`
/// lexicographically (the canonical `YYYY-MM-DD HH:MM:SS` UTC text format
/// sorts chronologically); the five pipeline booleans are exact matches.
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
    /// True iff at least one filter field is `Some` — the "no list endpoint"
    /// guard. The `query_applications` tool checks this before any DB call,
    /// and the shared query function re-checks it so a zero-filter query can
    /// never degrade into a bare list SELECT.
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
    /// Dense map: every node with ≥1 child → the viewed child's variant
    /// (including =1 entries). Leaf rows carry no entry.
    /// The backend walks this state root→down to select the path the clone is
    /// built from, and persists it to the source conversation.
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
}

#[derive(Serialize)]
pub struct ForkResponse {
    pub id: String,
    /// Root→leaf message IDs with their variant positions: `[[id, variant], ...]`.
    pub selected_path_variants: Vec<(String, i64)>,
    /// Dense map: every node with ≥1 child (post-op) → the viewed child's variant.
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
}

/// POST /conversations/:id/branch — re-generate one whole RUN as a new
/// sibling run under the same U node (plan 0050: the run as unit of
/// operation). The branch unit is the run, addressed by `run_id`: any run is
/// branchable (its head may be a `tool_use` or an `assistant` node) — the
/// run_id contract replaces the old "target must be an assistant message"
/// guard.
#[derive(Deserialize)]
pub struct BranchRequest {
    /// The run to branch: `'r_' || <head id>`. The head is the first non-U
    /// node of the run (parent = the run's U node).
    pub run_id: String,
    /// The enabled tool NAMES offered to the new run — mirrors
    /// `ChatRequest.tools`. None or empty → a single text A run.
    #[serde(default)]
    pub tools: Option<Vec<String>>,
    /// The reasoning-generation toggle (plan 0052) — mirrors
    /// `ChatRequest.generate_reasoning` (`None` → default `true`).
    #[serde(default)]
    pub generate_reasoning: Option<bool>,
    /// Dense map: every BRANCHING-POINT node with ≥1 child → the viewed
    /// child's variant (plan 0102 DD3: a U node OR a user-run-member N).
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
}

/// The new run was persisted as a sibling run under the branched run's U
/// node: the head carries a fresh dense variant under the U node (variant 1
/// under the staleness notice on a stale branch, plan 0078 B), the
/// run-internal members carry variant 0 and the new run's `run_id`, and the
/// U node's stored bvcv is repointed to the new branch's topmost child.
#[derive(Serialize)]
pub struct BranchResponse {
    pub conversation_id: String,
    /// The new run's id: `'r_' || <new head id>`.
    pub run_id: String,
    /// The new run's final text node (= `new_messages.last().id`).
    pub assistant_message_id: String,
    /// The run's U node (the branch point: the head's parent, or the parent
    /// of its staleness notice, plan 0078 B).
    pub parent_message_id: Option<String>,
    /// The new branch's topmost child's variant under the U node: the run
    /// head on a quiet branch, the staleness notice on a stale one (plan
    /// 0078 B). Equals the U node's post-op bvcv value.
    pub variant: i64,
    /// The final text (`Some`) on a completion; `None` when the branch run
    /// paused at a continuation C-leaf (D6) — the wire carries `"reply": null`
    /// (no `skip_serializing_if`, matching `ChatResponse.reply`).
    pub reply: Option<String>,
    /// Root→leaf message IDs with their variant positions: `[[id, variant], ...]`.
    pub selected_path_variants: Vec<(String, i64)>,
    /// Dense map: every BRANCHING-POINT node with ≥1 child (post-op) → the
    /// viewed child's variant (plan 0102 DD3: a U node OR a user-run-member N —
    /// the common ancestor of the assistant runs under the user turn).
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
    /// The full newly-persisted run chain in order: head first, final
    /// `assistant(text)` node last — same semantics as
    /// `ChatResponse.new_messages`.
    pub new_messages: Vec<ApiConversationMessage>,
}

/// The continuation answer payload (plan 0099 D5 / O6): the `tool_result`
/// that answers a pending continuation `tool_use`. `tool_use_id` must equal
/// the pending `tool_use`'s id (the id the resulting R node's `tool_result`
/// references); `content` is the answer text.
#[derive(Deserialize, Clone)]
pub struct ToolResultPayload {
    /// The pending continuation `tool_use`'s id.
    pub tool_use_id: String,
    /// The answer content (the user's response to the continuation question).
    pub content: String,
}

/// `POST /conversations/:id/continue` — the generalized `continue` request
/// (plan 0099 O6 / D4 / D5). Advances an EXISTING run at its leaf node (the
/// run's phase is its leaf, D4); it creates no new run and no new composer
/// message (D5: the same turn, the same `run_id`). There is no composer text:
/// the request names the run and — when the leaf is a continuation point —
/// carries the answer.
#[derive(Deserialize)]
pub struct ContinueRequest {
    /// The run to advance: `'r_' || <head id>`. `Some` when the run already
    /// has a head (a C or A node); `None` when the run has not started yet —
    /// its leaf resolves to a U with no run-head children (a childless U, the
    /// first resumable row, D4, or a chat-flow notice under such a U, the
    /// `[U, N]` user run), which has no head — and hence no `run_id` — yet.
    /// Exactly one of the two targeting forms is valid.
    pub run_id: Option<String>,
    /// The enabled tool NAMES offered to the resumed run — mirrors
    /// `ChatRequest.tools`. The continuation tool must be in the offered set
    /// for the run to reach a continuation point; `None`/empty → a single
    /// text A run (no tools). Unknown names are a validation error (no silent
    /// ignore).
    #[serde(default)]
    pub tools: Option<Vec<String>>,
    /// The continuation answers (D5; plan 0115 Inc 0 — the batched wire):
    /// REQUIRED (at least one entry) when the run's leaf is a pure
    /// continuation point, and REJECTED when present otherwise (naming the
    /// actual leaf state). Each entry is the `tool_result` that answers ONE
    /// DISTINCT pending continuation `tool_use`; a single answer is the N=1
    /// case (the wire is the plural form — the rename `answer` → `answers`
    /// is NOT backward-compatible). A PARTIAL batch (fewer entries than the
    /// pending set) leaves the rest pending — the run re-pauses (a chained
    /// pause). Empty/absent = the answer-less generic Continue (a start, a
    /// non-continuation pending set, or a complete R).
    #[serde(default)]
    pub answers: Vec<ToolResultPayload>,
    /// The reasoning-generation toggle (plan 0052) — mirrors
    /// `ChatRequest.generate_reasoning` (`None` → default `true`).
    #[serde(default)]
    pub generate_reasoning: Option<bool>,
    /// Dense map: every BRANCHING-POINT node with ≥1 child → the viewed
    /// child's variant (plan 0102 DD3: a U node OR a user-run-member N).
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
}

/// `POST /conversations/:id/continue` — the continue completion response (the
/// relay's final, type-less line, D2). Carries the run's id (unchanged — the
/// same run advanced, D5), the final leaf node, the newly-persisted nodes
/// (tree order), and the post-op selected path — enough for the authoritative
/// re-render.
#[derive(Serialize)]
pub struct ContinueResponse {
    pub conversation_id: String,
    /// The run's id (unchanged — the same run advanced, D5). Always present
    /// after a successful continue: a childless-U start mints it from the head
    /// the first round produces (`'r_' || <head id>`); an existing run already
    /// has one.
    pub run_id: String,
    /// The run's final leaf node after this continue: a terminal A, or a new
    /// continuation pause C (chained). Equals `new_messages.last()`.
    pub final_leaf: ApiConversationMessage,
    /// True when the run reached a terminal A; false when it paused at a new
    /// continuation point.
    pub completed: bool,
    /// The final text (present when `completed` is true; absent at a
    /// continuation pause).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    /// The newly-persisted nodes in tree order — the run's new tail since this
    /// continue started (each C/R/A the advance produced).
    pub new_messages: Vec<ApiConversationMessage>,
    /// Root→leaf message IDs with their variant positions: `[[id, variant], ...]`.
    pub selected_path_variants: Vec<(String, i64)>,
}

/// PUT /conversations/:id/messages/:msg_id
#[derive(Deserialize)]
pub struct UpdateMessageRequest {
    /// New content for the message. Required — kills the silent `unwrap_or("")`
    /// default that previously let a body without `content` blank a message.
    pub content: String,
    /// Dense map: every node with ≥1 child → the viewed child's variant
    /// (including =1 entries). Leaf rows carry no entry.
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
}

/// DELETE /conversations/:id/messages/:msg_id
#[derive(Deserialize)]
pub struct DeleteMessageRequest {
    /// Dense map: every node with ≥1 child → the viewed child's variant
    /// (including =1 entries). Leaf rows carry no entry.
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
    /// When true, the target's **whole sibling set** (every child of the
    /// target's parent, including the target) is deleted — each child and
    /// its entire descendant subtree. When false (default), only the target
    /// is deleted (the target and its own descendant subtree).
    #[serde(default)]
    pub delete_sibling_set: bool,
}

/// PUT /conversations/:id/view — persist the dense navigation state (bvcv)
/// with no structural change (a pure navigation: the map IS the new view).
#[derive(Deserialize)]
pub struct ViewRequest {
    /// Dense map: every node with ≥1 child → the viewed child's variant
    /// (including =1 entries). Leaf rows carry no entry.
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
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
    /// Canonical content-block array (JSON). Served DECODED as a block array
    /// at the GET /conversations/:id boundary (plan 0041 Phase 3); copied
    /// verbatim on fork.
    pub content: String,
    /// Discriminator naming the node's kind: "text" / "tool_use" /
    /// "tool_result". Validated in code, not by a CHECK constraint.
    pub content_type: String,
    pub created_at: Option<NaiveDateTime>,
    pub parent_message_id: Option<String>,
    pub variant: i64,
    /// Stored viewed-child variant; meaningful on U nodes with ≥1 child (the
    /// viewed head's variant) — every non-U row stores 0.
    pub branch_viewed_child_variant: i64,
    /// The run this node belongs to: `'r_' || <head id>` on every run member
    /// (head, tool nodes, final text), NULL on U nodes.
    pub run_id: Option<String>,
    /// Raw provider stop/finish reason on assistant turns (non-NULL, a known
    /// value); NULL on every other role (plan 0099 D13).
    pub stop_reason: Option<String>,
    /// Provisional node (plan 0123 Inc 4, Option B): a run-start placeholder
    /// of an in-flight branch generation — persisted at run start, promoted
    /// (flag cleared) when the run's first real round lands. All existing rows
    /// are 0 (migration 0025, forward-looking, no backfill).
    pub provisional: bool,
    /// The node-level content marker (plan 0124 Inc 1, migration 0028):
    /// bumped `+1` by every content commit that creates/changes THIS node,
    /// in the commit's own tx (alongside the conversation-level bump).
    /// `unseen(node) = revision > last_seen_revision` (derived at the API
    /// boundary; never read raw by the wire encoder). Pre-existing rows
    /// baselined to SEEN by the 0028 backfill (both set to 1).
    pub revision: i64,
    /// The node-level seen marker (plan 0124 Inc 1): set `:= revision` when
    /// the node enters the viewed path — the view GET's same-tx seen-mark
    /// (scoped to the selected path's nodes) or the view PUT's bvcv tx (the
    /// new path's nodes).
    pub last_seen_revision: i64,
}

// ── Calibration (plan 0036) ──────────────────────────────────────────────
// The learning loop: recorded Q&A (the user's own words) + an LLM-proposed
// background draft. `derive` never writes `user_background` (the draft is a
// proposal; saving is the explicit `PUT /user-background`) — its only write
// is the `background_included` flag-set on this table (plan 0116 D2). The Q&A rows are
// written by `POST /calibration/questions` and edited/deleted by the
// PATCH/DELETE endpoints (plan 0048 D1/D12).

/// A recorded calibration Q&A row (`calibration_questions`). Global
/// (de-scoped from jobs by plan 0048 D1).
#[derive(FromRow, Serialize)]
pub struct CalibrationQuestion {
    pub id: String,
    pub question: String,
    pub answer: String,
    /// "A successful derive ran over this row since it existed" (plan 0116
    /// D1/D2) — set to 1 by the whole-library flag-set in `derive_background`.
    pub background_included: bool,
    pub created_at: String,
    /// Provenance (plan 0122 Inc 1): who created this row — `'user'` (only
    /// when the frontend explicitly sends it for the manual record path), a
    /// model identifier (the ask_calibration tool path stamps the generating
    /// run's model id), `'test'` (the integration suite), or NULL (unknown —
    /// pre-column rows). Nullable, NO default: a `'user'` claim must never be
    /// filled in by accident.
    pub created_by: Option<String>,
}

/// `POST /calibration/questions` — record one Q&A (the user's own words).
/// `created_by` (plan 0122 Inc 1) is optional: absent → NULL (unknown). The
/// frontend explicitly sends `'user'` for the manual path; there is NO default
/// anywhere — a `'user'` claim must never be filled in by accident.
#[derive(Deserialize)]
pub struct RecordCalibrationQuestion {
    pub question: String,
    pub answer: String,
    pub created_by: Option<String>,
}

/// `PATCH /calibration/questions/:id` — edit a row's answer ONLY (plan 0048
/// D12). The `question` is static and never carried here; the edit touches
/// only the `answer` column and never `conversation_messages`.
#[derive(Deserialize)]
pub struct UpdateCalibrationAnswer {
    pub answer: String,
}

/// `POST /calibration/derive?key=` — LLM-proposed background draft for the
/// keyed background row (plan 0128 Inc 3; the key comes from the `?key=`
/// query param, defaulting to `'default'` — it is NOT part of the body).
/// Global: derives over the full recorded library (plan 0048 D1).
/// `background` (0109 inc 5 D7): the editor's current text — what the user is
/// looking at. Both fields are required (a missing one is a 400 that names it,
/// checked before any lookup); there is NO fallback to the saved DB row.
/// `created_by` (plan 0122 Inc 1) is the provenance scope: absent = read AND
/// flip ALL rows (production behavior, unchanged); present = read and flip
/// ONLY that creator's rows.
#[derive(Deserialize)]
pub struct DeriveBackgroundRequest {
    pub model_id: Option<String>,
    pub background: Option<String>,
    pub created_by: Option<String>,
    /// Reasoning toggle (the UI's `#reasoning-toggle` state); absent = true
    /// (the documented default — behavior-preserving for callers that don't
    /// send it, plan 0128 follow-up).
    pub generate_reasoning: Option<bool>,
}

/// Response for `POST /calibration/derive`.
///
/// `draft` — the LLM's proposed background (the reply verbatim).
/// `model_id` — the model that produced it, echoed from the request (the
/// derive stores it as the keyed row's `draft_model`, plan 0128 Inc 3 D4).
#[derive(Serialize)]
pub struct DeriveBackgroundResponse {
    pub draft: String,
    pub model_id: String,
}

/// Request for `POST /calibration/derive/resolve` (plan 0128 Inc 3, D5): the
/// body is empty — the key comes from the `?key=` query param. The endpoint
/// clears the keyed row's pending draft (`draft` + `draft_model` → NULL); it
/// is the one endpoint both the apply (save) and the discard paths go
/// through.
#[derive(Deserialize)]
pub struct ResolveBackgroundDraftRequest {}

/// Response for `POST /calibration/derive/resolve`.
#[derive(Serialize)]
pub struct ResolveBackgroundDraftResponse {
    pub ok: bool,
}
