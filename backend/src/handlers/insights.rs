use axum::{extract::State, Json};
use std::sync::Arc;
use sqlx::Row;
use sqlx::Column;
use crate::db::AppState;
use crate::error::AppResult;
use crate::llm::{call_llm, Message, MessageRole};
use crate::models::{InsightRequest, InsightResponse};

pub async fn generate_insight(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<InsightRequest>,
) -> AppResult<Json<InsightResponse>> {
    let agent_prompt = "You are a career data analyst. You have access to a SQL database of job applications.

    Your available tool is 'execute_sql'. Use it to query the database to find patterns or specific statistics.

    Schema:
    - applications: id, company, company_score, llm_score, source, resume_version, job_title, job_description, applicants, cover_letter, response_delay, initial_response, interview_invite, code_challenge, first_interview, tech_interview, declined_referred, score, reasons, job_type, extra_stats
    - conversations: id, application_id, title, model_id
    - conversation_messages: id, conversation_id, role, content, created_at, parent_message_id, variant, branch_viewed_child_variant

    Workflow:
    1. Analyze the user's request.
    2. If data is needed, generate a tool call in this format:
       [TOOL_CALL: execute_sql: <SQL_QUERY>]
    3. Once you receive the tool result, provide a final synthesis.
    4. If you have enough info, provide the final answer.

    Be concise and data-driven. Your final output should be a summary of the findings.";

    // Append user background to the agent prompt (system prompt for insights).
    let user_bg = crate::db::load_user_background(&state).await;
    let system_content = if !user_bg.is_empty() {
        format!("{}\n\nUser Background:\n{}", agent_prompt, user_bg)
    } else {
        agent_prompt.to_string()
    };

    // Build initial messages: system prompt + user request.
    let mut messages: Vec<Message> = vec![
        Message {
            role: MessageRole::System,
            content: system_content,
        },
        Message {
            role: MessageRole::User,
            content: payload.prompt.clone(),
        },
    ];

    let mut current_reply = String::new();
    let mut iterations = 0;
    const MAX_ITERATIONS: usize = 5;

    // Resolve model_id: require frontend to always provide one.
    let model_id = payload
        .model_id
        .clone()
        .ok_or_else(|| crate::error::AppError::ValidationError("model_id is required for insight generation".to_string()))?;

    while iterations < MAX_ITERATIONS {
        // Call LLM with the full messages array.
        let reply_text = call_llm(
            &state.client,
            state.provider_type,
            &state.api_key,
            &state.api_url,
            &model_id,
            &messages,
        )
        .await?;

        if reply_text.contains("[TOOL_CALL: execute_sql:") {
            let query_str = reply_text.split("[TOOL_CALL: execute_sql:").nth(1)
                .and_then(|s| s.split(']').next())
                .unwrap_or_default();

            let query_trimmed = query_str.trim().to_string();
            if query_trimmed.is_empty() {
                break;
            }

            // --- Query Guard Validation ---
            if let Err(e) = crate::db::validate_query(&query_trimmed) {
                let error_msg = format!("Query Error: {}. Please ensure your query is a SELECT statement targeting allowed tables.", e);
                messages.push(Message {
                    role: MessageRole::Assistant,
                    content: reply_text.clone(),
                });
                messages.push(Message {
                    role: MessageRole::Tool,
                    content: format!("[TOOL_CALL: execute_sql: ERROR] {}", error_msg),
                });
                current_reply = format!("I'm sorry, I can't execute that query because: {}", error_msg);
                break;
            }
            // ------------------------------

            let results = sqlx::QueryBuilder::new(&query_trimmed)
                .build()
                .fetch_all(&state.db_ro)
                .await;

            let processed_results = match results {
                Ok(rows) => {
                    let mut res_vec = Vec::new();
                    for row in rows {
                        let mut map = serde_json::Map::new();
                        for column in row.columns() {
                            let name = column.name();
                            let value = match row.try_get::<i32, _>(name) {
                                Ok(v) => serde_json::json!(v),
                                Err(_) => match row.try_get::<String, _>(name) {
                                    Ok(v) => serde_json::json!(v),
                                    Err(_) => match row.try_get::<f64, _>(name) {
                                        Ok(v) => serde_json::json!(v),
                                        Err(_) => serde_json::Value::Null,
                                    },
                                },
                            };
                            map.insert(name.to_string(), value);
                        }
                        res_vec.push(serde_json::json!(map));
                    }
                    res_vec
                }
                Err(e) => {
                    messages.push(Message {
                        role: MessageRole::Assistant,
                        content: reply_text.clone(),
                    });
                    messages.push(Message {
                        role: MessageRole::Tool,
                        content: format!("Result: ERROR - {}", e),
                    });
                    Vec::new()
                }
            };

            // Store assistant's tool call as a message.
            messages.push(Message {
                role: MessageRole::Assistant,
                content: reply_text.clone(),
            });

            let results_json = serde_json::to_string(&processed_results).unwrap_or_else(|_| "[]".to_string());
            let tool_response = format!("The tool returned the following data: {}. Now provide the final synthesis for the user's original request: {}", results_json, payload.prompt);
            messages.push(Message {
                role: MessageRole::User,
                content: tool_response,
            });

            let next_reply = call_llm(
                &state.client,
                state.provider_type,
                &state.api_key,
                &state.api_url,
                &model_id,
                &messages,
            )
            .await?;

            current_reply = next_reply.clone();

            if !next_reply.contains("[TOOL_CALL:") {
                break;
            }

            iterations += 1;
        } else {
            current_reply = reply_text;
            break;
        }
    }

    Ok(Json(InsightResponse {
        insight: current_reply
    }))
}
