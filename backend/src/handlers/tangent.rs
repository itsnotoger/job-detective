//! Conversation tangent probe.
//!
//! Asks a one-off question against a conversation's exact resolved context -
//! system prompt, tool set, and history up to a leaf - without persisting the
//! question. Returns the provider's raw answer text; parsing is the caller's job.

use crate::content::ContentBlock;
use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::generation::GenRelay;
use crate::handlers::tool_loop::build_llm_input;
use crate::llm::{call_llm, CacheTtl, LlmCallParams, Message, MessageRole};
use crate::tools::ToolSpec;
use std::sync::{Arc, OnceLock};

/// The request carries the conversation's exact resolved system prompt, the
/// resolved tool set in payload order, and the full history up to the leaf -
/// the same prefix a normal conversation request would carry. The question is
/// appended as a trailing user message (`source_id: None`) that is never
/// persisted; `max_tokens` overrides the per-request completion cap.
/// Cancellation surfaces as `Err(InternalError)`.
#[allow(clippy::too_many_arguments)]
pub async fn conversation_tangent(
    state: &Arc<AppState>,
    relay: &GenRelay,
    leaf_id: &str,
    model: &str,
    resolved_specs: &[ToolSpec],
    cache_ttl: CacheTtl,
    question: &str,
    max_tokens: u64,
    generate_reasoning: bool,
) -> AppResult<String> {
    let (mut messages, branch_points) = build_llm_input(state, leaf_id, resolved_specs).await?;
    messages.push(Message {
        role: MessageRole::User,
        content: vec![ContentBlock::Text { text: question.to_string() }],
        source_id: None,
    });
    let turn = tokio::select! {
        res = call_llm(
            &state.client,
            LlmCallParams {
                provider_type: state.provider_type,
                api_key: &state.api_key,
                base_url: &state.api_url,
                chat_path: state.chat_path(),
                model,
                messages: &messages,
                tools: resolved_specs,
                generate_reasoning,
                max_completion_tokens: max_tokens,
                thinking_budget_tokens: state.thinking_budget_tokens,
                cache_ttl,
                branch_points: &branch_points,
                started_relay: Some(relay),
            },
        ) => res?,
        _ = relay.token().cancelled() => {
            return Err(AppError::InternalError(anyhow::anyhow!(
                "tangent generation cancelled via relay token"
            )));
        }
    };
    Ok(turn.text())
}

pub(crate) fn round_limit_eval_question(template: &str, limit: usize) -> String {
    let values = std::collections::HashMap::from([("limit".to_string(), limit.to_string())]);
    crate::llm::template::resolve(template, &values)
        .unwrap_or_else(|e| panic!("round-limit-eval.txt template failed to resolve: {e}"))
}

static ROUND_LIMIT_EVAL_TEMPLATE: OnceLock<String> = OnceLock::new();

pub(crate) fn set_round_limit_eval_template(template: String) {
    ROUND_LIMIT_EVAL_TEMPLATE
        .set(template)
        .unwrap_or_else(|_| panic!("round-limit eval template set more than once; main.rs loads it once at startup"));
}

pub(crate) fn round_limit_eval_template() -> &'static str {
    ROUND_LIMIT_EVAL_TEMPLATE
        .get()
        .map(String::as_str)
        .unwrap_or_else(|| panic!("round-limit eval template not initialized; main.rs must load .config/tangents/round-limit-eval.txt at startup"))
}

pub(crate) fn round_limit_eval_says_continue(answer: &str) -> bool {
    answer.trim().to_lowercase() == "true"
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn round_limit_eval_continue(
    state: &Arc<AppState>,
    relay: &GenRelay,
    leaf_id: &str,
    model: &str,
    resolved_specs: &[ToolSpec],
    cache_ttl: CacheTtl,
    limit: usize,
) -> bool {
    match conversation_tangent(
        state,
        relay,
        leaf_id,
        model,
        resolved_specs,
        cache_ttl,
        &round_limit_eval_question(&state.round_limit_eval_prompt, limit),
        // Anthropic requires thinking budget < max_tokens, so max_tokens=1 here
        // forces generate_reasoning=false; the app-wide startup guard cannot see
        // this per-request override. Enabling eval reasoning requires max_tokens
        // above the app-wide thinking budget.
        1,
        false,
    )
    .await
    {
        Ok(answer) => round_limit_eval_says_continue(&answer),
        Err(e) => {
            tracing::warn!("round-limit eval failed for leaf {leaf_id}: {e} - fail-closed to do-not-continue");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::conversation_tangent;

    use crate::content::ContentBlock;
    use crate::db::{AppState, ProviderType};
    use crate::generation::{GenRelay, Generation};
    use crate::llm::anthropic::{anthropic_body, DEFAULT_THINKING_BUDGET_TOKENS};
    use crate::llm::cache::CacheTtl;
    use crate::llm::messages::ShapedMessage;
    use crate::llm::openai::openai_body;
    use crate::llm::{build_messages, DEFAULT_MAX_COMPLETION_TOKENS};
    use crate::tools::ToolSpec;
    use serde_json::json;
    use std::sync::Arc;

    fn txt(s: &str) -> ContentBlock {
        ContentBlock::Text { text: s.to_string() }
    }

    fn two_tools() -> Vec<ToolSpec> {
        vec![
            ToolSpec {
                name: "query_sql".to_string(),
                description: "run a read-only query".to_string(),
                input_schema: json!({ "type": "object", "properties": { "query": { "type": "string" } } }),
                await_user_input: false,
                records_calibration: false,
            },
            ToolSpec {
                name: "ask_calibration".to_string(),
                description: "ask the user a calibration question".to_string(),
                input_schema: json!({ "type": "object", "properties": {} }),
                await_user_input: true,
                records_calibration: true,
            },
        ]
    }

    async fn in_memory_pool() -> sqlx::sqlite::SqlitePool {
        sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("in-memory pool connects")
    }

    async fn wire_state(system_prompt: &str) -> Arc<AppState> {
        let db = in_memory_pool().await;
        sqlx::query("CREATE TABLE user_background (key TEXT PRIMARY KEY NOT NULL, content TEXT NOT NULL DEFAULT '')")
            .execute(&db)
            .await
            .expect("user_background table creates");
        Arc::new(AppState {
            db: db.clone(),
            db_ro: db,
            api_key: "test".to_string(),
            api_url: "http://localhost:1234".to_string(),
            chat_path_override: None,
            models_path_override: None,
            provider_type: ProviderType::Mock,
            max_completion_tokens: DEFAULT_MAX_COMPLETION_TOKENS,
            thinking_budget_tokens: DEFAULT_THINKING_BUDGET_TOKENS,
            client: reqwest::Client::new(),
            system_prompt: system_prompt.to_string(),
            derive_prompt: String::new(),
            inclusion_prompt: String::new(),
            fetch_prompt: String::new(),
            round_limit_eval_prompt: String::new(),
            generations: Arc::new(crate::generation::GenerationRegistry::new()),
            tools: Vec::new(),
        })
    }

    fn tangent_history() -> Vec<ShapedMessage> {
        vec![
            ShapedMessage { id: Some("u1".to_string()), role: "user".to_string(), blocks: vec![txt("hello")] },
            ShapedMessage {
                id: Some("a1".to_string()),
                role: "assistant".to_string(),
                blocks: vec![txt("assistant reply")],
            },
        ]
    }

    fn count_cache_controls(body: &serde_json::Value) -> usize {
        body["messages"]
            .as_array()
            .expect("messages array")
            .iter()
            .map(|m| {
                m["content"]
                    .as_array()
                    .map_or(0, |blocks| blocks.iter().filter(|b| b.get("cache_control").is_some()).count())
            })
            .sum()
    }

    fn count_openai_breakpoints(body: &serde_json::Value) -> usize {
        body["messages"]
            .as_array()
            .expect("messages array")
            .iter()
            .filter(|m| m["content"].is_array())
            .map(|m| {
                m["content"]
                    .as_array()
                    .expect("content array")
                    .iter()
                    .filter(|p| p.get("prompt_cache_breakpoint").is_some())
                    .count()
            })
            .sum()
    }

    #[tokio::test]
    async fn tangent_anthropic_body_prefix_matches_normal_request() {
        let state = wire_state("TANGENT SYS PROMPT").await;
        let history = tangent_history();
        let normal_msgs = build_messages(&state, &history, None).await.expect("normal build_messages");
        let tangent_msgs = build_messages(&state, &history, Some("continue?")).await.expect("tangent build_messages");
        let tools = two_tools();
        let normal_body =
            anthropic_body("m", &normal_msgs, &tools, false, 4096, DEFAULT_THINKING_BUDGET_TOKENS, CacheTtl::Off, &[]);
        let tangent_body =
            anthropic_body("m", &tangent_msgs, &tools, false, 1, DEFAULT_THINKING_BUDGET_TOKENS, CacheTtl::Off, &[]);

        assert_eq!(tangent_body["messages"][0], normal_body["messages"][0], "system prompt bytes must match");
        assert_eq!(tangent_body["tools"], normal_body["tools"], "tools array must match");
        assert_eq!(tangent_body["max_tokens"], json!(1), "tangent max_tokens override");
        assert_eq!(normal_body["max_tokens"], json!(4096), "normal max_tokens untouched");
        let normal_len = normal_body["messages"].as_array().expect("messages").len();
        let tangent_msgs_arr = tangent_body["messages"].as_array().expect("messages");
        assert_eq!(tangent_msgs_arr.len(), normal_len + 1, "tangent appends exactly the question");
        for i in 0..normal_len {
            assert_eq!(tangent_msgs_arr[i], normal_body["messages"][i], "history prefix element {i} must match");
        }
        assert_eq!(tangent_msgs_arr[normal_len]["role"], json!("user"));
        assert_eq!(tangent_msgs_arr[normal_len]["content"][0]["text"], json!("continue?"));
    }

    #[tokio::test]
    async fn tangent_openai_body_prefix_matches_normal_request() {
        let state = wire_state("TANGENT SYS PROMPT").await;
        let history = tangent_history();
        let normal_msgs = build_messages(&state, &history, None).await.expect("normal build_messages");
        let tangent_msgs = build_messages(&state, &history, Some("continue?")).await.expect("tangent build_messages");
        let tools = two_tools();
        let normal_body = openai_body("m", &normal_msgs, &tools, false, 4096, CacheTtl::Off, &[]).expect("normal body");
        let tangent_body = openai_body("m", &tangent_msgs, &tools, false, 1, CacheTtl::Off, &[]).expect("tangent body");

        assert_eq!(tangent_body["messages"][0], normal_body["messages"][0], "system prompt bytes must match");
        assert_eq!(tangent_body["tools"], normal_body["tools"], "tools array must match");
        assert_eq!(tangent_body["max_tokens"], json!(1), "tangent max_tokens override");
        assert_eq!(normal_body["max_tokens"], json!(4096), "normal max_tokens untouched");
        let normal_len = normal_body["messages"].as_array().expect("messages").len();
        let tangent_msgs_arr = tangent_body["messages"].as_array().expect("messages");
        assert_eq!(tangent_msgs_arr.len(), normal_len + 1, "tangent appends exactly the question");
        for i in 0..normal_len {
            assert_eq!(tangent_msgs_arr[i], normal_body["messages"][i], "history prefix element {i} must match");
        }
        assert_eq!(tangent_msgs_arr[normal_len]["role"], json!("user"));
        assert_eq!(tangent_msgs_arr[normal_len]["content"], json!("continue?"));
    }

    #[tokio::test]
    async fn tangent_anthropic_tail_marker_lands_on_the_question() {
        let state = wire_state("TANGENT SYS PROMPT").await;
        let tangent_msgs =
            build_messages(&state, &tangent_history(), Some("continue?")).await.expect("tangent build_messages");
        let tools = two_tools();
        let body =
            anthropic_body("m", &tangent_msgs, &tools, false, 1, DEFAULT_THINKING_BUDGET_TOKENS, CacheTtl::Short, &[]);

        assert_eq!(count_cache_controls(&body), 1, "exactly one message marker: the tail on the question");
        let last = body["messages"].as_array().expect("messages").len() - 1;
        assert_eq!(
            body["messages"][last]["content"][0]["cache_control"],
            json!({ "type": "ephemeral", "ttl": "5m" }),
            "the tail marker sits on the tangent question's text block"
        );
        assert_eq!(body["tools"][1]["cache_control"], json!({ "type": "ephemeral", "ttl": "5m" }));
    }

    #[tokio::test]
    async fn tangent_openai_tail_marker_lands_on_the_question() {
        let state = wire_state("TANGENT SYS PROMPT").await;
        let tangent_msgs =
            build_messages(&state, &tangent_history(), Some("continue?")).await.expect("tangent build_messages");
        let tools = two_tools();
        let body = openai_body("m", &tangent_msgs, &tools, false, 1, CacheTtl::Short, &[]).expect("tangent body");

        assert_eq!(count_openai_breakpoints(&body), 2, "system + question breakpoints");
        assert_eq!(
            body["messages"][0]["content"][0]["prompt_cache_breakpoint"],
            json!({ "mode": "explicit", "ttl": "30m" }),
            "the system message carries the slot-1 breakpoint"
        );
        let last = body["messages"].as_array().expect("messages").len() - 1;
        assert_eq!(
            body["messages"][last]["content"][0]["prompt_cache_breakpoint"],
            json!({ "mode": "explicit", "ttl": "30m" }),
            "the tail breakpoint sits on the tangent question"
        );
        assert_eq!(body["messages"][last]["content"][0]["text"], json!("continue?"));
    }

    #[tokio::test]
    async fn tangent_cache_off_yields_no_markers() {
        let state = wire_state("TANGENT SYS PROMPT").await;
        let tangent_msgs =
            build_messages(&state, &tangent_history(), Some("continue?")).await.expect("tangent build_messages");
        let tools = two_tools();
        let anthropic =
            anthropic_body("m", &tangent_msgs, &tools, false, 1, DEFAULT_THINKING_BUDGET_TOKENS, CacheTtl::Off, &[]);
        let openai = openai_body("m", &tangent_msgs, &tools, false, 1, CacheTtl::Off, &[]).expect("tangent body");

        assert_eq!(count_cache_controls(&anthropic), 0, "Off: no cache_control on messages");
        assert_eq!(anthropic["tools"][1].get("cache_control"), None, "Off: no cache_control on tools");
        assert_eq!(count_openai_breakpoints(&openai), 0, "Off: no breakpoints");
        assert_eq!(openai["prompt_cache_options"], json!({ "mode": "explicit" }));
    }

    #[tokio::test]
    async fn tangent_mock_provider_flows_end_to_end() {
        let db = in_memory_pool().await;
        sqlx::query("CREATE TABLE user_background (key TEXT PRIMARY KEY NOT NULL, content TEXT NOT NULL DEFAULT '')")
            .execute(&db)
            .await
            .expect("user_background table creates");
        sqlx::query(
            "CREATE TABLE conversation_messages (
                id TEXT PRIMARY KEY,
                conversation_id TEXT NOT NULL,
                role TEXT NOT NULL,
                content TEXT NOT NULL,
                created_at TEXT,
                parent_message_id TEXT,
                variant INTEGER NOT NULL,
                run_id TEXT,
                stop_reason TEXT,
                provisional BOOLEAN NOT NULL DEFAULT 0,
                branch_viewed_child_variant INTEGER NOT NULL DEFAULT 1,
                source_variant INTEGER NULL,
                UNIQUE (parent_message_id, variant)
            )",
        )
        .execute(&db)
        .await
        .expect("conversation_messages table creates");
        sqlx::query(
            "CREATE TABLE content_blocks (
                id TEXT PRIMARY KEY,
                message_id TEXT NOT NULL,
                position INTEGER NOT NULL,
                content_type TEXT NOT NULL,
                payload TEXT NOT NULL,
                meta TEXT NOT NULL,
                is_error BOOLEAN,
                references_tool_use_block_id TEXT,
                UNIQUE (message_id, position)
            )",
        )
        .execute(&db)
        .await
        .expect("content_blocks table creates");
        sqlx::query("INSERT INTO conversation_messages (id, conversation_id, role, content, parent_message_id, variant, branch_viewed_child_variant, provisional) VALUES ('u1', 'c1', 'user', '[]', NULL, 0, 1, 0)")
            .execute(&db)
            .await
            .expect("U row inserts");
        sqlx::query("INSERT INTO conversation_messages (id, conversation_id, role, content, parent_message_id, variant, run_id, stop_reason, branch_viewed_child_variant, provisional) VALUES ('a1', 'c1', 'assistant', '[]', 'u1', 1, 'r_a1', 'end_turn', 1, 0)")
            .execute(&db)
            .await
            .expect("A row inserts");
        sqlx::query("INSERT INTO content_blocks (id, message_id, position, content_type, payload, meta, is_error, references_tool_use_block_id) VALUES ('cb_u1', 'u1', 0, 'text', '\"hello\"', '{}', NULL, NULL)")
            .execute(&db)
            .await
            .expect("U block inserts");
        sqlx::query("INSERT INTO content_blocks (id, message_id, position, content_type, payload, meta, is_error, references_tool_use_block_id) VALUES ('cb_a1', 'a1', 0, 'text', '\"assistant reply\"', '{}', NULL, NULL)")
            .execute(&db)
            .await
            .expect("A block inserts");

        let state = Arc::new(AppState {
            db: db.clone(),
            db_ro: db,
            api_key: "test".to_string(),
            api_url: "http://localhost:1234".to_string(),
            chat_path_override: None,
            models_path_override: None,
            provider_type: ProviderType::Mock,
            max_completion_tokens: DEFAULT_MAX_COMPLETION_TOKENS,
            thinking_budget_tokens: DEFAULT_THINKING_BUDGET_TOKENS,
            client: reqwest::Client::new(),
            system_prompt: String::new(),
            derive_prompt: String::new(),
            inclusion_prompt: String::new(),
            fetch_prompt: String::new(),
            round_limit_eval_prompt: String::new(),
            generations: Arc::new(crate::generation::GenerationRegistry::new()),
            tools: Vec::new(),
        });
        let (gen, _rx) = Generation::new();
        let relay = GenRelay::new(gen, "c1".to_string());

        let answer = conversation_tangent(
            &state,
            &relay,
            "a1",
            "mock-model",
            &two_tools(),
            CacheTtl::Off,
            "continue?",
            1,
            false,
        )
        .await
        .expect("the Mock provider must not crash through the tangent flow");
        assert!(answer.contains("continue?"), "the tangent question reached the provider: {answer}");
        assert!(answer.contains("mock llm response"), "the mock echo came back: {answer}");
    }
}
