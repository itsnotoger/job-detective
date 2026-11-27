use serde::Serialize;

use crate::content::ContentBlock;
use crate::error::AppError;
use crate::handlers::apps::{
    apply_application_update, assert_application_exists, create_application_row, escape_like, fetch_application,
    fetch_application_revision, link_conversation_application, query_applications,
};
use crate::llm::Message;
use crate::models::{Application, ApplicationQuery};
use crate::staleness::scan_block_lists;
use sqlx::sqlite::{SqliteConnection, SqlitePool};

#[derive(Debug, Clone, Serialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
    /// Continuation designation: when `true`, a run may legally END on this tool's
    /// pending `tool_use`; `continue` answers it as the `tool_result`. The gate
    /// resolves this flag against the registry, not the current request's offered
    /// set — a pending continuation is minted by an EARLIER request (handlers/chat.rs `describe_generation_gate_leaf`).
    pub continues: bool,
    pub records_calibration: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolBagSpec {
    pub name: String,
    pub description: String,
    pub tools: Vec<ToolSpec>,
}

#[derive(Debug, Serialize)]
pub struct ToolsResponse {
    pub bags: Vec<ToolBagSpec>,
}

/// The `query_applications` model-bound result cap: at most this many matching
/// records are returned — `22 fields/row × 10` keeps the model-bound payload small for the local model.
pub const QUERY_RESULT_LIMIT: usize = 10;

/// The `query_sql` model-bound row cap: at most this many rows of a raw-SQL
/// result are returned to the model. 10 (`QUERY_RESULT_LIMIT`) is sized for
/// filtered record lists; the 1000-row `ROW_CAP` is a human-display cap (the
/// `/query` Data explorer). 100 bounds a model-bound SQL result while still
/// covering aggregate-shaped answers.
pub const SQL_ROW_CAP: usize = 100;

fn field_props(numbers_nullable: bool) -> serde_json::Value {
    let number_type: serde_json::Value =
        if numbers_nullable { serde_json::json!(["integer", "null"]) } else { serde_json::json!("integer") };
    serde_json::json!({
        "company": { "type": "string" },
        "company_score": { "type": number_type },
        "llm_score": { "type": number_type },
        "source": { "type": "string" },
        "resume_version": { "type": "string" },
        "job_title": { "type": "string" },
        "job_description": { "type": "string" },
        "applicants": { "type": number_type },
        "cover_letter": { "type": "string" },
        "response_delay": { "type": number_type },
        "initial_response": { "type": "string" },
        "interview_invite": { "type": "boolean" },
        "code_challenge": { "type": "boolean" },
        "first_interview": { "type": "boolean" },
        "tech_interview": { "type": "boolean" },
        "declined_referred": { "type": "boolean" },
        "score": { "type": number_type },
        "reasons": { "type": "string" },
        "job_type": { "type": "string" },
        "extra_stats": { "type": "string" }
    })
}

pub fn all_specs() -> Vec<ToolSpec> {
    vec![ToolSpec {
        name: "get_application".to_string(),
        description: "Fetches the full record of a single application by id: company, role, every score, the pipeline stage, and extra stats. Call this to reason about the current state of one application.".to_string(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "id": { "type": "string", "description": "The application id (UUID) to fetch." },
                "take_ownership": {
                    "type": "boolean",
                    "description": "When true, also links this application to this conversation."
                }
            },
            "required": ["id"]
        }),
        continues: false,
        records_calibration: false,
    }, ToolSpec {
        name: "update_application".to_string(),
        description: "Partially updates an existing application. Only the fields present in `fields` are changed: an absent field is untouched, a value sets the column, and an explicit null on a numeric field clears the column to NULL (on the other fields, null behaves like absent). Any real change — including a clear — bumps the application's revision, a no-op does not. Returns the updated record. Updating an application also links it to this conversation.".to_string(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "id": { "type": "string", "description": "The application id (UUID) to update." },
                "fields": {
                    "type": "object",
                    "description": "The fields to set; only listed fields are changed.",
                    "properties": field_props(true)
                }
            },
            "required": ["id", "fields"]
        }),
        continues: false,
        records_calibration: false,
    }, ToolSpec {
        name: "create_application".to_string(),
        description: "Creates a new application record from the given fields, links it to this conversation, and returns the created record. Linking is a user convenience: it lets the user find, from an application, the conversations about it (a conversation's links are listed by query_applications with linked_only). Linking is non-authoritative — it does not track the application or deliver updates; the application's revision and your own observations govern. Links can also be removed by the user from the UI at any time; a missing link is not an error.".to_string(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "fields": {
                    "type": "object",
                    "description": "The application fields to create.",
                    "properties": field_props(false),
                    "required": ["company"]
                }
            },
            "required": ["fields"]
        }),
        continues: false,
        records_calibration: false,
    }, ToolSpec {
        name: "query_applications".to_string(),
        description: "Searches applications by structured property filters (NOT raw SQL): case-insensitive substring matches on company / job_title / job_type / source, a score range, an apply_date range, and exact matches on the pipeline-stage booleans. Returns up to 10 matching records in id order (the result is flagged truncated if more match) and stamps each returned one as read at its current revision — narrow your filters to page in. At least one filter is required unless linked_only is true.".to_string(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "linked_only": {
                    "type": "boolean",
                    "description": "When true, limit results to the applications this conversation is linked to. Filters are optional in this mode."
                },
                "filters": {
                    "type": "object",
                    "description": "The property filters; every field is optional, at least one is required unless linked_only is true.",
                    "properties": {
                        "company": { "type": "string", "description": "Case-insensitive substring match on company." },
                        "job_title": { "type": "string", "description": "Case-insensitive substring match on job_title." },
                        "job_type": { "type": "string", "description": "Case-insensitive substring match on job_type." },
                        "source": { "type": "string", "description": "Case-insensitive substring match on source." },
                        "score_min": { "type": "integer", "description": "Inclusive lower bound on score (score >= value)." },
                        "score_max": { "type": "integer", "description": "Inclusive upper bound on score (score <= value)." },
                        "apply_date_from": { "type": "string", "description": "Inclusive lower bound on apply_date (YYYY-MM-DD, optionally with HH:MM:SS, UTC)." },
                        "apply_date_to": { "type": "string", "description": "Inclusive upper bound on apply_date (YYYY-MM-DD, optionally with HH:MM:SS, UTC)." },
                        "interview_invite": { "type": "boolean", "description": "Exact match on interview_invite." },
                        "code_challenge": { "type": "boolean", "description": "Exact match on code_challenge." },
                        "first_interview": { "type": "boolean", "description": "Exact match on first_interview." },
                        "tech_interview": { "type": "boolean", "description": "Exact match on tech_interview." },
                        "declined_referred": { "type": "boolean", "description": "Exact match on declined_referred." }
                    }
                }
            }
        }),
        continues: false,
        records_calibration: false,
    }, ToolSpec {
        name: "query_sql".to_string(),
        description: "Runs a read-only SQL SELECT against the Job Detective database (the applications, calibration_questions, content_blocks, conversations, conversation_messages, conversation_applications, and user_background tables) and returns the matching rows as a JSON array (capped at 100 rows, with a truncation marker when more match). Use it to mine insights — patterns and statistics — across your applications and conversations — e.g. counts, distributions, and recent activity. The content_blocks columns payload and meta are JSON-encoded TEXT; JSON1 is enabled, so json_extract, json_each, and ->> work on them directly. conversation_messages stores every variant as a separate row (branching and forking add rows; an edit rewrites a node's content in place) — the path the user currently views is derived by walking from the tree root and, wherever a node has multiple children, taking the child whose variant equals that node's branch_viewed_child_variant, so 'what the user saw' stats must filter to that derived path while 'everything ever generated' stats may aggregate all rows. Only SELECT statements are allowed; any write is rejected and the rejection message is returned for you to read.".to_string(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "A single read-only SQL SELECT statement (no trailing semicolons). Must target the applications, calibration_questions, content_blocks, conversations, conversation_messages, conversation_applications, or user_background tables." }
            },
            "required": ["query"]
        }),
        continues: false,
        records_calibration: false,
    }, ToolSpec {
        name: "ask_calibration".to_string(),
        description: "Asks the user a calibration question to learn about their preferences and priorities. Provide the `question` to pose and a `choices` list of option labels the user can pick from (you compose the labels). Optionally provide a `preamble` (the conversational lead-in shown in chat before the question) and a `tab_name` (the input tab's label when several questions are asked at once) — neither is saved to the questions library. The run pauses until the user answers; the tool result is the user's answer verbatim — either the label of the choice they picked, their free-form text, or the skip signal `[skipped]` if they chose to skip. A `[skipped]` result means the user declined to answer: proceed without that information. Use this to calibrate your advice to the user's stated preferences.".to_string(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "preamble": {
                    "type": "string",
                    "description": "An optional conversational lead-in shown in chat before the question (why you're asking, a transition). Kept out of `question` so the questions library stays clean; not saved to the library."
                },
                "question": { "type": "string", "description": "The calibration question to pose to the user." },
                "choices": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "The option labels the user can pick from (you compose these)."
                },
                "tab_name": {
                    "type": "string",
                    "description": "A label for the input tab; useful only when several questions are asked at once. Not saved to the questions library."
                }
            },
            "required": ["question", "choices"]
        }),
        continues: true,
        records_calibration: true,
    }, ToolSpec {
        name: "get_question".to_string(),
        description: "Fetches the recorded answer of a single calibration question by id: the current answer (latest state — any edit the user has made since it was asked is reflected) and its metadata (created_at, background_included, created_by — the provenance: 'user' for a manual record, the model id for a model-derived row, null when unknown). The question text is not repeated — you already have it from `query_questions` (id + question). Use the question id from the `(question_id: ...)` line stamped into the tool result of a recorded calibration answer. Call this to recall exactly what the user answered before reasoning about it.".to_string(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "id": { "type": "string", "description": "The calibration question id (UUID) to fetch." }
            },
            "required": ["id"]
        }),
        continues: false,
        records_calibration: false,
    }, ToolSpec {
        name: "query_questions".to_string(),
        description: "Run it parameterless to list the calibration questions the user has answered that are not included in the saved user background yet — that is its main purpose. Returns {\"truncated\": bool, \"limit\": 10, \"questions\": [{\"id\": string, \"question\": string}]}: at most 10 questions in insertion order, truncated: true when more matched. No answer is returned (call get_question with an id for the full record) and there is no staleness marker (the question text is static). A row is not-included (background_included = 0) when the LLM inclusion pass judged it so — the pass rewrites the flag wholesale on every validating save, judging each recorded answer against the saved background. A search query is an optional case-insensitive substring filter over the question text only (answers are not searched). search_deep: true is a secondary capability: it lifts the not-included restriction to the whole library, but questions already included are already reflected in the user background (visible in the system prompt), so a deep search probably duplicates what you already know.".to_string(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Optional case-insensitive substring to match against the question text (answers are not searched)."
                },
                "search_deep": {
                    "type": "boolean",
                    "description": "When true, include questions already included in the saved background. The default (false) is restricted to questions not included in the saved background. Defaults to false."
                }
            }
        }),
        continues: false,
        records_calibration: false,
    }]
}

const TOOL_BAGS: &[(&str, &str, Option<&[&str]>)] = &[
    (
        "Applications",
        "Work with the job applications you're tracking: look them up, create new ones, and record updates (stage, scores, notes).",
        Some(&[
            "get_application",
            "update_application",
            "create_application",
            "query_applications",
        ]),
    ),
    (
        "Insights",
        "Query your Job Detective database directly with read-only SQL to mine patterns and statistics across your applications and conversations.",
        Some(&["query_sql"]),
    ),
    (
        "Calibration",
        "Learn about the user's preferences and priorities through embedded in-chat Q&A — the recorded answers build the durable calibration library.",
        Some(&["ask_calibration", "get_question", "query_questions"]),
    ),
    (
        "Miscellaneous",
        "Uncategorized tools: demos and tools not yet in a named bag.",
        None,
    ),
];

/// Flattened bag order is deterministic — the frontend rebuilds the wire's `tools`
/// array from it, and its order is the prompt-cache key.
pub fn all_bags() -> Vec<ToolBagSpec> {
    let specs = all_specs();
    let assigned: Vec<&str> = TOOL_BAGS.iter().flat_map(|entry| entry.2).flatten().copied().collect();
    TOOL_BAGS
        .iter()
        .map(|(name, description, members)| {
            let tools: Vec<ToolSpec> = match members {
                Some(members) => members
                    .iter()
                    .map(|member| {
                        specs.iter().find(|s| s.name == *member).cloned().unwrap_or_else(|| {
                            panic!(
                                "bag registry: bag {name} lists unknown tool {member} (registry knows: {})",
                                specs.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")
                            )
                        })
                    })
                    .collect(),
                None => specs.iter().filter(|s| !assigned.contains(&s.name.as_str())).cloned().collect(),
            };
            ToolBagSpec { name: (*name).to_string(), description: (*description).to_string(), tools }
        })
        .collect()
}

fn format_query_result(fetched: &[Application], truncated: bool) -> Result<String, AppError> {
    let apps = &fetched[..fetched.len().min(QUERY_RESULT_LIMIT)];
    let markers = apps
        .iter()
        .map(|app| format!("@@jd-app {} read observed:{}", app.id, app.revision))
        .collect::<Vec<_>>()
        .join("\n");
    // json! round-trips through serde_json::Value (BTreeMap) → keys sort alphabetically; this pinning preserves the tool result's field order (deterministic model-facing output).
    let apps_json = serde_json::to_string(apps)
        .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize applications: {e}")))?;
    let detail = format!("{{\"truncated\":{truncated},\"limit\":{},\"apps\":{apps_json}}}", QUERY_RESULT_LIMIT);
    if markers.is_empty() {
        return Ok(detail);
    }
    Ok(format!("{markers}\n{detail}"))
}

pub fn specs_for(names: &[String]) -> Result<Vec<ToolSpec>, AppError> {
    let all = all_specs();
    let mut out = Vec::with_capacity(names.len());
    for name in names {
        let spec = all.iter().find(|s| &s.name == name).cloned().ok_or_else(|| {
            AppError::ValidationError(format!(
                "unknown tool in enabled set: {name} (registry knows: {})",
                all.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")
            ))
        })?;
        out.push(spec);
    }
    Ok(out)
}

#[derive(sqlx::FromRow, serde::Serialize)]
struct QuestionRow {
    id: String,
    question: String,
}

#[derive(sqlx::FromRow, serde::Serialize)]
struct QuestionAnswer {
    id: String,
    answer: String,
    created_at: String,
    background_included: bool,
    created_by: Option<String>,
}

pub async fn execute_tool(
    db: &mut SqliteConnection,
    db_ro: &SqlitePool,
    name: &str,
    input: &serde_json::Value,
    messages: &[Message],
    conversation_id: &str,
) -> Result<String, AppError> {
    match name {
        "get_application" => {
            let id = input
                .get("id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| AppError::ValidationError("get_application requires a string `id`".to_string()))?;
            let take_ownership = input.get("take_ownership").and_then(|v| v.as_bool()).unwrap_or(false);
            let app = fetch_application(&mut *db, id).await?;
            if take_ownership {
                link_conversation_application(&mut *db, conversation_id, &app.id).await?;
            }
            let category = if take_ownership { "write" } else { "read" };
            let marker = format!("@@jd-app {} {category} observed:{}", app.id, app.revision);
            let detail = serde_json::to_string(&app)
                .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize application: {e}")))?;
            Ok(format!("{marker}\n{detail}"))
        }
        "create_application" => {
            let fields_value = input.get("fields").filter(|v| v.is_object()).ok_or_else(|| {
                AppError::ValidationError("create_application requires an object `fields`".to_string())
            })?;
            let fields: crate::models::ApplicationInput = serde_json::from_value(fields_value.clone())
                .map_err(|e| AppError::ValidationError(format!("create_application: invalid `fields`: {e}")))?;
            let app_id = create_application_row(&mut *db, &fields).await?;
            link_conversation_application(&mut *db, conversation_id, &app_id).await?;
            let app = fetch_application(&mut *db, &app_id).await?;
            let marker = format!("@@jd-app {} write observed:{}", app.id, app.revision);
            let detail = serde_json::to_string(&app)
                .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize application: {e}")))?;
            Ok(format!("{marker}\n{detail}"))
        }
        "update_application" => {
            let id = input
                .get("id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| AppError::ValidationError("update_application requires a string `id`".to_string()))?;
            let fields_value =
                input.get("fields").cloned().unwrap_or(serde_json::Value::Object(serde_json::Map::new()));
            let fields: crate::models::ApplicationUpdate = serde_json::from_value(fields_value)
                .map_err(|e| AppError::ValidationError(format!("update_application: invalid `fields`: {e}")))?;
            if let Some(live) = fetch_application_revision(&mut *db, id).await? {
                let block_lists: Vec<&[ContentBlock]> = messages.iter().map(|m| m.content.as_slice()).collect();
                let observed = scan_block_lists(&block_lists).get(id).map(|rec| rec.observed).unwrap_or(0);
                if observed < live {
                    return Err(AppError::ValidationError(format!(
                        "Application {id} changed since you last saw it (you observed revision {observed}, live is {live}) — call get_application first."
                    )));
                }
            }
            assert_application_exists(&mut *db, id).await?;
            apply_application_update(&mut *db, id, &fields).await?;
            link_conversation_application(&mut *db, conversation_id, id).await?;
            let app = fetch_application(&mut *db, id).await?;
            let marker = format!("@@jd-app {} write observed:{}", app.id, app.revision);
            let detail = serde_json::to_string(&app)
                .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize application: {e}")))?;
            Ok(format!("{marker}\n{detail}"))
        }
        "query_applications" => {
            let linked_only = input.get("linked_only").and_then(|v| v.as_bool()).unwrap_or(false);
            let query: ApplicationQuery = match input.get("filters") {
                Some(v) if v.is_object() => serde_json::from_value(v.clone())
                    .map_err(|e| AppError::ValidationError(format!("query_applications: invalid `filters`: {e}")))?,
                Some(_) if !linked_only => {
                    return Err(AppError::ValidationError(
                        "query_applications requires an object `filters`".to_string(),
                    ))
                }
                _ => ApplicationQuery::default(),
            };
            if !linked_only && !query.has_any_filter() {
                return Err(AppError::ValidationError("query_applications requires at least one filter".to_string()));
            }
            let fetched = query_applications(
                &mut *db,
                &query,
                linked_only.then_some(conversation_id),
                Some((QUERY_RESULT_LIMIT + 1) as i64),
            )
            .await?;
            let truncated = fetched.len() > QUERY_RESULT_LIMIT;
            format_query_result(&fetched, truncated)
        }
        "query_sql" => {
            let query = input
                .get("query")
                .and_then(|v| v.as_str())
                .ok_or_else(|| AppError::ValidationError("query_sql requires a string `query`".to_string()))?
                .to_string();
            crate::db::validate_query(&query)?;
            let rows =
                sqlx::QueryBuilder::new(query).build().fetch_all(db_ro).await.map_err(AppError::DatabaseError)?;
            let total = rows.len();
            let values: Vec<serde_json::Value> =
                rows.iter().take(SQL_ROW_CAP).map(crate::db::row_to_json_value).collect();
            let mut result = serde_json::to_string(&values)
                .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize query_sql rows: {e}")))?;
            if total > SQL_ROW_CAP {
                result.push_str(&format!(" // [truncated: showing first {SQL_ROW_CAP} of {total} rows]"));
            }
            Ok(result)
        }
        "ask_calibration" => {
            let question = input
                .get("question")
                .and_then(|v| v.as_str())
                .ok_or_else(|| AppError::ValidationError("ask_calibration requires a string `question`".to_string()))?
                .to_string();
            Ok(format!("continuation question posed: {question}"))
        }
        "get_question" => {
            let id = input
                .get("id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| AppError::ValidationError("get_question requires a string `id`".to_string()))?;
            let answer = sqlx::query_as!(
                QuestionAnswer,
                "SELECT id, answer, created_at, background_included, created_by FROM calibration_questions WHERE id = ?",
                id
            )
            .fetch_optional(db_ro)
            .await
            .map_err(AppError::DatabaseError)?
            .ok_or_else(|| {
                AppError::ValidationError(format!("no calibration question with id {id} — it may have been deleted"))
            })?;
            let detail = serde_json::to_string(&answer)
                .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize calibration question answer: {e}")))?;
            Ok(detail)
        }
        "query_questions" => {
            let query = input.get("query").and_then(|v| v.as_str()).map(str::to_string);
            let search_deep = input.get("search_deep").and_then(|v| v.as_bool()).unwrap_or(false);
            let n_plus_one = (QUERY_RESULT_LIMIT + 1) as i64;
            let rows = match (search_deep, query.as_deref()) {
                (false, None) => {
                    sqlx::query_as!(
                        QuestionRow,
                        "SELECT id, question FROM calibration_questions WHERE background_included = 0 ORDER BY created_at ASC, rowid ASC LIMIT ?",
                        n_plus_one
                    )
                    .fetch_all(db_ro)
                    .await
                    .map_err(AppError::DatabaseError)?
                }
                (false, Some(q)) => {
                    let pattern = format!("%{}%", escape_like(q));
                    sqlx::query_as!(
                        QuestionRow,
                        r#"SELECT id, question FROM calibration_questions WHERE background_included = 0 AND question LIKE ? ESCAPE '\' ORDER BY created_at ASC, rowid ASC LIMIT ?"#,
                        pattern,
                        n_plus_one
                    )
                    .fetch_all(db_ro)
                    .await
                    .map_err(AppError::DatabaseError)?
                }
                (true, None) => {
                    sqlx::query_as!(
                        QuestionRow,
                        "SELECT id, question FROM calibration_questions ORDER BY created_at ASC, rowid ASC LIMIT ?",
                        n_plus_one
                    )
                    .fetch_all(db_ro)
                    .await
                    .map_err(AppError::DatabaseError)?
                }
                (true, Some(q)) => {
                    let pattern = format!("%{}%", escape_like(q));
                    sqlx::query_as!(
                        QuestionRow,
                        r#"SELECT id, question FROM calibration_questions WHERE question LIKE ? ESCAPE '\' ORDER BY created_at ASC, rowid ASC LIMIT ?"#,
                        pattern,
                        n_plus_one
                    )
                    .fetch_all(db_ro)
                    .await
                    .map_err(AppError::DatabaseError)?
                }
            };
            let truncated = rows.len() > QUERY_RESULT_LIMIT;
            let rows: Vec<QuestionRow> = rows.into_iter().take(QUERY_RESULT_LIMIT).collect();
            let questions_json = serde_json::to_string(&rows)
                .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize query_questions rows: {e}")))?;
            Ok(format!("{{\"truncated\":{truncated},\"limit\":{QUERY_RESULT_LIMIT},\"questions\":{questions_json}}}",))
        }
        other => Err(AppError::InternalError(anyhow::anyhow!("unknown tool requested by model: {other}"))),
    }
}

#[cfg(test)]
mod tests;
