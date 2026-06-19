use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use sqlx::sqlite::SqlitePool;
use reqwest::Client;
use crate::db::AppState;
use crate::models::{InsightRequest, InsightResponse};
use sqlx::Row;
use sqlx::Column;

pub async fn generate_insight(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<InsightRequest>,
) -> Json<InsightResponse> {
    let system_prompt = "You are a career data analyst. You have access to a SQL database of job applications.

    Your available tool is 'execute_sql'. Use it to query the database to find patterns or specific statistics.

    Schema:
    - applications: id, company, company_score, llm_score, source, resume_version, job_title, job_description, applicants, cover_letter, response_delay, initial_response, interview_invite, code_challenge, first_interview, tech_interview, declined_refereed, score, reasons, extra_stats

    Workflow:
    1. Analyze the user's request.
    2. If data is needed, generate a tool call in this format:
       [TOOL_CALL: execute_sql: <SQL_QUERY>]
    3. Once you receive the tool result, provide a final synthesis.
    4. If you have enough info, provide the final answer.

    Be concise and data-driven. Your final output should be a summary of the findings.";

    let mut history: Vec<(String, String)> = vec![
        ("system".to_string(), system_prompt.to_string()),
        ("user".to_string(), payload.prompt.clone())
    ];

    let mut current_reply = String::new();
    let mut iterations = 0;
    const MAX_ITERATIONS: usize = 5;

    while iterations < MAX_ITERATIONS {
        let prompt_str = history.iter()
            .map(|(r, c)| format!("{}: {}", r, c))
            .collect::<Vec<_>>()
            .join("\n");

        let mut reply_text = call_anthropic(&state.client, &state.api_key, &state.default_base_url, &state.default_model, &prompt_str).await;

        if reply_text.contains("[TOOL_CALL: execute_sql:") {
            let query = reply_text.split("[TOOL_CALL: execute_sql:").nth(1)
                .and_then(|s| s.split(']').next())
                .unwrap_or_default();

            let query_trimmed = query.trim();
            if query_trimmed.is_empty() { break; }

            // --- Query Guard Validation ---
            if let Err(e) = crate::db::validate_query(query_trimmed) {
                let error_msg = format!("Query Error: {}. Please ensure your query is a SELECT statement targeting allowed tables.", e);
                history.push(("assistant".to_string(), format!("[TOOL_CALL: execute_sql: ERROR] {}", error_msg)));
                current_reply = format!("I'm sorry, I can't execute that query because: {}", error_msg);
                break;
            }
            // ------------------------------

            let results = sqlx::query(query_trimmed)
                .fetch_all(&state.db)
                .await
                .map(|rows| {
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
                })
                .unwrap_or_default();

            history.push(("assistant".to_string(), reply_text.clone()));
            history.push(("tool".to_string(), format!("Result: {:?}", results)));

            let next_prompt = format!("The tool returned the following data: {:?}. Now provide the final synthesis for the user's original request: {}", results, payload.prompt);
            history.push(("user".to_string(), next_prompt.clone()));

            let next_reply = call_anthropic(&state.client, &state.api_key, &state.default_base_url, &state.default_model, &next_prompt).await;

            current_reply = next_reply.clone();

            if !next_reply.contains("[TOOL_CALL:") {
                break;
            }

            iterations += 1;
            if iterations >= MAX_ITERATIONS { break; }
        } else {
            current_reply = reply_text;
            break;
        }
    }

    Json(InsightResponse {
        insight: current_reply
    })
}

async fn call_anthropic(client: &Client, api_key: &str, base_url: &str, model_id: &str, message: &str) -> String {
    let url = format!("{}/v1/messages", base_url.trim_end_matches('/'));

    let body = serde_json::json!({
        "model": model_id,
        "max_tokens": 1024,
        "messages": [
            {
                "role": "user",
                "content": message
            }
        ],
        "temperature": 0.7
    });

    let res = client.post(url)
        .header("x-api-key", api_key)
        .header("anthropic-version", "2024-02-01")
        .json(&body)
        .send()
        .await;

    match res {
        Ok(resp) => {
            let json: serde_json::Value = resp.json().await.unwrap_or_default();
            json["content"][0]["text"].as_str().unwrap_or("No response from Claude").to_string()
        }
        Err(e) => e.to_string(),
    }
}
