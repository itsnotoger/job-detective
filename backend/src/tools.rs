use serde::Serialize;
use std::collections::HashSet;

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

/// Loads the tool registry from `config_dir/tools/` at startup, following the
/// prompt-file convention: every file the code looks for must be present and
/// well-formed, or startup PANICS (no fallback, no silent empty registry, no
/// partial load).
///
/// Layout: each tool bag is a subdirectory of `tools/`; the bag's name is the
/// directory name (first letter capitalized) and its description is the
/// directory's `description.txt` (the trailing newline is a file terminator,
/// not part of the description). Each tool is one `.json` file in its bag
/// directory, named for the tool (`query_sql.json` ↔ `query_sql`), holding
/// `{description, input_schema}` plus optional `continues` / `records_calibration`
/// (absent ⇒ `false`).
///
/// Bag order = bag directories sorted by name; tool order = tool files sorted
/// by name. The flattened order IS the wire's `tools` order (the prompt-cache
/// key), so this is a deliberate one-time alphabetical reorder of the wire.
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
            // Optional behavioral flags: absent ⇒ false (omit-when-false in the file).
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

        bags.push(ToolBagSpec { name: display_name, description, tools });
    }
    bags
}

/// `applications` → `Applications`: capitalize a bag directory name's first letter.
fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// Strips a single trailing file-terminator newline (and an optional CRLF `\r`)
/// from a bag description: the description is the file's text, not its terminator.
fn strip_trailing_newline(s: &str) -> String {
    let without_newline = s.strip_suffix('\n').unwrap_or(s);
    without_newline.strip_suffix('\r').unwrap_or(without_newline).to_string()
}

/// Flattens the loaded registry into one spec list in bag order. The flattened
/// order IS the wire's `tools` order (the prompt-cache key).
pub fn all_specs(registry: &[ToolBagSpec]) -> Vec<ToolSpec> {
    registry.iter().flat_map(|bag| bag.tools.iter().cloned()).collect()
}

/// The loaded registry, as the `/tools` response's bag list (in loaded order).
pub fn all_bags(registry: &[ToolBagSpec]) -> Vec<ToolBagSpec> {
    registry.to_vec()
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
