use crate::error::{AppError, AppResult};
use axum::extract::State;
use axum::Json;
use serde_json::Value;
use sqlx::sqlite::SqliteConnection;
use sqlx::sqlite::SqlitePool;
use sqlx::Column;
use sqlx::Row;
use std::sync::Arc;

/// Supported LLM provider types.
/// Each variant dictates auth headers, API paths, and model query logic.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ProviderType {
    AnthropicCompatible,
    OpenAiCompatible,
    Mock,
}

impl ProviderType {
    /// Parse from a string value (e.g. from `.env`). Fails on any value that
    /// is not one of the three canonical spellings — a typo must not silently
    /// switch the API shape.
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

    /// The auth header name and value for this provider.
    /// Returns (header_name, header_value) pairs.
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
            Self::Mock => Vec::new(), // no auth headers for mock
        }
    }

    /// The chat/inference endpoint path appended to `base_url`.
    /// Leading slash is optional — `Url::join()` handles both.
    pub fn chat_path(&self) -> &str {
        match self {
            Self::AnthropicCompatible => "v1/messages",
            Self::OpenAiCompatible => "v1/chat/completions",
            Self::Mock => "v1/chat/completions", // never actually called for Mock
        }
    }

    /// The models enumeration endpoint path appended to `base_url`.
    ///
    /// Dialect-blind on purpose: both real dialects serve the models listing
    /// at `v1/models` — only the chat path is dialect-split (see
    /// `chat_path`). The response shapes differ slightly (Anthropic's
    /// paginated envelope + `display_name` vs OpenAI's `object:"list"` + no
    /// name field); the `/models` handler parses the superset of both (see
    /// `handlers::models::parse_models`).
    ///
    /// Leading slash is optional — `Url::join()` handles both.
    pub fn models_path(&self) -> &str {
        match self {
            Self::AnthropicCompatible => "v1/models",
            Self::OpenAiCompatible => "v1/models",
            Self::Mock => "v1/models", // never actually called for Mock
        }
    }
}

pub struct AppState {
    pub db: SqlitePool,
    /// Read-only pool for /query and the query_sql native tool: writes are
    /// structurally impossible at the storage engine, so the guard only
    /// checks statement shape + table scope.
    pub db_ro: SqlitePool,
    pub api_key: String,
    pub api_url: String,
    pub provider_type: ProviderType,
    pub client: reqwest::Client,
    /// System prompt loaded from system-prompt.txt at startup.
    pub system_prompt: String,
    /// Derive (re-derive) prompt loaded from derive-prompt.txt at startup
    /// (plan 0109 Inc 4) — the System message for `POST /calibration/derive`.
    /// Same convention as `system_prompt`: the file bytes ARE the prompt
    /// (raw read, no trim), so the file must be exactly the prompt text.
    pub derive_prompt: String,
    /// Inclusion-pass prompt loaded from inclusion-prompt.txt at startup
    /// (D11, plan 0128) — the System message for the save-time inclusion pass
    /// (Inc 4). Same convention as `derive_prompt`: the file bytes ARE the
    /// prompt (raw read, no trim), resolved at assembly with the `{{var}}`
    /// placeholders (D11) by its use site.
    ///
    /// Loaded and startup-validated by Inc 1 (plan 0128); its use site (the
    /// Inc 4 save-time inclusion pass) is not yet present, so the field is
    /// temporarily dead. `#[expect(dead_code)]` self-flags when Inc 4 reads
    /// it — remove the attribute then.
    #[expect(dead_code)]
    pub inclusion_prompt: String,
    /// Optional fallback model id (plan 0052, inc 3, option (b)). When `Some`,
    /// the `/models` handler returns a single-model list for this id if the
    /// upstream `/models` fetch fails or yields no `data` array — explicit user
    /// config for dialects whose `/models` endpoint doesn't work. When `None`
    /// (unset), `/models` errors exactly as it always has (no silent fallback).
    pub default_model: Option<String>,
    /// The registry of in-flight generations (plan 0111 Inc 4, D6): at most
    /// one generation per conversation, each carrying its cancellation token,
    /// its broadcast relay channel, and its monotonic seq. No DB involvement —
    /// the state lives in the process for the lifetime of the generation.
    pub generations: std::sync::Arc<crate::generation::GenerationRegistry>,
}

pub async fn health_check(State(state): State<Arc<AppState>>) -> Json<Value> {
    let provider = match state.provider_type {
        ProviderType::AnthropicCompatible => "anthropic_compatible",
        ProviderType::OpenAiCompatible => "openai_compatible",
        ProviderType::Mock => "mock",
    };
    Json(serde_json::json!({ "status": "ok", "provider": provider }))
}

/// Load the real (default) user background content from the database. The
/// background is keyed; production always reads `key = 'default'` (the row the
/// frontend edits). A genuinely absent background (no `default` row or empty
/// content) is the empty string; any other failure is a real DB error and
/// propagates — never a silent default.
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

/// Convert a sqlx::Row to a serde_json::Value (column name -> typed value).
pub fn row_to_json_value(row: &sqlx::sqlite::SqliteRow) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    for i in 0..row.len() {
        let name = row.column(i).name();
        // Option rungs: try Option<i64> first (INTEGER, full range), then
        // Option<f64> (REAL), then Option<String> (TEXT). A bare i64/i32
        // rung decodes SQL NULL as 0 — the Option wrapper decodes NULL as
        // None, so a NULL falls through every rung to the documented Null.
        // BLOB has no representation here and falls through to null — none
        // of the six queryable tables (applications, calibration_questions,
        // conversations, conversation_messages, conversation_applications,
        // user_background) has a BLOB column.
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
        "CONVERSATIONS",
        "CONVERSATION_MESSAGES",
        "CONVERSATION_APPLICATIONS",
        "USER_BACKGROUND",
    ];
    let has_allowed_table = allowed_tables
        .iter()
        .any(|table| query_upper.contains(table) && (query_upper.contains("FROM") || query_upper.contains("JOIN")));

    if !has_allowed_table {
        return Err(AppError::ValidationError(
            "Query must target the 'applications', 'calibration_questions', 'conversations', 'conversation_messages', 'conversation_applications', or 'user_background' tables.".to_string(),
        ));
    }

    Ok(())
}

/// Fetch the conversation's model_id, failing loudly when it is NULL —
/// the same contract for chat, branching, and forking.
pub async fn get_conversation_model_id(pool: &SqlitePool, conv_id: &str) -> AppResult<String> {
    let row = sqlx::query_scalar!("SELECT model_id FROM conversations WHERE id = ?", conv_id)
        .fetch_one(pool)
        .await
        .map_err(AppError::DatabaseError)?;
    row.ok_or_else(|| AppError::InternalError(anyhow::anyhow!("conversation {conv_id} has no model_id")))
}

/// Bump the conversation's content markers IN the given transaction (plan
/// 0111 Inc 3, D4): `revision = revision + 1, updated_at = datetime('now')`.
/// Called from EVERY content-commit site (the verified commit list) so a
/// conversation's `revision` counts its content commits and `updated_at`
/// tracks its last content change. The two writes land in the caller's
/// transaction, so they commit atomically with the content change. A no-op
/// commit — one that changes no conversation content (a navigation-only bvcv
/// PUT, a fork's source-conversation bvcv persist) — must NOT call this.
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

/// Bump the message node's content revision IN the given transaction (plan
/// 0124 Inc 1): `revision = revision + 1` on `conversation_messages`. Called
/// from EVERY content-commit site that creates or changes a node (new row
/// insert, edit, provisional promotion, branch child creation, continue
/// extension), alongside [`bump_conversation_content`] in the SAME
/// transaction — the conversation-level pair stays (plan 0124 "Not
/// pre-committed": retiring it is a separate cleanup), and the node pair is
/// the generalized, per-node marker. The write lands in the caller's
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
    use super::ProviderType;

    /// K3t: the three canonical PROVIDER_TYPE spellings parse; a typo is an
    /// `Err` — no silent fallback to a different API shape. The old
    /// shorthands (`"openai"`, `"anthropic"`) are typos now and must not
    /// parse.
    #[test]
    fn provider_type_from_str() {
        assert!(ProviderType::from_str("openai_compatible").is_ok());
        assert!(ProviderType::from_str("anthropic_compatible").is_ok());
        assert!(ProviderType::from_str("mock").is_ok());

        assert!(ProviderType::from_str("openai").is_err());
        assert!(ProviderType::from_str("bogus").is_err());
    }
}
