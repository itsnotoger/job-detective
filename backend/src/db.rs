use crate::error::{AppError, AppResult};
use axum::extract::State;
use axum::Json;
use serde_json::Value;
use sqlx::sqlite::SqliteConnection;
use sqlx::sqlite::SqlitePool;
use sqlx::Column;
use sqlx::Row;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ProviderType {
    AnthropicCompatible,
    OpenAiCompatible,
    Mock,
}

impl ProviderType {
    pub fn from_str(s: &str) -> Result<Self, String> {
        match s.to_lowercase().as_str() {
            "anthropic_compatible" => Ok(Self::AnthropicCompatible),
            "openai_compatible" => Ok(Self::OpenAiCompatible),
            "mock" => Ok(Self::Mock),
            other => Err(format!(
                "unknown PROVIDER_TYPE {other:?}; valid values: openai_compatible, anthropic_compatible, mock"
            )),
        }
    }

    pub fn auth_headers(&self, api_key: &str) -> Vec<(String, String)> {
        match self {
            Self::AnthropicCompatible => {
                vec![
                    ("x-api-key".to_string(), api_key.to_string()),
                    ("anthropic-version".to_string(), "2024-10-22".to_string()),
                ]
            }
            Self::OpenAiCompatible => {
                vec![("Authorization".to_string(), format!("Bearer {}", api_key))]
            }
            Self::Mock => Vec::new(),
        }
    }

    /// Default chat endpoint path appended to the base URL for this provider
    /// type. The `CHAT_PATH` env override replaces this via
    /// [`effective_chat_path`].
    pub fn chat_path(&self) -> &'static str {
        match self {
            Self::AnthropicCompatible => "v1/messages",
            Self::OpenAiCompatible => "v1/chat/completions",
            Self::Mock => "v1/chat/completions",
        }
    }

    /// The models enumeration endpoint path appended to `base_url`.
    /// Dialect-blind on purpose: both real dialects serve the models listing
    /// at `v1/models` — only the chat path is dialect-split (see
    /// `chat_path`). The two response shapes differ and the `/models`
    /// handler parses the superset of both (see
    /// `handlers::models::parse_models`).
    /// Leading slash is optional — `Url::join()` handles both.
    pub fn models_path(&self) -> &'static str {
        match self {
            Self::AnthropicCompatible => "v1/models",
            Self::OpenAiCompatible => "v1/models",
            Self::Mock => "v1/models",
        }
    }
}

/// Effective chat endpoint path selection: the `CHAT_PATH` override wins when
/// set and non-empty (whitespace-only counts as unset), for ANY provider type;
/// otherwise the per-provider default from [`ProviderType::chat_path`].
pub fn effective_chat_path(provider: ProviderType, override_path: Option<&str>) -> &str {
    match override_path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(path) => path,
        None => provider.chat_path(),
    }
}

pub fn effective_models_path(provider: ProviderType, override_path: Option<&str>) -> &str {
    match override_path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(path) => path,
        None => provider.models_path(),
    }
}

pub struct AppState {
    pub db: SqlitePool,
    pub db_ro: SqlitePool,
    pub api_key: String,
    pub api_url: String,
    pub provider_type: ProviderType,
    /// `CHAT_PATH` override (see [`effective_chat_path`]).
    pub chat_path_override: Option<String>,
    pub models_path_override: Option<String>,
    pub max_completion_tokens: u64,
    pub thinking_budget_tokens: u64,
    pub client: reqwest::Client,
    pub system_prompt: String,
    pub derive_prompt: String,
    pub inclusion_prompt: String,
    pub fetch_prompt: String,
    pub round_limit_eval_prompt: String,
    pub generations: std::sync::Arc<crate::generation::GenerationRegistry>,
    pub tools: Vec<crate::tools::ToolBagSpec>,
}

impl AppState {
    /// See [`effective_chat_path`].
    pub fn chat_path(&self) -> &str {
        effective_chat_path(self.provider_type, self.chat_path_override.as_deref())
    }

    pub fn models_path(&self) -> &str {
        effective_models_path(self.provider_type, self.models_path_override.as_deref())
    }
}

pub async fn health_check(State(state): State<Arc<AppState>>) -> Json<Value> {
    let provider = match state.provider_type {
        ProviderType::AnthropicCompatible => "anthropic_compatible",
        ProviderType::OpenAiCompatible => "openai_compatible",
        ProviderType::Mock => "mock",
    };
    Json(serde_json::json!({ "status": "ok", "provider": provider }))
}

pub async fn load_user_background(state: &Arc<AppState>) -> AppResult<String> {
    match sqlx::query!("SELECT content FROM user_background WHERE key = 'default'").fetch_optional(&state.db).await {
        Ok(Some(r)) => {
            let c = r.content;
            Ok(if c.is_empty() { String::new() } else { c })
        }
        Ok(None) => Ok(String::new()),
        Err(e) => Err(AppError::DatabaseError(e)),
    }
}

pub fn row_to_json_value(row: &sqlx::sqlite::SqliteRow) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    for i in 0..row.len() {
        let name = row.column(i).name();
        // Option rungs: try Option<i64> first (INTEGER, full range), then
        // Option<f64> (REAL), then Option<String> (TEXT). A bare i64/i32 rung
        // decodes SQL NULL as 0 — a corrupt value; the Option wrapper decodes
        // NULL as None, so a NULL falls through to the final Null. BLOB has
        // no rung in this ladder, and none of the queryable tables has a
        // BLOB column (the table whitelist lives in `validate_query`).
        let value = row
            .try_get::<Option<i64>, _>(i)
            .ok()
            .and_then(|v| v.map(|v| serde_json::json!(v)))
            .or_else(|| row.try_get::<Option<f64>, _>(i).ok().and_then(|v| v.map(|v| serde_json::json!(v))))
            .or_else(|| row.try_get::<Option<String>, _>(i).ok().and_then(|v| v.map(|v| serde_json::json!(v))))
            .unwrap_or(serde_json::Value::Null);
        map.insert(name.to_string(), value);
    }
    serde_json::Value::Object(map)
}

pub fn validate_query(query: &str) -> AppResult<()> {
    let query_upper = query.to_uppercase();

    if query.contains(';') {
        return Err(AppError::ValidationError("Multiple statements are not allowed.".to_string()));
    }

    if !query_upper.starts_with("SELECT") && !query_upper.starts_with("WITH") {
        return Err(AppError::ValidationError("Only SELECT statements are allowed for safety.".to_string()));
    }

    let allowed_tables = [
        "APPLICATIONS",
        "CALIBRATION_QUESTIONS",
        "CONTENT_BLOCKS",
        "CONVERSATIONS",
        "CONVERSATION_MESSAGES",
        "CONVERSATION_APPLICATIONS",
        "USER_BACKGROUND",
        "IMPORT_DEFERRED_ROWS",
    ];
    let has_allowed_table = allowed_tables
        .iter()
        .any(|table| query_upper.contains(table) && (query_upper.contains("FROM") || query_upper.contains("JOIN")));

    if !has_allowed_table {
        return Err(AppError::ValidationError(
            "Query must target the 'applications', 'calibration_questions', 'content_blocks', 'conversations', 'conversation_messages', 'conversation_applications', 'user_background', or 'import_deferred_rows' tables.".to_string(),
        ));
    }

    Ok(())
}

pub async fn get_conversation_model_id(pool: &SqlitePool, conv_id: &str) -> AppResult<String> {
    let row = sqlx::query_scalar!("SELECT model_id FROM conversations WHERE id = ?", conv_id)
        .fetch_one(pool)
        .await
        .map_err(AppError::DatabaseError)?;
    row.ok_or_else(|| AppError::InternalError(anyhow::anyhow!("conversation {conv_id} has no model_id")))
}

/// Bump the conversation's content markers IN the given transaction:
/// `revision = revision + 1, updated_at = datetime('now')`. Called from
/// EVERY content-commit site so `revision` counts its content commits and
/// `updated_at` tracks its last content change; both writes land in the
/// caller's transaction, so they commit atomically with the content
/// change. A no-op commit — one that changes no conversation content (a
/// navigation-only bvcv PUT, a fork's source-conversation bvcv persist) —
/// must NOT call this.
pub async fn bump_conversation_content(tx: &mut SqliteConnection, conversation_id: &str) -> AppResult<()> {
    sqlx::query!(
        "UPDATE conversations SET revision = revision + 1, updated_at = datetime('now') WHERE id = ?",
        conversation_id
    )
    .execute(tx)
    .await
    .map_err(AppError::DatabaseError)?;
    Ok(())
}

/// Bump the message node's content revision IN the given transaction:
/// `revision = revision + 1` on `conversation_messages`. Called from every
/// content-commit site that creates or changes a node, alongside
/// [`bump_conversation_content`] in the SAME transaction — the node pair is
/// the generalized, per-node marker, and the conversation-level pair stays
/// (retiring it is a separate cleanup). The write lands in the caller's
/// transaction, so it commits atomically with the content change. A commit
/// that changes no node content (a deletion, a navigation-only bvcv PUT, a
/// rollback) must NOT bump a node.
pub async fn bump_node_revision(tx: &mut SqliteConnection, node_id: &str) -> AppResult<()> {
    sqlx::query!("UPDATE conversation_messages SET revision = revision + 1 WHERE id = ?", node_id)
        .execute(tx)
        .await
        .map_err(AppError::DatabaseError)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{effective_chat_path, effective_models_path, ProviderType};

    #[test]
    fn provider_type_from_str() {
        assert!(ProviderType::from_str("openai_compatible").is_ok());
        assert!(ProviderType::from_str("anthropic_compatible").is_ok());
        assert!(ProviderType::from_str("mock").is_ok());

        assert!(ProviderType::from_str("openai").is_err());
        assert!(ProviderType::from_str("bogus").is_err());
    }

    #[test]
    fn chat_path_defaults_per_provider_type() {
        assert_eq!(effective_chat_path(ProviderType::OpenAiCompatible, None), "v1/chat/completions");
        assert_eq!(effective_chat_path(ProviderType::Mock, None), "v1/chat/completions");
        assert_eq!(effective_chat_path(ProviderType::AnthropicCompatible, None), "v1/messages");
    }

    #[test]
    fn chat_path_override_wins_for_every_provider_type() {
        for provider in [ProviderType::OpenAiCompatible, ProviderType::Mock, ProviderType::AnthropicCompatible] {
            assert_eq!(
                effective_chat_path(provider, Some("/v1beta/openai/chat/completions")),
                "/v1beta/openai/chat/completions"
            );
        }
    }

    #[test]
    fn chat_path_override_empty_or_whitespace_falls_back_to_default() {
        for provider in [ProviderType::OpenAiCompatible, ProviderType::Mock, ProviderType::AnthropicCompatible] {
            assert_eq!(effective_chat_path(provider, Some("")), provider.chat_path());
            assert_eq!(effective_chat_path(provider, Some("   ")), provider.chat_path());
            assert_eq!(effective_chat_path(provider, None), provider.chat_path());
        }
    }

    #[test]
    fn models_path_defaults_per_provider_type() {
        for provider in [ProviderType::OpenAiCompatible, ProviderType::Mock, ProviderType::AnthropicCompatible] {
            assert_eq!(effective_models_path(provider, None), "v1/models");
        }
    }

    #[test]
    fn models_path_override_wins_for_every_provider_type() {
        for provider in [ProviderType::OpenAiCompatible, ProviderType::Mock, ProviderType::AnthropicCompatible] {
            assert_eq!(effective_models_path(provider, Some("/v1beta/openai/models")), "/v1beta/openai/models");
        }
    }

    #[test]
    fn models_path_override_empty_or_whitespace_falls_back_to_default() {
        for provider in [ProviderType::OpenAiCompatible, ProviderType::Mock, ProviderType::AnthropicCompatible] {
            assert_eq!(effective_models_path(provider, Some("")), provider.models_path());
            assert_eq!(effective_models_path(provider, Some("   ")), provider.models_path());
            assert_eq!(effective_models_path(provider, None), provider.models_path());
        }
    }
}
