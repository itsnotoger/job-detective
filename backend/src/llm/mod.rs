//! LLM provider integration: the canonical message/turn types, the provider
//! dispatch (`call_llm`), and the per-provider wire construction/parsing —
//! `anthropic`, `openai`, the deterministic `mock`, and `messages`
//! (`build_messages`: DB history → canonical messages).

use crate::content::ContentBlock;
use crate::db::ProviderType;
use crate::error::AppError;
use crate::generation::GenRelay;
use crate::tools::ToolSpec;
use reqwest::Client;
use serde_json::json;

pub mod anthropic;
pub mod messages;
pub mod mock;
pub mod openai;
pub mod template;

pub use messages::{build_messages, insert_insight_kind_notice, INSIGHT_KIND_NOTICE};

/// Message role for building LLM API bodies.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MessageRole {
    System,
    User,
    Assistant,
    /// The `synthetic` wire role (0081 follow-up). Two sources: the 0043
    /// staleness notice (a DB `role="synthetic"` row, inserted after the
    /// TRAILING user turn — the last wire entry in both flows) and the 0089
    /// D1 insight kind notice (shaped-level, ephemeral, inserted after the
    /// FIRST user message — see `insert_insight_kind_notice`). A DISTINCT
    /// canonical wire role: provider-specialization decides how each provider
    /// renders it (Anthropic → `system`, OpenAI → `user`).
    Synthetic,
}

/// A single message in a conversation turn. `content` is a canonical block
/// array (plan 0041 keystone): a text-only message is a single `Text` block.
#[derive(Clone)]
pub struct Message {
    pub role: MessageRole,
    pub content: Vec<ContentBlock>,
}

impl Message {
    /// Plain-text view of this message: the concatenation of every `Text`
    /// block's text. Used by the non-chat handlers (insight/calibration) that
    /// still consume a single text reply.
    pub fn text(&self) -> String {
        crate::content::plain_text(&self.content)
    }
}

/// The assistant's reply for one LLM call: a canonical block array. Phase 1
/// always yields a single `Text` block; native tool calls (Phase 2) will yield
/// `ToolUse` blocks here.
pub struct LlmAssistantTurn {
    pub blocks: Vec<ContentBlock>,
    /// The RAW provider stop/finish reason (plan 0099 D13): exactly what the
    /// provider said (`end_turn`/`max_tokens`/... for Anthropic,
    /// `stop`/`length`/... for OpenAI). Stored verbatim in the `stop_reason`
    /// column; the backend logic consumes the derived [`StopReason`] enum via
    /// [`StopReason::from_raw`]. `None` only if the provider omitted the field
    /// (a provider bug — an assistant row with a NULL stop_reason trips the
    /// role-based CHECK and errors loudly, no silent default).
    pub stop_reason: Option<String>,
}

/// The faithful 5-value union of every provider stop/finish reason (plan 0099
/// D13). The DB stores the RAW provider string (a faithful union of every
/// Anthropic `stop_reason` and OpenAI `finish_reason` value); the backend
/// LOGIC consumes this clean enum. Parsing is exhaustive: every known provider
/// value maps in, an unrecognized value (a future provider reason) is an error
/// (no silent default). Logic matches only on `MaxTokens` (auto-continue) and
/// `ToolUse` (tool round); everything else is terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    EndTurn,
    MaxTokens,
    StopSequence,
    ToolUse,
    Refusal,
}

impl StopReason {
    /// Map a RAW provider stop/finish reason string to the canonical enum.
    /// Exhaustive over every known Anthropic `stop_reason` and OpenAI
    /// `finish_reason` value; an unrecognized value is an error (no silent
    /// default — a future provider reason surfaces here, not a hidden fallback).
    pub fn from_raw(raw: &str) -> Result<Self, AppError> {
        match raw {
            "end_turn" | "stop" => Ok(Self::EndTurn),
            "max_tokens" | "length" => Ok(Self::MaxTokens),
            "stop_sequence" => Ok(Self::StopSequence),
            "tool_use" | "tool_calls" | "function_call" => Ok(Self::ToolUse),
            "refusal" | "content_filter" => Ok(Self::Refusal),
            other => Err(AppError::InternalError(anyhow::anyhow!("Unrecognized provider stop/finish reason: {other}"))),
        }
    }
}

impl LlmAssistantTurn {
    /// Plain-text view of the turn: the concatenation of every `Text` block.
    /// The four non-chat call sites and the Phase-1 chat path consume this.
    pub fn text(&self) -> String {
        crate::content::plain_text(&self.blocks)
    }

    /// Build a turn whose `stop_reason` is DERIVED from its blocks (plan 0099
    /// D13): a turn emitting a `tool_use` block is a C node (a tool round) and
    /// is persisted with a NULL stop_reason, so the reason is `None`; a
    /// text-only turn is an A node, and the role-based CHECK rejects a NULL
    /// stop_reason on an assistant row (the run loop errors loudly rather than
    /// default), so the reason is the default terminal value, `end_turn`. The
    /// deterministic mock uses this for every turn it does not control
    /// explicitly (the `[MOCK_TRUNC:]` seam sets `max_tokens`; the
    /// `[MOCK_ANTHROPIC]` endpoint carries the wire value).
    pub fn with_derived_stop_reason(blocks: Vec<ContentBlock>) -> Self {
        let stop_reason = if blocks.iter().any(|b| matches!(b, ContentBlock::ToolUse { .. })) {
            None
        } else {
            Some("end_turn".to_string())
        };
        Self { blocks, stop_reason }
    }
}

/// One `call_llm` request's parameters (everything but the shared HTTP
/// client, which stays a first argument).
#[derive(Clone, Copy)]
pub struct LlmCallParams<'a> {
    pub provider_type: ProviderType,
    pub api_key: &'a str,
    pub base_url: &'a str,
    pub model: &'a str,
    pub messages: &'a [Message],
    pub tools: &'a [ToolSpec],
    pub generate_reasoning: bool,
    /// The in-flight generation to publish the `status`/`started` line on
    /// (plan 0114): `Some` on the chat/continue paths (which own a
    /// generation), `None` on paths without one (calibration derive).
    pub started_relay: Option<&'a GenRelay>,
}

/// How long a dispatch must stay in flight before the `status`/`started`
/// line is emitted (plan 0114 D1): a hint, not a measurement. A provider
/// that resolves faster than this gets no status line for that round
/// (invariant (a): never emit once the response has resolved).
const PROMPT_START_HINT_MS: u64 = 500;

/// Call the configured LLM provider with the given parameters.
/// `messages` is the full conversation history including the system message
/// (as the first MessageRole::System entry). Auth headers and request body
/// format are determined by `provider_type`. `tools` is the enabled tool set;
/// when non-empty it is embedded in the top-level `tools` array of the request
/// body (provider-specific wire shape) — omitted entirely when empty.
/// `generate_reasoning` is the reasoning-generation toggle (plan 0052): on the
/// OpenAI path it selects the request knob `reasoning_effort`
/// (`null` on / `"none"` off, always present). It only governs
/// GENERATION — a turn's reasoning blocks are persisted and re-fed regardless
/// of the toggle.
pub async fn call_llm(client: &Client, params: LlmCallParams<'_>) -> Result<LlmAssistantTurn, AppError> {
    let LlmCallParams { provider_type, api_key, base_url, model, messages, tools, generate_reasoning, started_relay } =
        params;
    // Mock provider: a deterministic, stateless function of `messages`.
    // No HTTP call is made. The full test-marker protocol contract is
    // documented on `mock::mock_call`.
    if provider_type == ProviderType::Mock {
        // The mock path has no HTTP dispatch to race against — a relay owner
        // always gets the started line (the mock call is the dispatch
        // stand-in, so every marker that delays it — e.g. `[MOCK_HANG]` —
        // makes the hint observable, and a fast mock still emits it
        // deterministically so tests observe the line).
        if let Some(relay) = started_relay {
            relay.send_started();
        }
        return mock::mock_call(model, messages, tools, generate_reasoning).await;
    }

    let base =
        base_url.parse::<url::Url>().map_err(|e| AppError::InternalError(anyhow::anyhow!("Invalid API URL: {}", e)))?;
    let url = base
        .join(provider_type.chat_path())
        .map_err(|e| AppError::InternalError(anyhow::anyhow!("Invalid API URL: {}", e)))?;

    // Build the request body based on provider type. Each provider's wire
    // format differs in how it carries content blocks:
    //  - Anthropic: send the canonical block array verbatim as `content`.
    //  - OpenAI-compatible: decompose blocks into the chat-completions shape
    //    (assistant ToolUse -> `tool_calls`, ToolResult -> separate
    //    `{role:"tool"}` messages, plain text -> `content`).
    let body = match provider_type {
        ProviderType::AnthropicCompatible => {
            // Shared with the [MOCK_ANTHROPIC] mock gate (plan 0052, inc 3):
            // the REAL wire body is built by one function, so the mock
            // exercises the exact bytes the real arm sends.
            anthropic::anthropic_body(model, messages, tools, generate_reasoning)
        }
        ProviderType::OpenAiCompatible => {
            // Mirrors the Anthropic arm: one shared body-construction
            // function (the OpenAI `reasoning_effort` knob + the `tools`
            // array, blocks decomposed via `openai_messages_for`).
            openai::openai_body(model, messages, tools, generate_reasoning)?
        }
        ProviderType::Mock => json!({}), // never used — mock returns above
    };

    let mut request = client.post(url).json(&body);

    // Attach auth headers for the provider type.
    for (name, value) in provider_type.auth_headers(api_key) {
        request = request.header(&name, &value);
    }

    // The "started" hint race (plan 0114 D1): the dispatch future is raced
    // against a `PROMPT_START_HINT_MS` timer. If the timer wins and a relay
    // was provided, publish the `status`/`started` line, then keep awaiting
    // the dispatch to completion. Signed invariants: (a) never emit once the
    // response has resolved (success OR error) — the send arm of the
    // `select` wins without the emit; (b) a dispatch-side error ALWAYS
    // surfaces even after the hint fired — the send future is always awaited
    // to completion and its error propagated.
    let mut send_fut = Box::pin(request.send());
    let resp = tokio::select! {
        result = &mut send_fut => result,
        _ = tokio::time::sleep(std::time::Duration::from_millis(PROMPT_START_HINT_MS)) => {
            if let Some(relay) = started_relay {
                relay.send_started();
            }
            (&mut send_fut).await
        }
    }
    .map_err(AppError::NetworkError)?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_else(|e| {
            tracing::debug!("Failed to read LLM error response body: {e}");
            "(body unreadable)".to_string()
        });
        return Err(AppError::BadGateway(format!("LLM provider returned error {}: {}", status, body,)));
    }

    let json: serde_json::Value = resp.json().await.map_err(|e| {
        tracing::error!("Failed to parse LLM response JSON: {}", e);
        AppError::InternalError(anyhow::anyhow!("Failed to parse LLM response: {}", e))
    })?;

    // Parse the response into a canonical block array, per provider wire format.
    let turn = match provider_type {
        ProviderType::AnthropicCompatible => anthropic::parse_anthropic_response(&json),
        ProviderType::OpenAiCompatible => openai::parse_openai_response(&json),
        ProviderType::Mock => unreachable!("mock returns before this point"),
    }?;

    Ok(turn)
}

/// The wire `role` string for a message role.
///
/// `Synthetic` (the 0043 staleness notice) maps to `"user"` here — this is a
/// DOCUMENTED PROVIDER DEFAULT, not a silent fallback: the OpenAI path
/// intentionally renders the notice as a plain `user` text message (the
/// `developer` role is a later option, deliberately not adopted yet). The
/// Anthropic path OVERRIDES this mapping to `"system"` via
/// `anthropic_role` — the per-provider decision lives there, not here.
pub(crate) fn role_str(role: MessageRole) -> &'static str {
    match role {
        MessageRole::System => "system",
        MessageRole::User => "user",
        MessageRole::Assistant => "assistant",
        // Documented OpenAI provider default — see the doc above.
        MessageRole::Synthetic => "user",
    }
}

/// Total output budget for a single request, in tokens (128k). Signed-off
/// named constant — a raw `4096` literal in both provider bodies was silent
/// magic. Required by the real Anthropic API (it has no server default);
/// optional in the OpenAI dialect, where it is sent anyway for a uniform cap.
pub(crate) const MAX_TOKENS: u32 = 128 * 1024; // 131072
