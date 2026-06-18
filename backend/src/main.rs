use axum::{routing::get, post, Router, Json, extract::State, path::Path};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use tracing::info;
use sqlx::sqlite::SqlitePool;
use dotenvy::dotenv;
use std::env;
use reqwest::Client;
use std::time::Duration;
use uuid::Uuid;

mod error;
mod models;
mod db;

use crate::error::AppError;
use crate::models::*;
use crate::db::validate_query;

#[derive(Serialize)]
pub struct ChatResponse {
    pub reply: String,
}

#[derive(Serialize)]
pub struct InsightResponse {
    pub insight: String,
}

#[derive(Deserialize)]
pub struct QueryToolRequest {
    pub query: String,
}

#[derive(Serialize)]
pub struct QueryToolResponse {
    pub results: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
pub struct BranchRequest {
    pub branching_point_id: String,
}

pub struct AppState {
    pub db: SqlitePool,
    pub client: Client,
    pub api_key: String,
    pub default_model: String,
    pub default_base_url: String,
    pub fallback_models: Vec<String>,
}

#[tokio::main]
async fn main() {
    dotenv().ok();
    tracing_subscriber::fmt::init();

    let database_url = env::var("DATABASE_URL").expect("DATABASE_URL must be set in .env");
    let api_key = env::var("ANTHROPIC_API_KEY").expect("ANTHROPIC_API_KEY must be set in .env");
    let default_model = env::var("DEFAULT_MODEL").unwrap_or_else(|_| "claude-3-5-sonnet-20240620".to_string());
    let default_base_url = env::var("ANTHROPIC_BASE_URL").unwrap_or_else(|_| "https://api.anthropic.com".to_string());
    let fallback_models = env::var("AVAILABLE_MODELS")
        .unwrap_or_else(|_| "claude-3-5-sonnet-20240620,claude-3-opus-20240230,claude-3-haiku-20240307".to_string())
        .split(',')
        .map(|s| s.trim().to_string())
        .collect();

    let pool = SqlitePool::connect(&database_url)
        .await
        .expect("Failed to connect to SQLite database");

    sqlx::query(include_str!("../migrations/0001_initial_schema_sqlite.sql"))
        .execute(&pool)
        .await
        .expect("Failed to run migrations");

    sqlx::query(include_str!("../migrations/0002_add_model_config.sql"))
        .execute(&pool)
        .await
        .expect("Failed to run migrations");

    sqlx::query(include_str!("../migrations/0003_add_parent_id_to_conversations.sql"))
        .execute(&pool)
        .await
        .expect("Failed to run migrations");

    let state = std::sync::Arc::new(AppState {
        db: pool,
        client: Client::builder().timeout(Duration::from_secs(60)).build().unwrap(),
        api_key,
        default_model,
        default_base_url,
        fallback_models,
    });

    let app = Router::new()
        .route("/", get(health_check))
        .route("/", post(handle_chat))
        .route("/applications", post(create_application))
        .route("/analyze", post(generate_insight))
        .route("/query", post(execute_query))
        .route("/conversations/:id/branch", post(branch_conversation))
        .route("/conversations/:id/messages/:msg_id", put(update_message))
        .with_state(state);

    let addr = SocketAddr::from(([0, 0, 0, 0], 3000));
    info!("Backend server running on http://{}", addr);

    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    axum::serve(listener, app).await.unwrap();
}

async fn health_check(State(state): State<std::sync::Arc<AppState>>) -> &'static str {
    let _ = sqlx::query("SELECT 1").execute(&state.db).await;
    "OK"
}

async fn create_application(State(state): State<std::sync::Arc<AppState>>, Json(payload): Json<ApplicationInput>) -> Json<serde_json::Value> {
    let app_id = Uuid::new_v4().to_string();

    sqlx::query!(
        "INSERT INTO applications (id, company, company_score, llm_score, source, resume_version, job_title, job_description, applicants, cover_letter, response_delay, initial_response, interview_invite, code_challenge, first_interview, tech_interview, declined_refereed, score, reasons, extra_stats)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        app_id,
        payload.company,
        payload.company_score,
        payload.llm_score,
        payload.source,
        payload.resume_version,
        payload.job_title,
        payload.job_description,
        payload.applicants,
        payload.cover_letter,
        payload.response_delay,
        payload.initial_response,
        payload.interview_invite,
        payload.code_challenge,
        payload.first_interview,
        payload.tech_interview,
        payload.declined_refereed,
        payload.score,
        payload.reasons,
        payload.extra_stats.unwrap_or_default()
    )
    .execute(&state.db)
    .await
    .expect("Failed to insert application");

    Json(serde_json::json!({ "id": app_id }))
}

async fn handle_chat(
    State(state): State<std::sync::Arc<AppState>>,
    Json(payload): Json<ChatRequest>,
) -> AppResult<Json<ChatResponse>> {
    let (conversation_id, model_id, base_url) = if let Some(id) = payload.conversation_id {
        let conv: Conversation = sqlx::query_as!(
            "SELECT id, application_id, title, content, model_id, base_url FROM conversations WHERE id = ?",
            id
        )
        .fetch_one(&state.db)
        .await
        .map_err(AppError::DatabaseError)?;
        (conv.id, conv.model_id, conv.base_url)
    } else {
        let cid = Uuid::new_v4().to_string();
        let mid = payload.model_id.clone().unwrap_or_else(|| state.default_model.clone());
        let bul = payload.base_url.clone().unwrap_or_else(|| state.default_base_url.clone());

        sqlx::query!(
            "INSERT INTO conversations (id, title, content, model_id, base_url) VALUES (?, ?, ?, ?, ?)",
            cid,
            "New Chat",
            &payload.message,
            &mid,
            &bul
        )
        .execute(&state.db)
        .await
        .map_err(AppError::DatabaseError)?;

        (cid, mid, bul)
    };

    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content) VALUES (?, ?, ?, ?)",
        Uuid::new_v4().to_string(),
        conversation_id,
        "user",
        &payload.message
    )
    .execute(&state.db)
    .await
    .map_err(AppError::DatabaseError)?;

    let reply = call_anthropic(&state.client, &state.api_key, &base_url, &model_id, &payload.message).await;

    sqlx::query!(
        "INSERT INTO conversation_messages (id, conversation_id, role, content) VALUES (?, ?, ?, ?)",
        Uuid::new_v4().to_string(),
        conversation_id,
        "assistant",
        &reply
    )
    .execute(&state.db)
    .await
    .map_err(AppError::DatabaseError)?;

    Ok(Json(ChatResponse {
        reply,
        conversation_id
    }))
}

async fn branch_conversation(
    State(state): State<std::sync::Arc<AppState>>,
    Path(parent_id): Path<String>,
    Json(payload): Json<BranchRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let branching_point: ConversationMessage = sqlx::query_as!(
        "SELECT id, conversation_id, role, content, created_at FROM conversation_messages WHERE id = ?",
        payload.branching_point_id
    )
    .fetch_one(&state.db)
    .await
    .map_err(AppError::DatabaseError)?;

    let parent_conv: Conversation = sqlx::query_as!(
        "SELECT id, application_id, title, content, model_id, base_url FROM conversations WHERE id = ?",
        parent_id
    )
    .fetch_one(&state.db)
    .await
    .map_err(AppError::DatabaseError)?;

    let new_cid = Uuid::new_v4().to_string();
    let new_title = format!("Branch of {}", parent_conv.title);

    sqlx::query!(
        "INSERT INTO conversations (id, application_id, title, content, model_id, base_url, parent_id) VALUES (?, ?, ?, ?, ?, ?, ?)",
        new_cid,
        parent_conv.application_id,
        new_title,
        branching_point.content,
        parent_conv.model_id,
        parent_conv.base_url,
        parent_id
    )
    .execute(&state.db)
    .await
    .map_err(AppError::DatabaseError)?;

    let messages_to_copy = sqlx::query!(
        "SELECT id, conversation_id, role, content, created_at FROM conversation_messages
         WHERE conversation_id = ? AND created_at <= ?
         ORDER BY created_at ASC",
        parent_conv.id,
        branching_point.created_at
    )
    .fetch_all(&state.db)
    .await
    .map_err(AppError::DatabaseError)?;

    for msg in messages_to_copy {
        sqlx::query!(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, created_at) VALUES (?, ?, ?, ?, ?)",
            Uuid::new_v4().to_string(),
            new_cid,
            msg.role,
            msg.content,
            msg.created_at
        )
        .execute(&state.db)
        .await
        .map_err(AppError::DatabaseError)?;
    }

    Ok(Json(serde_json::json!({ "id": new_cid })))
}

async fn generate_insight(State(state): State<std::sync::Arc<AppState>>, Json(payload): Json<InsightRequest>) -> AppResult<Json<InsightResponse>> {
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
            if let Err(e) = validate_query(query_trimmed) {
                let error_msg = format!("Query Error: {}. Please ensure your query is a SELECT statement targeting allowed tables.", e);
                history.push(("assistant", &format!("[TOOL_CALL: execute_sql: ERROR] {}", error_msg)));
                current_reply = format!("I'm sorry, I can't execute that query because: {}", error_msg);
                return Ok(Json(InsightResponse { insight: current_reply }));
            }
            // ------------------------------

            let results = sqlx::query(query_trimmed)
                .fetch_all(&state.db)
                .await
                .map_err(AppError::DatabaseError)?
                .into_iter()
                .map(|row| {
                    let mut map = serde_json::Map::new();
                    if let Ok(json) = serde_json::to_value(&row) {
                        map.insert("data".to_string(), json);
                    }
                    serde_json::json!(map)
                })
                .collect::<Vec<_>>();

            history.push(("assistant", &reply_text));
            history.push(("tool", &format!("Result: {}", results)));

            let next_prompt = format!("The tool returned the following data: {}. Now provide the final synthesis for the user's original request: {}", results, payload.prompt);
            history.push(("user", &next_prompt));

            let next_reply = call_anthropic(&state.client, &state.api_key, &state.default_base_url, &state.default_model, &next_prompt).await;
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

    Ok(Json(InsightResponse {
        insight: current_reply
    }))
}

pub async fn call_anthropic(client: &Client, api_key: &str, base_url: &str, model_id: &str, message: &str) -> String {
    let url = if base_url.contains("anthropic.com") {
        format!("{}/v1/messages", base_url.trim_end_matches('/'))
    } else {
        format!("{}/v1/messages", base_url.trim_end_matches('/'))
    };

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

pub async fn execute_query(State(state): State<std::sync::Arc<AppState>>, Json(payload): Json<QueryToolRequest>) -> AppResult<Json<QueryToolResponse>> {
    validate_query(&payload.query)?;

    let results = sqlx::query(&payload.query)
        .fetch_all(&state.db)
        .await
        .map_err(AppError::DatabaseError)?
        .into_iter()
        .map(|row| {
            let mut map = serde_json::Map::new();
            if let Ok(json) = serde_json::to_value(&row) {
                map.insert("data".to_string(), json);
            }
            serde_json::json!(map)
        })
        .collect::<Vec<_>>();

    Ok(Json(QueryToolResponse { results }))
}
