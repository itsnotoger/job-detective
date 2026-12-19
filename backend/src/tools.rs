use serde::Serialize;
use std::collections::HashSet;

use crate::content::ContentBlock;
use crate::db::AppState;
use crate::error::AppError;
use crate::handlers::apps::{
    apply_job_details_edit, apply_progress_update, create_application_row, escape_like, fetch_application, import_v2,
    link_conversation_application, query_applications,
};
use crate::llm::Message;
use crate::models::{ApplicationQuery, ApplicationQueryRow, JobDetailsEdit, OrderBy, ProgressUpdate};
use crate::staleness::scan_block_lists;
use sqlx::sqlite::SqliteConnection;

#[derive(Debug, Clone, Serialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
    pub continues: bool,
    pub records_calibration: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolBagSpec {
    pub name: String,
    pub description: String,
    /// True when the bag directory contains an extensionless `default-off` marker file:
    /// the bag's tools are off by default and the client must opt in explicitly.
    /// Exposed backward-additively via GET /tools.
    pub default_off: bool,
    pub tools: Vec<ToolSpec>,
}

#[derive(Debug, Serialize)]
pub struct ToolsResponse {
    pub bags: Vec<ToolBagSpec>,
}

pub const QUERY_RESULT_LIMIT: usize = 10;

pub const SQL_ROW_CAP: usize = 100;

pub fn load_tools(config_dir: &std::path::Path) -> Vec<ToolBagSpec> {
    let tools_dir = config_dir.join("tools");
    if !tools_dir.is_dir() {
        panic!(
            "tools directory not found at {} — the committed backend/.config/tools/ tree is missing; restore the repo files or create it",
            tools_dir.display()
        );
    }
    let mut bag_dirs: Vec<std::path::PathBuf> = std::fs::read_dir(&tools_dir)
        .unwrap_or_else(|e| panic!("failed to read tools directory {}: {e}", tools_dir.display()))
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    bag_dirs.sort();

    let mut seen_names: HashSet<String> = HashSet::new();
    let mut bags: Vec<ToolBagSpec> = Vec::new();
    for bag_dir in bag_dirs {
        let dir_name =
            bag_dir.file_name().expect("a tools subdirectory always has a file name").to_string_lossy().to_string();
        let display_name = capitalize_first(&dir_name);
        let description_path = bag_dir.join("description.txt");
        let description = std::fs::read_to_string(&description_path).unwrap_or_else(|e| {
            panic!(
                "bag {display_name} has no description.txt at {}: {e} — every bag directory needs one",
                description_path.display()
            )
        });
        let description = strip_trailing_newline(&description);

        let mut tool_files: Vec<std::path::PathBuf> = std::fs::read_dir(&bag_dir)
            .unwrap_or_else(|e| panic!("failed to read bag directory {}: {e}", bag_dir.display()))
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| path.is_file() && path.extension().map(|ext| ext == "json").unwrap_or(false))
            .collect();
        tool_files.sort();

        let mut tools: Vec<ToolSpec> = Vec::new();
        for tool_file in tool_files {
            let name =
                tool_file.file_stem().expect("a .json tool file always has a file stem").to_string_lossy().to_string();
            let raw = std::fs::read_to_string(&tool_file)
                .unwrap_or_else(|e| panic!("failed to read tool file {}: {e}", tool_file.display()));
            let parsed: serde_json::Value = serde_json::from_str(&raw)
                .unwrap_or_else(|e| panic!("tool file {} is not valid JSON: {e}", tool_file.display()));
            let description = parsed
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| panic!("tool file {} is missing a string `description`", tool_file.display()));
            let input_schema = parsed
                .get("input_schema")
                .unwrap_or_else(|| panic!("tool file {} is missing `input_schema`", tool_file.display()));
            if !input_schema.is_object() {
                panic!("tool file {} `input_schema` must be a JSON object", tool_file.display());
            }
            let continues = parsed.get("continues").and_then(|v| v.as_bool()).unwrap_or(false);
            let records_calibration = parsed.get("records_calibration").and_then(|v| v.as_bool()).unwrap_or(false);
            if !seen_names.insert(name.clone()) {
                panic!(
                    "duplicate tool name {name} (in bag {display_name}) — a tool name must appear in exactly one tool file"
                );
            }
            tools.push(ToolSpec {
                name,
                description: description.to_string(),
                input_schema: input_schema.clone(),
                continues,
                records_calibration,
            });
        }

        let default_off = bag_dir.join("default-off").exists();

        bags.push(ToolBagSpec { name: display_name, description, default_off, tools });
    }
    bags
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn strip_trailing_newline(s: &str) -> String {
    let without_newline = s.strip_suffix('\n').unwrap_or(s);
    without_newline.strip_suffix('\r').unwrap_or(without_newline).to_string()
}

pub fn all_specs(registry: &[ToolBagSpec]) -> Vec<ToolSpec> {
    registry.iter().flat_map(|bag| bag.tools.iter().cloned()).collect()
}

pub fn all_bags(registry: &[ToolBagSpec]) -> Vec<ToolBagSpec> {
    registry.to_vec()
}

fn format_query_result(fetched: &[ApplicationQueryRow], truncated: bool) -> Result<String, AppError> {
    let apps = &fetched[..fetched.len().min(QUERY_RESULT_LIMIT)];
    let markers = apps
        .iter()
        .map(|app| format!("@@jd-app {} read observed:{}", app.id, app.revision))
        .collect::<Vec<_>>()
        .join("\n");
    let apps_json = serde_json::to_string(apps)
        .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize applications: {e}")))?;
    let detail = format!("{{\"truncated\":{truncated},\"limit\":{},\"apps\":{apps_json}}}", QUERY_RESULT_LIMIT);
    if markers.is_empty() {
        return Ok(detail);
    }
    Ok(format!("{markers}\n{detail}"))
}

pub fn specs_for(registry: &[ToolBagSpec], names: &[String]) -> Result<Vec<ToolSpec>, AppError> {
    let all = all_specs(registry);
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

async fn check_write_guard(messages: &[Message], app_id: &str, live_revision: i64) -> Result<(), AppError> {
    let block_lists: Vec<&[ContentBlock]> = messages.iter().map(|m| m.content.as_slice()).collect();
    let observed = scan_block_lists(&block_lists).get(app_id).map(|rec| rec.observed).unwrap_or(0);
    if observed != live_revision {
        return Err(AppError::ValidationError(format!(
            "Application {app_id} changed since you last saw it (you observed revision {observed}, live is {live_revision}) — call get_application first."
        )));
    }
    Ok(())
}

pub async fn execute_tool(
    db: &mut SqliteConnection,
    state: &AppState,
    model_id: &str,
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
            let fields: crate::models::ApplicationInput = serde_json::from_value(input.clone())
                .map_err(|e| AppError::ValidationError(format!("{name}: invalid input: {e}")))?;
            const DOSSIER_FIELDS: [&str; 11] = [
                "verdict_score",
                "company_score",
                "boilerplate",
                "integrity",
                "energy_draw",
                "normalized_role",
                "seniority",
                "work_arrangement",
                "employment_type",
                "location",
                "job_description_text",
            ];
            let missing: Vec<&str> = DOSSIER_FIELDS
                .iter()
                .filter(|name| input.get(*name).is_none_or(serde_json::Value::is_null))
                .copied()
                .collect();
            if !missing.is_empty() {
                return Err(AppError::ValidationError(format!(
                    "{name}: missing required dossier field(s): {} - the LLM tool requires the full dossier per create_application.json; do not omit or fabricate them",
                    missing.join(", ")
                )));
            }
            let app_id = create_application_row(&mut *db, &fields).await?;
            link_conversation_application(&mut *db, conversation_id, &app_id).await?;
            let app = fetch_application(&mut *db, &app_id).await?;
            let marker = format!("@@jd-app {} write observed:{}", app.id, app.revision);
            let detail = serde_json::to_string(&app)
                .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize application: {e}")))?;
            Ok(format!("{marker}\n{detail}"))
        }
        "import_application" => import_v2::import_application_row(&mut *db, input, conversation_id).await,
        "defer_import_rows" => import_v2::defer_import_rows(&mut *db, conversation_id, input).await,
        "fetch" => import_v2::fetch(input, state, model_id).await,
        "discuss_import" => {
            let question = input
                .get("question")
                .and_then(|v| v.as_str())
                .ok_or_else(|| AppError::ValidationError("discuss_import requires a string `question`".to_string()))?
                .to_string();
            Ok(format!("continuation question posed: {question}"))
        }
        "update_progress" => {
            let update: ProgressUpdate = serde_json::from_value(input.clone())
                .map_err(|e| AppError::ValidationError(format!("update_progress: invalid input: {e}")))?;
            let row = fetch_application(&mut *db, &update.application_id).await?;
            check_write_guard(messages, &row.id, row.revision).await?;
            let clear_note = apply_progress_update(&mut *db, &row.id, &row, &update).await?;
            link_conversation_application(&mut *db, conversation_id, &row.id).await?;
            let app = fetch_application(&mut *db, &row.id).await?;
            let marker = format!("@@jd-app {} write observed:{}", app.id, app.revision);
            let detail = serde_json::to_string(&app)
                .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize application: {e}")))?;
            match clear_note {
                Some(note) => Ok(format!("{marker}\n{note}\n{detail}")),
                None => Ok(format!("{marker}\n{detail}")),
            }
        }
        "edit_job_details" => {
            let edit: JobDetailsEdit = serde_json::from_value(input.clone())
                .map_err(|e| AppError::ValidationError(format!("edit_job_details: invalid input: {e}")))?;
            let row = fetch_application(&mut *db, &edit.application_id).await?;
            check_write_guard(messages, &row.id, row.revision).await?;
            apply_job_details_edit(&mut *db, &row.id, &row, &edit).await?;
            link_conversation_application(&mut *db, conversation_id, &row.id).await?;
            let app = fetch_application(&mut *db, &row.id).await?;
            let marker = format!("@@jd-app {} write observed:{}", app.id, app.revision);
            let detail = serde_json::to_string(&app)
                .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize application: {e}")))?;
            Ok(format!("{marker}\n{detail}"))
        }
        "query_applications" => {
            const ACCEPTED_QUERY_KEYS: [&str; 3] = ["filters", "linked_only", "order_by"];
            if let serde_json::Value::Object(map) = input {
                let unknown: Vec<&str> =
                    map.keys().map(String::as_str).filter(|k| !ACCEPTED_QUERY_KEYS.contains(k)).collect();
                if !unknown.is_empty() {
                    return Err(AppError::ValidationError(format!(
                        "query_applications: unknown input key(s): {} — accepted top-level keys: {}",
                        unknown.join(", "),
                        ACCEPTED_QUERY_KEYS.join(", ")
                    )));
                }
            }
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
            let order_by: Option<OrderBy> = match input.get("order_by") {
                Some(v) if v.is_object() => serde_json::from_value(v.clone())
                    .map_err(|e| AppError::ValidationError(format!("query_applications: invalid `order_by`: {e}")))?,
                Some(_) => {
                    return Err(AppError::ValidationError(
                        "query_applications requires `order_by` to be an object with a stored-column `column` and optional `direction`, or absent".to_string(),
                    ))
                }
                None => None,
            };
            let fetched = query_applications(
                &mut *db,
                &query,
                linked_only.then_some(conversation_id),
                order_by.as_ref(),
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
            let rows = sqlx::QueryBuilder::new(query)
                .build()
                .fetch_all(&state.db_ro)
                .await
                .map_err(AppError::DatabaseError)?;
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
            .fetch_optional(&state.db_ro)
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
                    .fetch_all(&state.db_ro)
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
                    .fetch_all(&state.db_ro)
                    .await
                    .map_err(AppError::DatabaseError)?
                }
                (true, None) => {
                    sqlx::query_as!(
                        QuestionRow,
                        "SELECT id, question FROM calibration_questions ORDER BY created_at ASC, rowid ASC LIMIT ?",
                        n_plus_one
                    )
                    .fetch_all(&state.db_ro)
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
                    .fetch_all(&state.db_ro)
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
