use super::coalesce::coalesce_import_input;
use super::{fetch_application, link_conversation_application, tool_writes::today};
use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::models::ImportApplicationInput;
use sqlx::sqlite::{SqliteConnection, SqliteTransaction};
use sqlx::Connection;

pub async fn import_application_row(
    db: &mut SqliteConnection,
    input: &serde_json::Value,
    conversation_id: &str,
) -> AppResult<String> {
    let coalesced = coalesce_import_input(input);
    if !coalesced.rejections.is_empty() {
        return Err(AppError::ValidationError(format!(
            "import_application: input rejected ({} problem(s)):\n{}",
            coalesced.rejections.len(),
            coalesced.rejections.join("\n")
        )));
    }
    let fields: ImportApplicationInput = serde_json::from_value(coalesced.row)
        .map_err(|e| AppError::ValidationError(format!("import_application: invalid input: {e}")))?;

    let app_id = uuid::Uuid::new_v4().to_string();
    let now_stamp = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let today_stamp = today();
    let created_at = fields.created_at.as_deref().unwrap_or(&now_stamp);
    let date_last_activity = fields.date_last_activity.as_deref().unwrap_or(&today_stamp);
    let activity_log = format!("[{today_stamp}] imported");

    sqlx::query!(
        r#"
        INSERT INTO applications (
            id, company_name, company_size, applicants, industry, job_title,
            normalized_role, seniority, work_arrangement, location,
            commute_minutes, employment_type, compensation_listed, job_description_text,
            job_posting_url, date_posted, date_applied, date_first_response,
            date_last_activity, created_at, discovery_source, application_method,
            referral_contact, resume_version, cover_letter_type, work_sample_sent,
            prep_time_minutes, action_state, next_action, nudge_count,
            date_last_nudge, stage_screen, stage_interview_1, stage_interview_2,
            stage_interview_3, stage_trial, trial_effort_minutes, revision, outcome,
            rejection_reason_enum, rejection_wording, vibe_user_to_company_score,
            vibe_company_to_user_score, interview_key_takeaway, offer_details,
            activity_log, verdict_score, company_score, boilerplate, integrity,
            energy_draw
        )
        VALUES (
            ?, ?, ?, ?, ?, ?,
            ?, ?, ?, ?, ?, ?,
            ?, ?, ?, ?, ?, ?,
            ?, ?, ?, ?, ?, ?,
            ?, ?, ?, ?, ?, ?,
            ?, ?, ?, ?, ?, ?,
            ?, ?, ?, ?, ?, ?,
            ?, ?, ?, ?, ?, ?,
            ?, ?, ?
        )
        "#,
        app_id,
        fields.company_name.as_deref(),
        fields.company_size.as_deref(),
        fields.applicants,
        fields.industry.as_deref(),
        fields.job_title.as_deref(),
        fields.normalized_role.as_deref(),
        fields.seniority.as_deref(),
        fields.work_arrangement.as_deref(),
        fields.location.as_deref(),
        fields.commute_minutes,
        fields.employment_type.as_deref(),
        fields.compensation_listed.as_deref(),
        fields.job_description_text.as_deref(),
        fields.job_posting_url.as_deref(),
        fields.date_posted.as_deref(),
        fields.date_applied.as_deref(),
        fields.date_first_response.as_deref(),
        date_last_activity,
        created_at,
        fields.discovery_source.as_deref(),
        fields.application_method.as_deref(),
        fields.referral_contact.as_deref(),
        fields.resume_version.as_deref(),
        fields.cover_letter_type.as_deref(),
        fields.work_sample_sent.as_deref(),
        fields.prep_time_minutes,
        fields.action_state.as_deref(),
        fields.next_action.as_deref(),
        fields.nudge_count.unwrap_or(0),
        fields.date_last_nudge.as_deref(),
        fields.stage_screen.as_deref(),
        fields.stage_interview_1.as_deref(),
        fields.stage_interview_2.as_deref(),
        fields.stage_interview_3.as_deref(),
        fields.stage_trial.as_deref(),
        fields.trial_minutes_spent,
        1_i64,
        fields.outcome.as_deref(),
        fields.rejection_reason_enum.as_deref(),
        fields.rejection_wording.as_deref(),
        fields.vibe_user_to_company_score,
        fields.vibe_company_to_user_score,
        fields.interview_key_takeaway.as_deref(),
        fields.offer_details.as_deref(),
        activity_log,
        fields.verdict_score,
        fields.company_score,
        fields.boilerplate.as_deref(),
        fields.integrity.as_deref(),
        fields.energy_draw.as_deref(),
    )
    .execute(&mut *db)
    .await
    .map_err(AppError::DatabaseError)?;

    link_conversation_application(&mut *db, conversation_id, &app_id).await?;
    let app = fetch_application(&mut *db, &app_id).await?;

    let mut parts = vec![format!("@@jd-app {} write observed:{}", app.id, app.revision)];
    parts.extend(coalesced.events.iter().map(|event| event.r1_line()));
    parts.push(
        serde_json::to_string(&app)
            .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize application: {e}")))?,
    );
    Ok(parts.join("\n"))
}

pub async fn defer_import_rows(
    db: &mut SqliteConnection,
    conversation_id: &str,
    input: &serde_json::Value,
) -> AppResult<String> {
    let mut tx = db.begin().await.map_err(AppError::DatabaseError)?;
    let result = dispatch_defer(&mut tx, conversation_id, input).await;
    match result {
        Ok(out) => {
            tx.commit().await.map_err(AppError::DatabaseError)?;
            Ok(out)
        }
        Err(e) => Err(e),
    }
}

async fn dispatch_defer(
    tx: &mut SqliteTransaction<'_>,
    conversation_id: &str,
    input: &serde_json::Value,
) -> AppResult<String> {
    const ACCEPTED_KEYS: [&str; 3] = ["action", "reason", "payload"];
    let mut problems: Vec<String> = Vec::new();

    let action = match input.get("action") {
        None => {
            problems.push("`action` is required and must be \"defer\" or \"pop\"".to_string());
            None
        }
        Some(serde_json::Value::String(s)) => match s.as_str() {
            "defer" | "pop" => Some(s.clone()),
            other => {
                problems.push(format!("`action` must be \"defer\" or \"pop\", got \"{other}\""));
                None
            }
        },
        Some(other) => {
            problems.push(format!("`action` must be a string, got {}", type_name_of(other)));
            None
        }
    };

    if let serde_json::Value::Object(map) = input {
        let unknown: Vec<&str> = map.keys().map(String::as_str).filter(|k| !ACCEPTED_KEYS.contains(k)).collect();
        if !unknown.is_empty() {
            problems.push(format!(
                "unknown input key(s): {} - accepted top-level keys: {}",
                unknown.join(", "),
                ACCEPTED_KEYS.join(", ")
            ));
        }
    } else {
        problems.push(format!("defer_import_rows input must be a JSON object, got {}", type_name_of(input)));
    }

    let Some(action) = action else {
        return Err(rejected(problems));
    };
    if action == "pop" {
        for key in ["reason", "payload"] {
            if input.get(key).is_some_and(|v| !v.is_null()) {
                problems.push(format!("`{key}` is defer-only; pop consumes held rows and takes no `{key}`"));
            }
        }
        if !problems.is_empty() {
            return Err(rejected(problems));
        }
        return pop_deferred_rows(tx, conversation_id).await;
    }

    let reason = match input.get("reason") {
        None => {
            problems.push("`reason` is required for defer and must state why the row is uncertain".to_string());
            None
        }
        Some(serde_json::Value::String(s)) if s.trim().is_empty() => {
            problems.push("`reason` is required for defer and must not be blank".to_string());
            None
        }
        Some(serde_json::Value::String(s)) => Some(s.clone()),
        Some(other) => {
            problems.push(format!("`reason` must be a string, got {}", type_name_of(other)));
            None
        }
    };

    // payload shape: {row: <wire object>, source_row: string, uncertainties: [string]}
    problems.extend(validate_defer_payload(input.get("payload")));
    if !problems.is_empty() {
        return Err(rejected(problems));
    }

    let reason = reason.expect("reason validated above");
    let payload = input.get("payload").expect("payload validated above");
    let id = uuid::Uuid::new_v4().to_string();
    let created_at = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
    // Generic bounds are not coercion sites, so bind the deref-coerced
    // connection once and use it for every statement on this transaction.
    let conn: &mut SqliteConnection = &mut *tx;
    sqlx::query!(
        "INSERT INTO import_deferred_rows (id, conversation_id, created_at, reason, payload) VALUES (?, ?, ?, ?, ?)",
        id,
        conversation_id,
        created_at,
        reason,
        payload.to_string()
    )
    .execute(&mut *conn)
    .await
    .map_err(AppError::DatabaseError)?;

    let held: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM import_deferred_rows WHERE conversation_id = ?", conversation_id)
            .fetch_one(&mut *conn)
            .await
            .map_err(AppError::DatabaseError)?;

    serde_json::to_string(&serde_json::json!({
        "action": "defer",
        "id": id,
        "reason": reason,
        "held": held,
    }))
    .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize defer result: {e}")))
}

fn validate_defer_payload(payload: Option<&serde_json::Value>) -> Vec<String> {
    const ACCEPTED_KEYS: [&str; 3] = ["row", "source_row", "uncertainties"];
    let mut problems = Vec::new();
    let Some(payload) = payload else {
        problems.push("`payload` is required for defer".to_string());
        return problems;
    };
    let Some(map) = payload.as_object() else {
        problems.push(format!("`payload` must be an object, got {}", type_name_of(payload)));
        return problems;
    };
    let unknown: Vec<&str> = map.keys().map(String::as_str).filter(|k| !ACCEPTED_KEYS.contains(k)).collect();
    if !unknown.is_empty() {
        problems.push(format!(
            "payload has unknown key(s): {} - accepted payload keys: {}",
            unknown.join(", "),
            ACCEPTED_KEYS.join(", ")
        ));
    }
    match map.get("row") {
        None => {
            problems.push("payload `row` is required and must be an object holding the raw wire fields".to_string())
        }
        Some(serde_json::Value::Object(_)) => {}
        Some(other) => problems.push(format!("payload `row` must be an object, got {}", type_name_of(other))),
    }
    match map.get("source_row") {
        None => problems.push("payload `source_row` is required and must be a non-blank string".to_string()),
        Some(serde_json::Value::String(s)) if s.trim().is_empty() => {
            problems.push("payload `source_row` is required and must not be blank".to_string())
        }
        Some(serde_json::Value::String(_)) => {}
        Some(other) => problems.push(format!("payload `source_row` must be a string, got {}", type_name_of(other))),
    }
    match map.get("uncertainties") {
        None => problems.push("payload `uncertainties` is required and must be an array of strings".to_string()),
        Some(serde_json::Value::Array(items)) => {
            for (i, item) in items.iter().enumerate() {
                if !item.is_string() {
                    problems.push(format!("payload `uncertainties[{i}]` must be a string, got {}", type_name_of(item)));
                }
            }
        }
        Some(other) => problems.push(format!("payload `uncertainties` must be an array, got {}", type_name_of(other))),
    }
    problems
}

async fn pop_deferred_rows(tx: &mut SqliteTransaction<'_>, conversation_id: &str) -> AppResult<String> {
    #[derive(sqlx::FromRow)]
    struct HeldRow {
        id: String,
        created_at: String,
        reason: String,
        payload: String,
    }
    let conn: &mut SqliteConnection = &mut *tx;
    let held = sqlx::query_as!(
        HeldRow,
        "SELECT id, CAST(created_at AS TEXT) AS created_at, reason, payload FROM import_deferred_rows WHERE conversation_id = ? ORDER BY created_at, id",
        conversation_id
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(AppError::DatabaseError)?;

    for row in &held {
        sqlx::query!("DELETE FROM import_deferred_rows WHERE id = ?", row.id)
            .execute(&mut *conn)
            .await
            .map_err(AppError::DatabaseError)?;
    }

    let mut rows = Vec::with_capacity(held.len());
    for row in &held {
        let payload: serde_json::Value = serde_json::from_str(&row.payload).map_err(|e| {
            AppError::InternalError(anyhow::anyhow!("held row {} carries unparseable payload: {e}", row.id))
        })?;
        rows.push(serde_json::json!({
            "id": row.id,
            "created_at": row.created_at,
            "reason": row.reason,
            "payload": payload,
        }));
    }
    serde_json::to_string(&serde_json::json!({
        "action": "pop",
        "popped": rows.len(),
        "rows": rows,
    }))
    .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize pop result: {e}")))
}

fn type_name_of(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "boolean",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Array(_) => "array",
        serde_json::Value::Object(_) => "object",
    }
}

fn rejected(problems: Vec<String>) -> AppError {
    AppError::ValidationError(format!(
        "defer_import_rows: input rejected ({} problem(s)):\n{}",
        problems.len(),
        problems.join("\n")
    ))
}

const WALL_MARKERS: [&str; 7] = [
    "grecaptcha",
    "chk_captcha",
    "cf_chl_",
    "challenge-platform",
    "challenges.cloudflare.com",
    "cf-turnstile",
    "too many requests",
];

pub fn wall_markers_in(body: &str) -> Vec<&'static str> {
    let lower = body.to_lowercase();
    WALL_MARKERS.iter().copied().filter(|marker| lower.contains(marker)).collect()
}

pub async fn fetch(input: &serde_json::Value, state: &AppState, model_id: &str) -> AppResult<String> {
    let url = input
        .get("url")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::ValidationError("fetch requires a string `url`".to_string()))?;
    let purpose = input
        .get("purpose")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::ValidationError("fetch requires a string `purpose`".to_string()))?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| AppError::InternalError(anyhow::anyhow!("fetch: build HTTP client: {e}")))?;
    let response =
        client.get(url).send().await.map_err(|e| AppError::BadGateway(format!("fetch: GET {url} failed: {e}")))?;
    let status = response.status().as_u16();
    let body = response
        .text()
        .await
        .map_err(|e| AppError::BadGateway(format!("fetch: GET {url} answered HTTP {status}, body read failed: {e}")))?;

    let markers = wall_markers_in(&body);
    if !markers.is_empty() {
        return Err(AppError::BadGateway(format!("fetch: CAPTCHA or anti-bot wall (markers: {})", markers.join(", "))));
    }
    if !(200..300).contains(&status) {
        return Err(AppError::BadGateway(format!("fetch: HTTP {status} (body: {})", body_excerpt(&body))));
    }

    let values = std::collections::HashMap::from([("purpose".to_string(), purpose.to_string())]);
    let system_content = crate::llm::template::resolve(&state.fetch_prompt, &values)
        .map_err(|e| AppError::InternalError(anyhow::anyhow!("fetch-prompt.txt: {e}")))?;
    let messages = vec![
        crate::llm::Message {
            role: crate::llm::MessageRole::System,
            content: vec![crate::content::ContentBlock::Text { text: system_content }],
            source_id: None,
        },
        crate::llm::Message {
            role: crate::llm::MessageRole::User,
            content: vec![crate::content::ContentBlock::Text { text: body }],
            source_id: None,
        },
    ];
    let turn = crate::llm::call_llm(
        &state.client,
        crate::llm::LlmCallParams {
            provider_type: state.provider_type,
            api_key: &state.api_key,
            base_url: &state.api_url,
            chat_path: state.chat_path(),
            model: model_id,
            messages: &messages,
            tools: &[],
            generate_reasoning: false,
            max_completion_tokens: state.max_completion_tokens,
            thinking_budget_tokens: state.thinking_budget_tokens,
            cache_ttl: crate::llm::CacheTtl::Off,
            branch_points: &[],
            started_relay: None,
        },
    )
    .await?;
    let text = strip_outer_code_fence(&turn.text());
    if declares_extractor_wall(&text) {
        return Err(extractor_wall_error(&text));
    }
    Ok(text)
}

pub fn strip_outer_code_fence(text: &str) -> String {
    let mut lines = text.split('\n');
    let first = lines.next().unwrap_or_default();
    if !first.starts_with("```") {
        return text.to_string();
    }
    let rest: Vec<&str> = lines.collect();
    let Some(close) = rest.iter().rposition(|line| !line.trim().is_empty()) else {
        return text.to_string();
    };
    if rest[close].trim_end() != "```" {
        return text.to_string();
    }
    rest[..close].join("\n")
}

pub fn declares_extractor_wall(text: &str) -> bool {
    match text.find("\"wall_detected\"") {
        None => false,
        Some(idx) => text[..idx].trim_end().ends_with('{'),
    }
}

pub fn extractor_wall_error(output: &str) -> AppError {
    AppError::BadGateway(format!("fetch: extractor-reported wall (output: {})", body_excerpt(output)))
}

fn body_excerpt(body: &str) -> String {
    let excerpt: String = body.chars().take(500).collect();
    if body.chars().count() > 500 {
        format!("{excerpt}…")
    } else {
        excerpt
    }
}
