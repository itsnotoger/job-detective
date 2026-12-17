use crate::content::ContentBlock;
use crate::db::ProviderType;
use crate::error::AppError;
use crate::generation::GenRelay;
use crate::tools::ToolSpec;
use reqwest::Client;
use serde_json::json;

pub mod anthropic;
pub mod cache;
pub mod messages;
pub mod mock;
pub mod openai;
pub mod template;

pub use cache::{BranchPoint, CacheTtl};
pub use messages::{build_messages, insert_insight_kind_notice, INSIGHT_KIND_NOTICE};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MessageRole {
    System,
    User,
    Assistant,
    Synthetic,
}

#[derive(Clone)]
pub struct Message {
    pub role: MessageRole,
    pub content: Vec<ContentBlock>,
    /// The DB node id this wire message was shaped from (`None` for the
    /// prepended system prefix and the trailing chat user message; a
    /// coalesced synthetic carries the FIRST merged node's id). Used by the
    /// cache marker plan to correlate branch-point runs onto wire messages.
    pub source_id: Option<String>,
}

impl Message {
    pub fn text(&self) -> String {
        crate::content::plain_text(&self.content)
    }
}

pub struct LlmAssistantTurn {
    pub blocks: Vec<ContentBlock>,
    pub stop_reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    EndTurn,
    MaxTokens,
    StopSequence,
    ToolUse,
    Refusal,
}

impl StopReason {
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
    pub fn text(&self) -> String {
        crate::content::plain_text(&self.blocks)
    }

    pub fn with_derived_stop_reason(blocks: Vec<ContentBlock>) -> Self {
        let stop_reason = if blocks.iter().any(|b| matches!(b, ContentBlock::ToolUse { .. })) {
            None
        } else {
            Some("end_turn".to_string())
        };
        Self { blocks, stop_reason }
    }
}

#[derive(Clone, Copy)]
pub struct LlmCallParams<'a> {
    pub provider_type: ProviderType,
    pub api_key: &'a str,
    pub base_url: &'a str,
    /// Effective chat endpoint path (CHAT_PATH override or provider default,
    /// resolved by the caller from `AppState::chat_path`).
    pub chat_path: &'a str,
    pub model: &'a str,
    pub messages: &'a [Message],
    pub tools: &'a [ToolSpec],
    pub generate_reasoning: bool,
    pub max_completion_tokens: u64,
    pub thinking_budget_tokens: u64,
    /// Prompt-cache marker TTL setting (`off` = no cache fields anywhere — the
    /// body is byte-identical to the pre-marker wire).
    pub cache_ttl: CacheTtl,
    /// Branch points on the current path (user runs with ≥2 variant children);
    /// empty when no run qualifies. Consumed only when `cache_ttl != Off`.
    pub branch_points: &'a [BranchPoint],
    pub started_relay: Option<&'a GenRelay>,
}

const PROMPT_START_HINT_MS: u64 = 500;

/// `generate_reasoning` governs generation only — a turn's reasoning blocks
/// are persisted and re-fed regardless of the toggle.
pub async fn call_llm(client: &Client, params: LlmCallParams<'_>) -> Result<LlmAssistantTurn, AppError> {
    let LlmCallParams {
        provider_type,
        api_key,
        base_url,
        chat_path,
        model,
        messages,
        tools,
        generate_reasoning,
        max_completion_tokens,
        thinking_budget_tokens,
        cache_ttl,
        branch_points,
        started_relay,
    } = params;
    if provider_type == ProviderType::Mock {
        // The started line is emitted unconditionally (no dispatch to race) so tests observe it even on a fast mock.
        if let Some(relay) = started_relay {
            relay.send_started();
        }
        return mock::mock_call(
            model,
            messages,
            tools,
            generate_reasoning,
            max_completion_tokens,
            thinking_budget_tokens,
        )
        .await;
    }

    // Chat URL = BASE_URL + chat path, string-concatenated with exactly one
    // separating slash. Deliberately NOT Url::join: join has segment-replacement
    // semantics (a base_url path would be clobbered); BASE_URL is a host root
    // and the path appends verbatim.
    let chat_url = format!("{}/{}", base_url.trim_end_matches('/'), chat_path.trim_start_matches('/'));
    let url =
        url::Url::parse(&chat_url).map_err(|e| AppError::InternalError(anyhow::anyhow!("Invalid API URL: {}", e)))?;

    let body = match provider_type {
        ProviderType::AnthropicCompatible => anthropic::anthropic_body(
            model,
            messages,
            tools,
            generate_reasoning,
            max_completion_tokens,
            thinking_budget_tokens,
            cache_ttl,
            branch_points,
        ),
        ProviderType::OpenAiCompatible => openai::openai_body(
            model,
            messages,
            tools,
            generate_reasoning,
            max_completion_tokens,
            cache_ttl,
            branch_points,
        )?,
        ProviderType::Mock => json!({}),
    };

    let mut request = client.post(url).json(&body);

    for (name, value) in provider_type.auth_headers(api_key) {
        request = request.header(&name, &value);
    }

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

    let turn = match provider_type {
        ProviderType::AnthropicCompatible => anthropic::parse_anthropic_response(&json),
        ProviderType::OpenAiCompatible => openai::parse_openai_response(&json),
        ProviderType::Mock => unreachable!("mock returns before this point"),
    }?;

    Ok(turn)
}

/// `Synthetic` maps to `"user"` by deliberate choice, not a fallback: the OpenAI
/// `developer` role was considered and not adopted. Anthropic overrides to
/// `"system"` via `anthropic_role`.
pub(crate) fn role_str(role: MessageRole) -> &'static str {
    match role {
        MessageRole::System => "system",
        MessageRole::User => "user",
        MessageRole::Assistant => "assistant",
        MessageRole::Synthetic => "user",
    }
}

/// Test-only fixture value mirroring the provisioner's constant: `MAX_COMPLETION_TOKENS`
/// is a required env key, so production code never falls back to this.
#[cfg(test)]
pub(crate) const DEFAULT_MAX_COMPLETION_TOKENS: u64 = 128 * 1024;
