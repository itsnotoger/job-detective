use axum::{extract::State, Json};
<<<<<<< HEAD
use crate::db::{call_anthropic, SharedState};
use crate::models::*;
use uuid::Uuid;
use chrono::NaiveDateTime;

#[derive(serde::Deserialize)]
pub struct InsightRequest {
    pub prompt: String,
}

#[derive(serde::Serialize)]
pub struct InsightResponse {
    pub insight: String,
}

pub async fn generate_insight(State(state): State<SharedState>, Json(payload): Json<InsightRequest>) -> Json<InsightResponse> {
=======
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use sqlx::sqlite::SqlitePool;
use reqwest::Client;
use crate::models::{AppState, InsightRequest, InsightResponse};

pub async fn generate_insight(State(state): State<Arc<AppState>>, Json(payload): Json<InsightRequest>) -> Json<InsightResponse> {
>>>>>>> temp-cleanup-merge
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

    let mut history = vec![
        ("system", system_prompt),
        ("user", &payload.prompt)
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
<<<<<<< HEAD
            if let Err(e) = validate_query(query_trimmed) {
=======
            if let Err(e) = crate::db::validate_query(query_trimmed) {
>>>>>>> temp-cleanup-merge
                let error_msg = format!("Query Error: {}. Please ensure your query is a SELECT statement targeting allowed tables.", e);
                history.push(("assistant", &format!("[TOOL_CALL: execute_sql: ERROR] {}", error_msg)));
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
                        if let Ok(json) = serde_json::to_value(&row) {
                            map.insert("data".to_string(), json);
                        }
                        res_vec.push(serde_json::json!(map));
                    }
                    res_vec
                })
                .unwrap_or_default();

            history.push(("assistant", &reply_text));
            history.push(("tool", &format!("Result: {}", results)));

            let next_prompt = format!("The tool returned the following data: {}. Now provide the final synthesis for the user's original request: {}", results, payload.prompt);
            history.push(("user", &next_prompt));

            let next_reply = call_anthropic(&state.client, &state.api_key, &state.default_base_url, &state.default_model, &next_prompt).await;
<<<<<<< HEAD
=======

>>>>>>> temp-cleanup-merge
            current_reply = next_reply;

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

<<<<<<< HEAD
pub fn validate_query(query: &str) -> Result<(), String> {
    let query_upper = query.to_uppercase();

    if query.contains(';') {
        return Err("Multiple statements are not allowed.".to_string());
    }

    let forbidden_keywords = ["DROP", "DELETE", "UPDATE", "TRUNCATE", "ALTER", "GRANT", "INSERT", "REPLACE"];
    for keyword in forbidden_keywords {
        if query_upper.contains(keyword) {
            return Err(format!("The command '{}' is not allowed for safety.", keyword));
        }
    }

    let allowed_tables = ["APPLICATIONS", "CONVERSATIONS"];
    let has_allowed_table = allowed_tables.iter().any(|table| {
        query_upper.contains(table) && (query_upper.contains("FROM") || query_upper.contains("JOIN"))
    });

    if !has_allowed_table {
        return Err("Query must target the 'applications' or 'conversations' tables.".to_string());
    }

    Ok(())
=======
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
>>>>>>> temp-cleanup-merge
}
