use crate::db::{validate_query, AppState};
use crate::error::AppResult;
use crate::models::{
    Application, ApplicationInput, ApplicationListItem, ApplicationQuery, ApplicationUpdate, QueryToolRequest,
    QueryToolResponse,
};
use axum::{extract::Path, extract::State, Json};
use sqlx::Executor;
use std::sync::Arc;

mod messages;
pub use messages::{delete_message, delete_run, update_message};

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

    sqlx::query!(
        r#"
        INSERT INTO applications (
            id, company, company_score, llm_score, source,
            resume_version, job_title, job_description, applicants,
            cover_letter, response_delay, initial_response, interview_invite,
            code_challenge, first_interview, tech_interview, declined_referred,
            score, reasons, job_type, extra_stats, revision
        )
        VALUES (
            ?, -- id
            ?, -- company
            ?, -- company_score
            ?, -- llm_score
            ?, -- source
            ?, -- resume_version
            ?, -- job_title
            ?, -- job_description
            ?, -- applicants
            ?, -- cover_letter
            ?, -- response_delay
            ?, -- initial_response
            ?, -- interview_invite
            ?, -- code_challenge
            ?, -- first_interview
            ?, -- tech_interview
            ?, -- declined_referred
            ?, -- score
            ?, -- reasons
            ?, -- job_type
            ?, -- extra_stats
            ?  -- revision
        )
        "#,
        app_id,
        fields.company,
        fields.company_score,
        fields.llm_score,
        fields.source,
        fields.resume_version,
        fields.job_title,
        fields.job_description,
        fields.applicants,
        fields.cover_letter,
        fields.response_delay,
        fields.initial_response,
        fields.interview_invite,
        fields.code_challenge,
        fields.first_interview,
        fields.tech_interview,
        fields.declined_referred,
        fields.score,
        fields.reasons,
        fields.job_type,
        fields.extra_stats.clone().unwrap_or_default(),
        1i64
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
        r#"SELECT id, company, company_score, llm_score, source,
                  resume_version, job_title, job_description, applicants,
                  cover_letter, response_delay, initial_response, interview_invite,
                  code_challenge, first_interview, tech_interview, declined_referred,
                  score, reasons, job_type, extra_stats, revision, created_at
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
        r#"SELECT id, company, company_score, llm_score, source,
                  resume_version, job_title, job_description, applicants,
                  cover_letter, response_delay, initial_response, interview_invite,
                  code_challenge, first_interview, tech_interview, declined_referred,
                  score, reasons, job_type, extra_stats, revision
           FROM applications WHERE id = ?"#,
        id
    )
    .fetch_optional(db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    row.ok_or_else(|| crate::error::AppError::NotFound(format!("application {id} not found")))
}

pub async fn fetch_application_revision<'e, E: Executor<'e, Database = sqlx::Sqlite>>(
    db: E,
    id: &str,
) -> AppResult<Option<i64>> {
    let revision: Option<i64> = sqlx::query_scalar!("SELECT revision FROM applications WHERE id = ?", id)
        .fetch_optional(db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    Ok(revision)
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

    push_opt!(qb, "company", &fields.company);
    push_tristate!(qb, "company_score", &fields.company_score);
    push_tristate!(qb, "llm_score", &fields.llm_score);
    push_opt!(qb, "source", &fields.source);
    push_opt!(qb, "resume_version", &fields.resume_version);
    push_opt!(qb, "job_title", &fields.job_title);
    push_opt!(qb, "job_description", &fields.job_description);
    push_tristate!(qb, "applicants", &fields.applicants);
    push_opt!(qb, "cover_letter", &fields.cover_letter);
    push_tristate!(qb, "response_delay", &fields.response_delay);
    push_opt!(qb, "initial_response", &fields.initial_response);
    push_opt!(qb, "interview_invite", &fields.interview_invite);
    push_opt!(qb, "code_challenge", &fields.code_challenge);
    push_opt!(qb, "first_interview", &fields.first_interview);
    push_opt!(qb, "tech_interview", &fields.tech_interview);
    push_opt!(qb, "declined_referred", &fields.declined_referred);
    push_tristate!(qb, "score", &fields.score);
    push_opt!(qb, "reasons", &fields.reasons);
    push_opt!(qb, "job_type", &fields.job_type);
    push_opt!(qb, "extra_stats", &fields.extra_stats);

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

pub async fn query_applications<'e, E: Executor<'e, Database = sqlx::Sqlite>>(
    db: E,
    query: &ApplicationQuery,
    linked_conversation_id: Option<&str>,
    limit: Option<i64>,
) -> AppResult<Vec<Application>> {
    let mut qb = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
        "SELECT id, company, company_score, llm_score, source, \
                 resume_version, job_title, job_description, applicants, \
                 cover_letter, response_delay, initial_response, interview_invite, \
                 code_challenge, first_interview, tech_interview, declined_referred, \
                 score, reasons, job_type, extra_stats, revision \
           FROM applications WHERE ",
    );

    let mut pushed = 0usize;
    macro_rules! push_cond {
        ($pre:expr, $post:expr, $val:expr) => {
            if pushed > 0 {
                qb.push(" AND ");
            }
            qb.push($pre);
            qb.push_bind($val);
            qb.push($post);
            pushed += 1;
        };
    }

    if let Some(cid) = linked_conversation_id {
        push_cond!("id IN (SELECT application_id FROM conversation_applications WHERE conversation_id = ", ")", cid);
    }

    if let Some(v) = &query.company {
        push_cond!("company LIKE ", " ESCAPE '\\'", format!("%{}%", escape_like(v)));
    }
    if let Some(v) = &query.job_title {
        push_cond!("job_title LIKE ", " ESCAPE '\\'", format!("%{}%", escape_like(v)));
    }
    if let Some(v) = &query.job_type {
        push_cond!("job_type LIKE ", " ESCAPE '\\'", format!("%{}%", escape_like(v)));
    }
    if let Some(v) = &query.source {
        push_cond!("source LIKE ", " ESCAPE '\\'", format!("%{}%", escape_like(v)));
    }
    if let Some(v) = query.score_min {
        push_cond!("score >= ", "", v);
    }
    if let Some(v) = query.score_max {
        push_cond!("score <= ", "", v);
    }
    if let Some(v) = &query.apply_date_from {
        push_cond!("apply_date >= ", "", v);
    }
    if let Some(v) = &query.apply_date_to {
        push_cond!("apply_date <= ", "", v);
    }
    if let Some(v) = query.interview_invite {
        push_cond!("interview_invite = ", "", i32::from(v));
    }
    if let Some(v) = query.code_challenge {
        push_cond!("code_challenge = ", "", i32::from(v));
    }
    if let Some(v) = query.first_interview {
        push_cond!("first_interview = ", "", i32::from(v));
    }
    if let Some(v) = query.tech_interview {
        push_cond!("tech_interview = ", "", i32::from(v));
    }
    if let Some(v) = query.declined_referred {
        push_cond!("declined_referred = ", "", i32::from(v));
    }

    if pushed == 0 {
        return Err(crate::error::AppError::ValidationError(
            "query_applications requires at least one filter".to_string(),
        ));
    }

    qb.push(" ORDER BY id");
    if let Some(limit) = limit {
        qb.push(" LIMIT ");
        qb.push_bind(limit);
    }

    let rows = qb.build_query_as::<Application>().fetch_all(db).await.map_err(crate::error::AppError::DatabaseError)?;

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
