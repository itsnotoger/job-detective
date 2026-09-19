use axum::{extract::State, Json};
use std::sync::Arc;
use crate::db::AppState;
use crate::error::AppResult;
use crate::content::ContentBlock;
use crate::llm::{call_llm, Message, MessageRole};
use crate::models::{InsightRequest, InsightResponse};

/// Extract the SQL query from an `execute_sql` tool call in the reply,
/// or `None` if the reply carries no such tool call.
///
/// Reuses the split-on-"[TOOL_CALL: execute_sql:" up-to-']' convention:
/// everything between the marker and the first `]`, trimmed.
fn extract_execute_sql_query(reply: &str) -> Option<String> {
    reply
        .split("[TOOL_CALL: execute_sql:")
        .nth(1)
        .and_then(|s| s.split(']').next())
        .map(|s| s.trim().to_string())
}

/// Serialize fetched rows to a JSON string for the tool-result feedback,
/// via the shared row->JSON ladder (`crate::db::row_to_json_value`).
///
/// Capped at 1000 rows (parity with /query's `ROW_CAP`): one tool call must
/// not dump the whole DB into the prompt. When truncated, a visible marker
/// is appended so the model (and any test inspecting the feedback) can see
/// the result is partial.
fn serialize_results(rows: &[sqlx::sqlite::SqliteRow]) -> String {
    const ROW_CAP: usize = 1000;
    let total = rows.len();
    let values: Vec<serde_json::Value> = rows
        .iter()
        .take(ROW_CAP)
        .map(|row| crate::db::row_to_json_value(row))
        .collect();
    let mut result = serde_json::to_string(&values).unwrap_or_else(|_| "[]".to_string());
    if total > ROW_CAP {
        result.push_str(&format!(" // [truncated: showing first {ROW_CAP} of {total} rows]"));
    }
    result
}

pub async fn generate_insight(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<InsightRequest>,
) -> AppResult<Json<InsightResponse>> {
    let agent_prompt = "You are a career data analyst. You have access to a SQL database of job applications.

    Your available tool is 'execute_sql'. Use it to query the database to find patterns or specific statistics.

    Schema:
    - applications: id, company, company_score, llm_score, source, resume_version, job_title, job_description, applicants, cover_letter, response_delay, initial_response, interview_invite, code_challenge, first_interview, tech_interview, declined_referred, score, reasons, job_type, extra_stats
    - conversations: id, title, model_id
    - conversation_applications: conversation_id, application_id, created_at
    - conversation_messages: id, conversation_id, role, content, created_at, parent_message_id, variant, branch_viewed_child_variant

    Workflow:
    1. Analyze the user's request.
    2. If data is needed, generate a tool call in this format:
       [TOOL_CALL: execute_sql: <SQL_QUERY>]
    3. Once you receive the tool result, provide a final synthesis.
    4. If you have enough info, provide the final answer.

    Be concise and data-driven. Your final output should be a summary of the findings.";

    // Append user background to the agent prompt (system prompt for insights).
    let user_bg = crate::db::load_user_background(&state).await?;
    let system_content = if !user_bg.is_empty() {
        format!("{}\n\nUser Background:\n{}", agent_prompt, user_bg)
    } else {
        agent_prompt.to_string()
    };

    // Build initial messages: system prompt + user request.
    let mut messages: Vec<Message> = vec![
        Message {
            role: MessageRole::System,
            content: vec![ContentBlock::Text { text: system_content }],
        },
        Message {
            role: MessageRole::User,
            content: vec![ContentBlock::Text {
                text: payload.prompt.clone(),
            }],
        },
    ];

    // Resolve model_id: require frontend to always provide one.
    let model_id = payload
        .model_id
        .clone()
        .ok_or_else(|| crate::error::AppError::ValidationError("model_id is required for insight generation".to_string()))?;

    const MAX_ITERATIONS: usize = 5;

    for _ in 0..MAX_ITERATIONS {
        // One LLM call per iteration with the full message history.
        let reply = call_llm(
            &state.client,
            state.provider_type,
            &state.api_key,
            &state.api_url,
            &model_id,
            &messages,
            &[], // /analyze keeps its text-marker loop; no native tools
            true, // /analyze has no reasoning toggle: the documented default
        )
        .await?
        .text();

        // The assistant reply is ALWAYS recorded before tool execution —
        // the model must see its own reply in the next iteration.
        messages.push(Message {
            role: MessageRole::Assistant,
            content: vec![ContentBlock::Text {
                text: reply.clone(),
            }],
        });

        if let Some(query) = extract_execute_sql_query(&reply) {
            if query.is_empty() {
                return Err(crate::error::AppError::InternalError(
                    anyhow::anyhow!(
                        "LLM emitted a malformed execute_sql tool call (empty query): {reply}"
                    ),
                ));
            }

            // --- Query Guard Validation ---
            let tool_result = match crate::db::validate_query(&query) {
                Err(e) => {
                    format!("ERROR - query rejected: {e}. Adjust the query and try again.")
                }
                Ok(()) => match sqlx::QueryBuilder::new(&query)
                    .build()
                    .fetch_all(&state.db_ro)
                    .await
                {
                    Ok(rows) => serialize_results(&rows),
                    Err(e) => {
                        format!("ERROR - query failed: {e}. Adjust the query and try again.")
                    }
                },
            };
            // ------------------------------

            // Feed the tool result back as a User message; the model gets a
            // retry round within MAX_ITERATIONS.
            messages.push(Message {
                role: MessageRole::User,
                content: vec![ContentBlock::Text {
                    text: format!(
                        "The execute_sql tool returned: {tool_result}\nOriginal request: {}",
                        payload.prompt
                    ),
                }],
            });
            continue;
        }

        if reply.contains("[TOOL_CALL:") {
            return Err(crate::error::AppError::InternalError(
                anyhow::anyhow!("LLM emitted an unsupported tool call: {reply}"),
            ));
        }

        return Ok(Json(InsightResponse { insight: reply }));
    }

    Err(crate::error::AppError::InternalError(
        anyhow::anyhow!(
            "Insight tool loop exceeded {MAX_ITERATIONS} iterations without a final answer"
        ),
    ))
}
