use crate::db::{validate_query, AppState};
use crate::error::AppResult;
use crate::models::{
    Application, ApplicationInput, ApplicationListItem, ApplicationQuery, ApplicationQueryRow, ApplicationUpdate,
    OrderBy, OrderDirection, QueryToolRequest, QueryToolResponse,
};
use axum::{extract::Path, extract::State, Json};
use sqlx::Executor;
use std::sync::Arc;

pub mod coalesce;
pub mod import;

mod messages;
pub use messages::{delete_message, delete_run, update_message};

mod tool_writes;
use tool_writes::{append_log_line, today};
pub use tool_writes::{apply_job_details_edit, apply_progress_update};

pub async fn create_application(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<ApplicationInput>,
) -> AppResult<Json<serde_json::Value>> {
    let app_id = create_application_row(&state.db, &payload).await?;
    Ok(Json(serde_json::json!({ "id": app_id })))
}

// Dedup is enforced on the LLM tool paths only; the manual HTTP POST form is deliberately not deduped: that is the user's own keyboard, and duplicate rows there are a deliberate act.
pub async fn reject_duplicate_identity<'e, E: Executor<'e, Database = sqlx::Sqlite>>(
    db: E,
    tool: &str,
    company_name: Option<&str>,
    job_title: Option<&str>,
) -> AppResult<()> {
    let (Some(company), Some(title)) = (company_name, job_title) else {
        return Ok(());
    };
    if company.is_empty() || title.is_empty() {
        return Ok(());
    }
    let existing: Option<String> = sqlx::query_scalar!(
        "SELECT id FROM applications WHERE company_name = ? AND job_title = ? LIMIT 1",
        company,
        title
    )
    .fetch_optional(db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;
    if let Some(id) = existing {
        return Err(crate::error::AppError::ValidationError(format!(
            "{tool}: an application with company_name {company:?} and job_title {title:?} already exists (id {id}) - identity must differ from every tracked application, or update the existing one"
        )));
    }
    Ok(())
}

pub async fn create_application_row<'e, E: Executor<'e, Database = sqlx::Sqlite>>(
    db: E,
    fields: &ApplicationInput,
) -> AppResult<String> {
    let app_id = uuid::Uuid::new_v4().to_string();

    let created_at = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let date_last_activity = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let next_action = if fields.action_state == "their_turn" { None } else { fields.next_action.clone() };

    sqlx::query!(
        r#"
        INSERT INTO applications (
            id, company_name, job_title, action_state, outcome,
            verdict_score, company_score, boilerplate, integrity, energy_draw,
            normalized_role, seniority, work_arrangement, employment_type, location,
            job_description_text, discovery_source, industry, company_size, applicants,
            commute_minutes, compensation_listed, job_posting_url, date_posted, date_applied,
            next_action, nudge_count, created_at, revision, date_last_activity
        )
        VALUES (
            ?, -- id
            ?, -- company_name
            ?, -- job_title
            ?, -- action_state
            ?, -- outcome
            ?, -- verdict_score
            ?, -- company_score
            ?, -- boilerplate
            ?, -- integrity
            ?, -- energy_draw
            ?, -- normalized_role
            ?, -- seniority
            ?, -- work_arrangement
            ?, -- employment_type
            ?, -- location
            ?, -- job_description_text
            ?, -- discovery_source
            ?, -- industry
            ?, -- company_size
            ?, -- applicants
            ?, -- commute_minutes
            ?, -- compensation_listed
            ?, -- job_posting_url
            ?, -- date_posted
            ?, -- date_applied
            ?, -- next_action
            ?, -- nudge_count
            ?, -- created_at
            ?, -- revision
            ?   -- date_last_activity
        )
        "#,
        app_id,
        fields.company_name,
        fields.job_title,
        fields.action_state,
        fields.outcome,
        fields.verdict_score,
        fields.company_score,
        fields.boilerplate,
        fields.integrity,
        fields.energy_draw,
        fields.normalized_role,
        fields.seniority,
        fields.work_arrangement,
        fields.employment_type,
        fields.location,
        fields.job_description_text,
        fields.discovery_source,
        fields.industry,
        fields.company_size,
        fields.applicants,
        fields.commute_minutes,
        fields.compensation_listed,
        fields.job_posting_url,
        fields.date_posted,
        fields.date_applied,
        next_action,
        0i64,
        created_at,
        1i64,
        date_last_activity
    )
    .execute(db)
    .await?;

    Ok(app_id)
}

pub async fn link_conversation_application<'e, E: Executor<'e, Database = sqlx::Sqlite>>(
    db: E,
    conversation_id: &str,
    application_id: &str,
) -> AppResult<()> {
    sqlx::query!(
        "INSERT OR IGNORE INTO conversation_applications (conversation_id, application_id) VALUES (?, ?)",
        conversation_id,
        application_id
    )
    .execute(db)
    .await?;
    Ok(())
}

pub async fn list_applications(State(state): State<Arc<AppState>>) -> AppResult<Json<Vec<ApplicationListItem>>> {
    let rows = sqlx::query_as!(
        ApplicationListItem,
        r#"SELECT id, company_name, company_size, applicants, industry, job_title,
                  normalized_role, seniority, work_arrangement, location, commute_minutes,
                  employment_type, compensation_listed, job_description_text, job_posting_url,
                  date_posted, date_applied, date_first_response, date_last_activity, created_at,
                  discovery_source, application_method, referral_contact, resume_version,
                  cover_letter_type, work_sample_sent, prep_time_minutes, action_state, next_action,
                  nudge_count, date_last_nudge, stage_screen, stage_interview_1, stage_interview_2,
                  stage_interview_3, stage_trial, trial_effort_minutes, revision, outcome,
                  rejection_reason_enum, rejection_wording, vibe_user_to_company_score,
                  vibe_company_to_user_score, interview_key_takeaway, offer_details, activity_log,
                  verdict_score, company_score, boilerplate, integrity, energy_draw
           FROM applications ORDER BY created_at ASC"#
    )
    .fetch_all(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    Ok(Json(rows))
}

pub async fn fetch_application<'e, E: Executor<'e, Database = sqlx::Sqlite>>(
    db: E,
    id: &str,
) -> AppResult<Application> {
    let row = sqlx::query_as!(
        Application,
        r#"SELECT id, company_name, company_size, applicants, industry, job_title,
                  normalized_role, seniority, work_arrangement, location, commute_minutes,
                  employment_type, compensation_listed, job_description_text, job_posting_url,
                  date_posted, date_applied, date_first_response, date_last_activity, created_at,
                  discovery_source, application_method, referral_contact, resume_version,
                  cover_letter_type, work_sample_sent, prep_time_minutes, action_state, next_action,
                  nudge_count, date_last_nudge, stage_screen, stage_interview_1, stage_interview_2,
                  stage_interview_3, stage_trial, trial_effort_minutes, revision, outcome,
                  rejection_reason_enum, rejection_wording, vibe_user_to_company_score,
                  vibe_company_to_user_score, interview_key_takeaway, offer_details, activity_log,
                  verdict_score, company_score, boilerplate, integrity, energy_draw
           FROM applications WHERE id = ?"#,
        id
    )
    .fetch_optional(db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    row.ok_or_else(|| crate::error::AppError::NotFound(format!("application {id} not found")))
}

pub async fn get_application(
    State(state): State<Arc<AppState>>,
    Path(app_id): Path<String>,
) -> AppResult<Json<Application>> {
    let row = fetch_application(&state.db, &app_id).await?;
    Ok(Json(row))
}

pub async fn update_application(
    State(state): State<Arc<AppState>>,
    Path(app_id): Path<String>,
    Json(payload): Json<ApplicationUpdate>,
) -> AppResult<Json<serde_json::Value>> {
    let mut tx = state.db.begin().await.map_err(crate::error::AppError::DatabaseError)?;

    let live = sqlx::query!("SELECT revision, activity_log FROM applications WHERE id = ?", app_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?
        .ok_or_else(|| crate::error::AppError::NotFound(format!("application {app_id} not found")))?;
    if payload.observed_revision != live.revision {
        return Err(crate::error::AppError::ValidationError(format!(
            "Application {app_id} changed since you last saw it (you observed revision {}, live is {}) — reload the application before editing.",
            payload.observed_revision, live.revision
        )));
    }
    let fields_updated = apply_application_update(&mut *tx, &app_id, &payload, live.activity_log.as_deref()).await?;
    tx.commit().await.map_err(crate::error::AppError::DatabaseError)?;

    Ok(Json(serde_json::json!({
        "status": "updated",
        "application_id": app_id,
        "fields_updated": fields_updated,
    })))
}

pub async fn apply_application_update<'e, E: Executor<'e, Database = sqlx::Sqlite>>(
    db: E,
    app_id: &str,
    fields: &ApplicationUpdate,
    existing_activity_log: Option<&str>,
) -> AppResult<usize> {
    for (col, val) in [
        ("stage_screen", fields.stage_screen.as_ref()),
        ("stage_interview_1", fields.stage_interview_1.as_ref()),
        ("stage_interview_2", fields.stage_interview_2.as_ref()),
        ("stage_interview_3", fields.stage_interview_3.as_ref()),
        ("stage_trial", fields.stage_trial.as_ref()),
    ] {
        if let Some(Some(v)) = val {
            if !crate::models::STAGE_LABELS.contains(&v.as_str()) {
                return Err(crate::error::AppError::ValidationError(format!(
                    "stage column `{col}`: `{v}` is not a valid stage label — valid labels: {}",
                    crate::models::STAGE_LABELS.join(", ")
                )));
            }
        }
    }

    let mut qb = sqlx::QueryBuilder::<sqlx::Sqlite>::new("UPDATE applications SET ");
    let mut fields_updated = 0usize;

    macro_rules! push_tristate {
        ($qb:expr, $col:expr, $val:expr) => {
            if let Some(inner) = $val.clone() {
                if fields_updated > 0 {
                    $qb.push(", ");
                }
                $qb.push($col);
                $qb.push(" = ");
                $qb.push_bind(inner);
                fields_updated += 1;
            }
        };
    }

    push_tristate!(qb, "company_name", &fields.company_name);
    push_tristate!(qb, "company_score", &fields.company_score);
    push_tristate!(qb, "verdict_score", &fields.verdict_score);
    push_tristate!(qb, "discovery_source", &fields.discovery_source);
    push_tristate!(qb, "resume_version", &fields.resume_version);
    push_tristate!(qb, "job_title", &fields.job_title);
    push_tristate!(qb, "job_description_text", &fields.job_description_text);
    push_tristate!(qb, "applicants", &fields.applicants);
    push_tristate!(qb, "cover_letter_type", &fields.cover_letter_type);
    push_tristate!(qb, "date_applied", &fields.date_applied);
    push_tristate!(qb, "normalized_role", &fields.normalized_role);
    push_tristate!(qb, "industry", &fields.industry);
    push_tristate!(qb, "company_size", &fields.company_size);
    push_tristate!(qb, "seniority", &fields.seniority);
    push_tristate!(qb, "work_arrangement", &fields.work_arrangement);
    push_tristate!(qb, "location", &fields.location);
    push_tristate!(qb, "commute_minutes", &fields.commute_minutes);
    push_tristate!(qb, "employment_type", &fields.employment_type);
    push_tristate!(qb, "compensation_listed", &fields.compensation_listed);
    push_tristate!(qb, "job_posting_url", &fields.job_posting_url);
    push_tristate!(qb, "date_posted", &fields.date_posted);
    push_tristate!(qb, "date_first_response", &fields.date_first_response);
    push_tristate!(qb, "date_last_activity", &fields.date_last_activity);
    push_tristate!(qb, "created_at", &fields.created_at);
    push_tristate!(qb, "nudge_count", &fields.nudge_count);
    push_tristate!(qb, "date_last_nudge", &fields.date_last_nudge);
    push_tristate!(qb, "application_method", &fields.application_method);
    push_tristate!(qb, "referral_contact", &fields.referral_contact);
    push_tristate!(qb, "work_sample_sent", &fields.work_sample_sent);
    push_tristate!(qb, "prep_time_minutes", &fields.prep_time_minutes);
    push_tristate!(qb, "action_state", &fields.action_state);
    push_tristate!(qb, "next_action", &fields.next_action);
    push_tristate!(qb, "stage_screen", &fields.stage_screen);
    push_tristate!(qb, "stage_interview_1", &fields.stage_interview_1);
    push_tristate!(qb, "stage_interview_2", &fields.stage_interview_2);
    push_tristate!(qb, "stage_interview_3", &fields.stage_interview_3);
    push_tristate!(qb, "stage_trial", &fields.stage_trial);
    push_tristate!(qb, "trial_effort_minutes", &fields.trial_effort_minutes);
    push_tristate!(qb, "outcome", &fields.outcome);
    push_tristate!(qb, "rejection_reason_enum", &fields.rejection_reason_enum);
    push_tristate!(qb, "rejection_wording", &fields.rejection_wording);
    push_tristate!(qb, "interview_key_takeaway", &fields.interview_key_takeaway);
    push_tristate!(qb, "offer_details", &fields.offer_details);
    push_tristate!(qb, "vibe_user_to_company_score", &fields.vibe_user_to_company_score);
    push_tristate!(qb, "vibe_company_to_user_score", &fields.vibe_company_to_user_score);
    push_tristate!(qb, "boilerplate", &fields.boilerplate);
    push_tristate!(qb, "integrity", &fields.integrity);
    push_tristate!(qb, "energy_draw", &fields.energy_draw);

    if let Some(note) = fields.activity_note.as_deref().map(str::trim) {
        if note.is_empty() {
            return Err(crate::error::AppError::ValidationError(
                "activity_note must be non-empty when supplied — a blank line leaves no meaningful trail".to_string(),
            ));
        }
        if fields_updated > 0 {
            qb.push(", ");
        }
        qb.push("activity_log = ");
        qb.push_bind(append_log_line(existing_activity_log, &format!("[{}] {}", today(), note)));
        fields_updated += 1;
    }

    if fields_updated == 0 {
        return Ok(0);
    }

    qb.push(", revision = revision + 1");

    qb.push(" WHERE id = ");
    qb.push_bind(app_id);

    qb.build().execute(db).await.map_err(crate::error::AppError::DatabaseError)?;

    Ok(fields_updated)
}

pub fn escape_like(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[allow(unused_assignments)]
pub async fn query_applications<'e, E: Executor<'e, Database = sqlx::Sqlite>>(
    db: E,
    query: &ApplicationQuery,
    linked_conversation_id: Option<&str>,
    order_by: Option<&OrderBy>,
    limit: Option<i64>,
) -> AppResult<Vec<ApplicationQueryRow>> {
    query.validate().map_err(crate::error::AppError::ValidationError)?;
    if let Some(order_by) = order_by {
        order_by.validate().map_err(crate::error::AppError::ValidationError)?;
    }

    let mut qb = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
        "SELECT id, company_name, job_title, action_state, outcome, next_action, \
                 verdict_score, company_score, stage_screen, stage_interview_1, stage_interview_2, \
                 stage_interview_3, stage_trial, date_posted, date_applied, date_first_response, \
                 date_last_activity, revision \
           FROM applications",
    );

    let mut pushed = 0usize;
    macro_rules! push_cond {
        ($pre:expr, $post:expr, $val:expr) => {
            if pushed > 0 {
                qb.push(" AND ");
            } else {
                qb.push(" WHERE ");
            }
            qb.push($pre);
            qb.push_bind($val);
            qb.push($post);
            pushed += 1;
        };
    }

    macro_rules! push_like_or {
        ($col:expr, $vals:expr) => {{
            if pushed > 0 {
                qb.push(" AND ");
            } else {
                qb.push(" WHERE ");
            }
            qb.push("(");
            for (i, v) in $vals.iter().enumerate() {
                if i > 0 {
                    qb.push(" OR ");
                }
                qb.push($col);
                qb.push(" LIKE ");
                qb.push_bind(format!("%{}%", escape_like(v)));
                qb.push(" ESCAPE '\\'");
            }
            qb.push(")");
            pushed += 1;
        }};
    }

    macro_rules! push_eq_or {
        ($col:expr, $vals:expr) => {{
            if pushed > 0 {
                qb.push(" AND ");
            } else {
                qb.push(" WHERE ");
            }
            qb.push("(");
            for (i, v) in $vals.iter().enumerate() {
                if i > 0 {
                    qb.push(" OR ");
                }
                qb.push($col);
                qb.push(" = ");
                qb.push_bind(v);
            }
            qb.push(")");
            pushed += 1;
        }};
    }

    if let Some(cid) = linked_conversation_id {
        push_cond!("id IN (SELECT application_id FROM conversation_applications WHERE conversation_id = ", ")", cid);
    }

    if let Some(v) = &query.company_name {
        push_like_or!("company_name", v.values());
    }
    if let Some(v) = &query.job_title {
        push_like_or!("job_title", v.values());
    }
    if let Some(v) = &query.employment_type {
        push_like_or!("employment_type", v.values());
    }
    if let Some(v) = &query.discovery_source {
        push_like_or!("discovery_source", v.values());
    }
    if let Some(v) = query.score_min {
        push_cond!("verdict_score >= ", "", v);
    }
    if let Some(v) = query.score_max {
        push_cond!("verdict_score <= ", "", v);
    }
    if let Some(v) = &query.date_applied_from {
        push_cond!("date_applied >= ", "", v);
    }
    if let Some(v) = &query.date_applied_to {
        push_cond!("date_applied <= ", "", v);
    }
    if let Some(v) = &query.stage_screen {
        push_eq_or!("stage_screen", v.values());
    }
    if let Some(v) = &query.stage_interview_1 {
        push_eq_or!("stage_interview_1", v.values());
    }
    if let Some(v) = &query.stage_interview_2 {
        push_eq_or!("stage_interview_2", v.values());
    }
    if let Some(v) = &query.stage_interview_3 {
        push_eq_or!("stage_interview_3", v.values());
    }
    if let Some(v) = &query.stage_trial {
        push_eq_or!("stage_trial", v.values());
    }
    if let Some(v) = &query.outcome {
        push_eq_or!("outcome", v.values());
    }
    if let Some(v) = &query.action_state {
        push_eq_or!("action_state", v.values());
    }
    if let Some(days) = query.date_last_activity_older_than_days {
        push_cond!("date_last_activity < date('now', '-' || ", " || ' days')", days);
    }

    if let Some(order_by) = order_by {
        qb.push(" ORDER BY ");
        qb.push(order_by.column.as_str());
        match order_by.direction {
            OrderDirection::Asc => {
                qb.push(" ASC");
            }
            OrderDirection::Desc => {
                qb.push(" DESC");
            }
        }
    } else {
        qb.push(" ORDER BY id");
    }

    if let Some(limit) = limit {
        qb.push(" LIMIT ");
        qb.push_bind(limit);
    }

    let rows = qb
        .build_query_as::<ApplicationQueryRow>()
        .fetch_all(db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    Ok(rows)
}

pub async fn delete_application(
    State(state): State<Arc<AppState>>,
    Path(app_id): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    let mut tx = state.db.begin().await.map_err(crate::error::AppError::DatabaseError)?;

    let exists = sqlx::query!("SELECT id FROM applications WHERE id = ?", app_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    if exists.is_none() {
        return Err(crate::error::AppError::NotFound(format!("application {app_id} not found")));
    }

    let link_count =
        sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_applications WHERE application_id = ?", app_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(crate::error::AppError::DatabaseError)?;

    sqlx::query!("DELETE FROM applications WHERE id = ?", app_id)
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    tx.commit().await.map_err(crate::error::AppError::DatabaseError)?;

    Ok(Json(serde_json::json!({
        "status": "deleted",
        "application_id": app_id,
        "links_removed": link_count,
    })))
}

pub async fn delete_all_applications(State(state): State<Arc<AppState>>) -> AppResult<Json<serde_json::Value>> {
    let mut tx = state.db.begin().await.map_err(crate::error::AppError::DatabaseError)?;

    let link_count = sqlx::query_scalar!("SELECT COUNT(*) FROM conversation_applications")
        .fetch_one(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    let result = sqlx::query!("DELETE FROM applications")
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    tx.commit().await.map_err(crate::error::AppError::DatabaseError)?;

    Ok(Json(serde_json::json!({
        "status": "deleted",
        "applications_deleted": result.rows_affected(),
        "links_removed": link_count,
    })))
}

pub async fn execute_query(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<QueryToolRequest>,
) -> AppResult<Json<QueryToolResponse>> {
    validate_query(&payload.query)?;

    let mut builder = sqlx::QueryBuilder::new(payload.query);
    let rows = builder.build().fetch_all(&state.db_ro).await.map_err(crate::error::AppError::DatabaseError)?;

    let results: Vec<serde_json::Value> = rows.into_iter().map(|row| crate::db::row_to_json_value(&row)).collect();

    const ROW_CAP: usize = 1000;
    let truncated = results.len() > ROW_CAP;
    let data: Vec<serde_json::Value> = if truncated { results.into_iter().take(ROW_CAP).collect() } else { results };

    Ok(Json(crate::models::QueryToolResponse { data, truncated }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_like_escapes_pattern_metacharacters() {
        assert_eq!(escape_like("acme"), "acme");
        assert_eq!(escape_like("100%"), "100\\%");
        assert_eq!(escape_like("a_b"), "a\\_b");
        assert_eq!(escape_like("back\\"), "back\\\\");
        assert_eq!(escape_like("%_\\mix"), "\\%\\_\\\\mix");
    }

    async fn note_test_pool() -> sqlx::SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("open in-memory sqlite pool");
        sqlx::query(
            "CREATE TABLE applications (id TEXT PRIMARY KEY, activity_log TEXT, revision INTEGER NOT NULL, job_title TEXT)",
        )
        .execute(&pool)
        .await
        .expect("create the applications fixture table");
        pool
    }

    async fn seed_app(pool: &sqlx::SqlitePool, id: &str, activity_log: Option<&str>, revision: i64) {
        sqlx::query("INSERT INTO applications (id, activity_log, revision) VALUES (?, ?, ?)")
            .bind(id)
            .bind(activity_log)
            .bind(revision)
            .execute(pool)
            .await
            .expect("seed the fixture row");
    }

    async fn fetch_activity_log(pool: &sqlx::SqlitePool, id: &str) -> Option<String> {
        sqlx::query_scalar("SELECT activity_log FROM applications WHERE id = ?")
            .bind(id)
            .fetch_one(pool)
            .await
            .expect("read back activity_log")
    }

    async fn fetch_revision(pool: &sqlx::SqlitePool, id: &str) -> i64 {
        sqlx::query_scalar("SELECT revision FROM applications WHERE id = ?")
            .bind(id)
            .fetch_one(pool)
            .await
            .expect("read back revision")
    }

    #[tokio::test]
    async fn activity_note_appends_a_server_dated_line_preserving_prior_lines() {
        let pool = note_test_pool().await;
        seed_app(&pool, "a1", Some("[2026-12-01] called recruiter"), 0).await;
        let payload: ApplicationUpdate =
            serde_json::from_str(r#"{"observed_revision": 0, "activity_note": "  spaced note  "}"#)
                .expect("deserialize the update payload");

        let fields_updated = {
            let mut tx = pool.begin().await.expect("begin the transaction");
            let n = apply_application_update(&mut *tx, "a1", &payload, Some("[2026-12-01] called recruiter"))
                .await
                .expect("the note-only save");
            tx.commit().await.expect("commit the note-only save");
            n
        };
        assert_eq!(fields_updated, 1, "a note-only save updates exactly one column (activity_log)");

        let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
        let stored = fetch_activity_log(&pool, "a1").await.expect("activity_log must be set");
        let lines: Vec<&str> = stored.split('\n').collect();
        assert_eq!(lines.len(), 2, "append-only: the prior line survives and exactly one line is added: {stored:?}");
        assert_eq!(lines[0], "[2026-12-01] called recruiter", "append-only: prior lines are preserved verbatim");
        assert_eq!(
            lines[1],
            format!("[{today}] spaced note"),
            "the appended line uses the LLM path's [YYYY-MM-DD] format and the trimmed note"
        );
        assert_eq!(fetch_revision(&pool, "a1").await, 1, "a note-only save bumps the revision exactly once");
    }

    #[tokio::test]
    async fn blank_activity_note_is_rejected_loudly_and_writes_nothing() {
        for blank in ["", "   ", "\t\n"] {
            let pool = note_test_pool().await;
            seed_app(&pool, "a1", Some("[2026-12-01] called recruiter"), 3).await;
            let payload: ApplicationUpdate = serde_json::from_value(serde_json::json!({
                "observed_revision": 3,
                "activity_note": blank,
            }))
            .expect("deserialize the update payload");

            let err = {
                let mut tx = pool.begin().await.expect("begin the transaction");
                apply_application_update(&mut *tx, "a1", &payload, Some("[2026-12-01] called recruiter")).await
            }
            .expect_err("a blank activity_note must be rejected");
            match &err {
                crate::error::AppError::ValidationError(msg) => {
                    assert!(msg.contains("activity_note"), "the rejection must name the offending field: {msg}");
                }
                other => panic!("expected ValidationError, got {other:?}"),
            }
            assert_eq!(fetch_revision(&pool, "a1").await, 3, "the rejected save must not bump the revision");
            assert_eq!(
                fetch_activity_log(&pool, "a1").await.as_deref(),
                Some("[2026-12-01] called recruiter"),
                "the rejected save must not touch the stored log"
            );
        }
    }

    #[tokio::test]
    async fn activity_note_with_a_tristate_field_bumps_the_revision_once() {
        let pool = note_test_pool().await;
        seed_app(&pool, "a1", None, 0).await;
        let payload: ApplicationUpdate = serde_json::from_str(
            r#"{"observed_revision": 0, "activity_note": "referred by a colleague", "job_title": "NewTitle"}"#,
        )
        .expect("deserialize the update payload");

        let fields_updated = {
            let mut tx = pool.begin().await.expect("begin the transaction");
            let n = apply_application_update(&mut *tx, "a1", &payload, None).await.expect("the save");
            tx.commit().await.expect("commit the save");
            n
        };
        assert_eq!(fields_updated, 2, "the note and the tristate field each count as one updated column");

        let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
        assert_eq!(
            fetch_activity_log(&pool, "a1").await.as_deref(),
            Some(format!("[{today}] referred by a colleague").as_str()),
            "a NULL stored log receives the bare dated line (no leading newline)"
        );
        assert_eq!(fetch_revision(&pool, "a1").await, 1, "the combined save bumps the revision exactly once");
        let title: Option<String> = sqlx::query_scalar("SELECT job_title FROM applications WHERE id = 'a1'")
            .fetch_one(&pool)
            .await
            .expect("read back job_title");
        assert_eq!(title.as_deref(), Some("NewTitle"), "the tristate field is still applied");
    }

    async fn manual_stamp_test_pool() -> sqlx::SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("open in-memory sqlite pool");
        sqlx::query(
            "CREATE TABLE applications (id TEXT PRIMARY KEY, revision INTEGER NOT NULL, created_at TEXT, nudge_count INTEGER CHECK (nudge_count >= 0), date_last_nudge TEXT)",
        )
        .execute(&pool)
        .await
        .expect("create the applications fixture table");
        sqlx::query("INSERT INTO applications (id, revision) VALUES ('a1', 1)")
            .execute(&pool)
            .await
            .expect("seed the fixture row");
        pool
    }

    #[tokio::test]
    async fn manual_put_persists_created_at_nudge_count_and_date_last_nudge() {
        let pool = manual_stamp_test_pool().await;
        let payload: ApplicationUpdate = serde_json::from_str(
            r#"{"observed_revision": 1, "created_at": "2026-01-15", "date_last_nudge": "2026-02-01", "nudge_count": 3}"#,
        )
        .expect("deserialize the update payload");

        let fields_updated = {
            let mut tx = pool.begin().await.expect("begin the transaction");
            let n = apply_application_update(&mut *tx, "a1", &payload, None).await.expect("the save");
            tx.commit().await.expect("commit the save");
            n
        };
        assert_eq!(fields_updated, 3, "the three client-sent stamp columns each count as one updated column");

        let created_at: Option<String> = sqlx::query_scalar("SELECT created_at FROM applications WHERE id = 'a1'")
            .fetch_one(&pool)
            .await
            .expect("read back created_at");
        assert_eq!(created_at.as_deref(), Some("2026-01-15"), "the manual PUT stores exactly what the client sent");
        let date_last_nudge: Option<String> =
            sqlx::query_scalar("SELECT date_last_nudge FROM applications WHERE id = 'a1'")
                .fetch_one(&pool)
                .await
                .expect("read back date_last_nudge");
        assert_eq!(
            date_last_nudge.as_deref(),
            Some("2026-02-01"),
            "the manual PUT stores exactly what the client sent"
        );
        let nudge_count: Option<i64> = sqlx::query_scalar("SELECT nudge_count FROM applications WHERE id = 'a1'")
            .fetch_one(&pool)
            .await
            .expect("read back nudge_count");
        assert_eq!(nudge_count, Some(3), "the manual PUT stores exactly what the client sent");
        assert_eq!(fetch_revision(&pool, "a1").await, 2, "the save bumps the revision exactly once");

        let clear: ApplicationUpdate = serde_json::from_str(r#"{"observed_revision": 2, "date_last_nudge": null}"#)
            .expect("deserialize the clear payload");
        let fields_updated = {
            let mut tx = pool.begin().await.expect("begin the transaction");
            let n = apply_application_update(&mut *tx, "a1", &clear, None).await.expect("the clear save");
            tx.commit().await.expect("commit the clear save");
            n
        };
        assert_eq!(fields_updated, 1, "the explicit null counts as one updated column");
        let date_last_nudge: Option<String> =
            sqlx::query_scalar("SELECT date_last_nudge FROM applications WHERE id = 'a1'")
                .fetch_one(&pool)
                .await
                .expect("read back date_last_nudge");
        assert_eq!(date_last_nudge, None, "an explicit null clears the column");
        let created_at: Option<String> = sqlx::query_scalar("SELECT created_at FROM applications WHERE id = 'a1'")
            .fetch_one(&pool)
            .await
            .expect("read back created_at");
        assert_eq!(created_at.as_deref(), Some("2026-01-15"), "an absent field keeps its stored value");
        assert_eq!(fetch_revision(&pool, "a1").await, 3, "the clear save bumps the revision exactly once");
    }
}
