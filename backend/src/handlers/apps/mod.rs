use crate::db::{validate_query, AppState};
use crate::error::AppResult;
use crate::models::{
    stage_label_to_value, Application, ApplicationInput, ApplicationListItem, ApplicationQuery, ApplicationQueryRow,
    ApplicationUpdate, OrderBy, OrderDirection, QueryToolRequest, QueryToolResponse,
};
use axum::{extract::Path, extract::State, Json};
use sqlx::Executor;
use std::sync::Arc;

mod messages;
pub use messages::{delete_message, delete_run, update_message};

mod tool_writes;
pub use tool_writes::{apply_job_details_edit, apply_progress_update};

pub async fn create_application(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<ApplicationInput>,
) -> AppResult<Json<serde_json::Value>> {
    let app_id = create_application_row(&state.db, &payload).await?;
    Ok(Json(serde_json::json!({ "id": app_id })))
}

pub async fn create_application_row<'e, E: Executor<'e, Database = sqlx::Sqlite>>(
    db: E,
    fields: &ApplicationInput,
) -> AppResult<String> {
    let app_id = uuid::Uuid::new_v4().to_string();

    let created_at = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let date_last_activity = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let next_action = if fields.action_state == "awaiting_reply" { None } else { fields.next_action.clone() };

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
           FROM applications ORDER BY created_at DESC"#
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
                  date_posted, date_applied, date_first_response, date_last_activity,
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
    assert_application_exists(&state.db, &app_id).await?;
    let fields_updated = apply_application_update(&state.db, &app_id, &payload).await?;
    Ok(Json(serde_json::json!({
        "status": "updated",
        "application_id": app_id,
        "fields_updated": fields_updated,
    })))
}

pub async fn assert_application_exists<'e, E: Executor<'e, Database = sqlx::Sqlite>>(
    db: E,
    app_id: &str,
) -> AppResult<()> {
    let exists = sqlx::query!("SELECT id FROM applications WHERE id = ?", app_id)
        .fetch_optional(db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    if exists.is_none() {
        return Err(crate::error::AppError::NotFound(format!("application {app_id} not found")));
    }
    Ok(())
}

pub async fn apply_application_update<'e, E: Executor<'e, Database = sqlx::Sqlite>>(
    db: E,
    app_id: &str,
    fields: &ApplicationUpdate,
) -> AppResult<usize> {
    let mut qb = sqlx::QueryBuilder::<sqlx::Sqlite>::new("UPDATE applications SET ");
    let mut fields_updated = 0usize;

    macro_rules! push_opt {
        ($qb:expr, $col:expr, $val:expr) => {
            if let Some(v) = $val.clone() {
                if fields_updated > 0 {
                    $qb.push(", ");
                }
                $qb.push($col);
                $qb.push(" = ");
                $qb.push_bind(v);
                fields_updated += 1;
            }
        };
    }

    macro_rules! push_tristate {
        ($qb:expr, $col:expr, $val:expr) => {
            if let Some(inner) = $val {
                if fields_updated > 0 {
                    $qb.push(", ");
                }
                $qb.push($col);
                $qb.push(" = ");
                $qb.push_bind(*inner);
                fields_updated += 1;
            }
        };
    }

    push_opt!(qb, "company_name", &fields.company_name);
    push_tristate!(qb, "company_score", &fields.company_score);
    push_tristate!(qb, "verdict_score", &fields.verdict_score);
    push_opt!(qb, "discovery_source", &fields.discovery_source);
    push_opt!(qb, "resume_version", &fields.resume_version);
    push_opt!(qb, "job_title", &fields.job_title);
    push_opt!(qb, "job_description_text", &fields.job_description_text);
    push_tristate!(qb, "applicants", &fields.applicants);
    push_opt!(qb, "cover_letter_type", &fields.cover_letter_type);
    push_opt!(qb, "date_applied", &fields.date_applied);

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

fn stage_values(values: Vec<String>) -> AppResult<Vec<i64>> {
    values.iter().map(|l| stage_label_to_value(l).map_err(crate::error::AppError::ValidationError)).collect()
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
        let vals = stage_values(v.values())?;
        push_eq_or!("stage_screen", vals);
    }
    if let Some(v) = &query.stage_interview_1 {
        let vals = stage_values(v.values())?;
        push_eq_or!("stage_interview_1", vals);
    }
    if let Some(v) = &query.stage_interview_2 {
        let vals = stage_values(v.values())?;
        push_eq_or!("stage_interview_2", vals);
    }
    if let Some(v) = &query.stage_interview_3 {
        let vals = stage_values(v.values())?;
        push_eq_or!("stage_interview_3", vals);
    }
    if let Some(v) = &query.stage_trial {
        let vals = stage_values(v.values())?;
        push_eq_or!("stage_trial", vals);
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
}
