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

/// `POST /applications`
///
/// Thin handler over [`create_application_row`] (plan 0043 Inc 5): the INSERT
/// and the revision-1 seed live in the shared write path, so the UI handler
/// and the `create_application` native tool bump the revision identically.
/// Response JSON is unchanged: `{"id": app_id}`.
pub async fn create_application(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<ApplicationInput>,
) -> AppResult<Json<serde_json::Value>> {
    let app_id = create_application_row(&state.db, &payload).await?;
    Ok(Json(serde_json::json!({ "id": app_id })))
}

/// Shared create write path (plan 0043 Inc 5) — the single copy of the
/// applications INSERT. Both the `POST /applications` handler and the
/// `create_application` native tool call this, so the row is written (and the
/// `revision` seeded to `1`) identically regardless of who writes.
///
/// `app_id` is generated here (UUID v4); `extra_stats` defaults to `""` when
/// the caller omits it (`unwrap_or_default`); `revision` is the backend-managed
/// `1` seed (absent from the caller's payload by design). Returns the new
/// `app_id`.
/// Executor-generic (plan 0099 inc 1, D8): the unit-2 transaction passes
/// `&mut *tx` so the application INSERT joins the run's atomicity unit (tool
/// side effects + its R node commit together); the UI handler passes
/// `&state.db`. Both `&SqlitePool` and `&mut SqliteTransaction` implement
/// `sqlx::Executor`.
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
        // `fields` is borrowed, so clone to recover the owned `String` the
        // query binding needs (the clone is cheap when `extra_stats` is
        // `None`).
        fields.extra_stats.clone().unwrap_or_default(),
        1i64
    )
    .execute(db)
    .await?;

    Ok(app_id)
}

/// Idempotent auto-link (plan 0045 B): link a conversation to an application
/// it touched. `INSERT OR IGNORE` on the m2m's unique pair — a repeated touch
/// is a no-op, and a soft-unlink + re-touch naturally re-links. The
/// application tools call this from the tool loop (which holds the
/// conversation id); the public link endpoint (`job_links.rs`) keeps its own
/// validate-before-write path (a duplicate there is a loud 400, not a no-op).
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

/// `GET /applications`
///
/// Full-row list projection: every [`Application`] field plus `created_at`,
/// newest first (`ORDER BY created_at DESC`) — the order the frontend list
/// view wants (recent jobs at the top). Plan 0042 D2 widens the list to the
/// full row so the front-door table and its expand are zero-fetch (no
/// per-row `GET /applications/:id`). This is a projection widening only —
/// every column already exists on the `applications` table.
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

/// Fetch the full `applications` row by id — the single copy of the 22-column
/// SELECT, shared by the `GET /applications/:id` handler and the
/// `get_application` native tool (plan 0043 Inc 3). 404 (`NotFound`) with the
/// raw id in the detail when no application has that id (no-obfuscation).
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

/// The application's current `revision`, or `None` when no application has
/// that id (plan 0078 Inc 4 — the `update_application` write guard). One
/// query gives the guard both existence and the live revision at the guard
/// point: `Some(n)` → the row exists at revision `n`; `None` → the id is
/// unknown (the caller lets `apply_application_update`'s pre-check emit the
/// 404).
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

/// `GET /applications/:id`
///
/// The full row (id + every `ApplicationInput` field). 404 with the raw id in
/// the detail when no application has that id (no-obfuscation). The SELECT
/// lives in [`fetch_application`] (shared with the `get_application` tool).
pub async fn get_application(
    State(state): State<Arc<AppState>>,
    Path(app_id): Path<String>,
) -> AppResult<Json<Application>> {
    let row = fetch_application(&state.db, &app_id).await?;
    Ok(Json(row))
}

/// `PUT /applications/:id`
///
/// Partial update over a FIXED in-code column whitelist (`company` + the 19
/// optional `ApplicationInput` fields). Thin handler over
/// [`apply_application_update`] (plan 0043 Inc 5): the whitelisted SET-clause
/// build, the no-op detection, and the bump-on-write live in the shared write
/// path, so the UI handler and the `update_application` native tool bump the
/// revision identically. Response JSON is unchanged:
/// `{"status":"updated","application_id":app_id,"fields_updated":N}`.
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

/// Pre-check for `apply_application_update` (plan 0099 inc 1): 404
/// (`NotFound`) with the raw id when no application has that id (no-
/// obfuscation). Split from `apply_application_update` so the run's unit-2
/// transaction (D8) can compose the pre-check + update via fresh re-borrows of
/// the same `&mut tx` (a generic `sqlx::Executor` is consumed by value and
/// cannot be reused across two statements). Executor-generic, single-use.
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

/// Shared partial-update write path (plan 0043 Inc 5) — the single copy of the
/// `PUT /applications/:id` UPDATE. Both the UI handler and the
/// `update_application` native tool call this, so the revision bumps
/// consistently regardless of who writes. Executor-generic (plan 0099 inc 1),
/// single-use: the existence pre-check lives in [`assert_application_exists`]
/// (the caller composes it). Semantics:
/// - text/boolean fields: a field **present** in the JSON (including an
///   empty string) sets that column; a field **absent or `null`** leaves the
///   column unchanged (no column is touched for it);
/// - numeric fields are tri-state (0121 D9): **absent** leaves the column
///   unchanged; an **explicit `null`** sets the column to NULL (a clear — a
///   real write that counts in `fields_updated` and bumps the revision); a
///   **value** sets the column.
///
/// The UPDATE is built with `sqlx::QueryBuilder`: only literal, whitelisted
/// column names are ever pushed into the statement; all *values* are bound.
/// `fields_updated` reports how many columns the body actually set; a 0-field
/// body is a no-op success (the row — and the revision — are untouched, and
/// the count `0` is returned). 404 (`NotFound`) when no application has that
/// id. Returns the number of columns set (`0` for a no-op).
pub async fn apply_application_update<'e, E: Executor<'e, Database = sqlx::Sqlite>>(
    db: E,
    app_id: &str,
    fields: &ApplicationUpdate,
) -> AppResult<usize> {
    // Build the SET clause from a fixed column whitelist; bind every value.
    let mut qb = sqlx::QueryBuilder::<sqlx::Sqlite>::new("UPDATE applications SET ");
    // Counts the columns the body sets; it doubles as the "not the first
    // field" marker for comma placement (0 means nothing pushed yet).
    let mut fields_updated = 0usize;

    // Expand each whitelisted column only when the body provides it: literal
    // column names are pushed, all values are bound. `fields_updated` counts
    // the columns actually set.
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

    // Tri-state numeric fields (0121 D9): the outer `Some` means "the body
    // provided this field" — the inner value is bound as-is, so `None` binds
    // NULL (a clear) and `Some(v)` binds `v` (a set). `None` (absent) is
    // skipped.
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

    // No fields provided: a no-op success (the row — and the revision — are
    // untouched).
    if fields_updated == 0 {
        return Ok(0);
    }

    // A real update always pushes ≥1 field above, so the comma is well-formed.
    // Bump the revision iff an actual write runs (0-field no-ops returned above).
    qb.push(", revision = revision + 1");

    qb.push(" WHERE id = ");
    qb.push_bind(app_id);

    qb.build().execute(db).await.map_err(crate::error::AppError::DatabaseError)?;

    Ok(fields_updated)
}

/// Escape a user-supplied value for a `LIKE` pattern (plan 0043 Inc 6): the
/// pattern metacharacters `%`, `_`, and the escape character `\` itself are
/// backslash-escaped, so the value matches LITERALLY. The matching clause
/// carries `ESCAPE '\'`. Pure — unit-tested without a DB. `pub` because the
/// `query_questions` tool (plan 0116 D3, tools.rs) reuses it for its
/// case-insensitive substring filter.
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

/// `query_applications` native tool (plan 0043 Inc 6) — the structured
/// filter SELECT. The filter set is DYNAMIC (any subset of the whitelisted
/// properties), so the statement is built with `sqlx::QueryBuilder` — the
/// same sanctioned dynamic path `apply_application_update` uses: only
/// literal, whitelisted column names are ever pushed; every *value* is
/// bound. This is deliberately NOT a static `query!` (any-subset filters
/// cannot be a fixed statement; no `.sqlx` offline-cache entry is added).
///
/// The 22-column projection duplicates `fetch_application`'s static SELECT
/// as a string — an accepted, deliberate trade-off: extracting a shared
/// column-list const would force the hot get path off the compile-time-
/// checked `query_as!` macro, which is the worse deal.
///
/// `WHERE` + each present filter joined by ` AND `, `ORDER BY id`
/// (deterministic output → stable marker lines). A zero-filter query is a
/// `ValidationError` (the "no list endpoint" rule re-checked here so this
/// function can never emit a bare list SELECT, whatever the caller) — UNLESS
/// `linked_conversation_id` is `Some`, which pushes its own `id IN (…)`
/// restriction FIRST and thereby satisfies the guard on its own.
///
/// `linked_conversation_id` (plan 0045 C): when `Some(cid)`, the result set
/// is restricted to the applications `cid` is linked to — pushed as its OWN
/// `WHERE` condition before any filter, so an empty filter set is legal in
/// this mode with no guard special-casing.
///
/// `limit` (plan 0078 Inc 2) is an optional SQL `LIMIT` on the result set:
/// `Some(n)` caps the rows fetched at the SQL level (the model-bound tool
/// passes `N+1` so it can detect truncation without loading the whole table);
/// `None` returns the full matched set (the default, preserving the
/// handler's original unbounded behavior for any future HTTP caller).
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

    // Counts the pushed filter conditions; it doubles as the "not the first
    // condition" marker for ` AND ` placement (0 means nothing pushed yet).
    let mut pushed = 0usize;
    // Pushes one filter condition: `<pre> <bind> <post>`. `push_bind` emits
    // the `?` placeholder itself — the pushed text must NOT contain one
    // (the LIKE clauses carry `ESCAPE '\'` AFTER the bind, hence `post`).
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

    // Plan 0045 C: the linked-conversation restriction is pushed FIRST — it
    // is an ordinary condition on the same `pushed` counter, so it satisfies
    // the `pushed == 0` guard below on its own (empty filters are legal in
    // this mode, no special-casing anywhere else in this function).
    if let Some(cid) = linked_conversation_id {
        push_cond!("id IN (SELECT application_id FROM conversation_applications WHERE conversation_id = ", ")", cid);
    }

    // Substring filters: `%`+escaped+`%` (SQLite `LIKE` is case-insensitive
    // for ASCII), with `ESCAPE '\'` so the escaped metacharacters are
    // literals.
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
    // Range filters: `score` (NULL rows naturally excluded) and `apply_date`
    // (lexicographic comparison of the canonical UTC text format is
    // chronologically correct; the bound strings are bound as-is).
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
    // Pipeline booleans: exact match, bound as 1/0.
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

/// `DELETE /applications/:id`
///
/// Deletes the job and UNLINKS it: `conversation_applications.application_id`
/// is `ON DELETE CASCADE`, so only the m2m link rows are removed — the linked
/// conversations and their messages SURVIVE (plan 0044 Inc 2: the two entities
/// are independent; deleting one never cascades into the other). The count of
/// cascade-removed link rows is read with a SELECT in the SAME transaction,
/// before the DELETE, and reported in the response. 404 when no application
/// has that id.
pub async fn delete_application(
    State(state): State<Arc<AppState>>,
    Path(app_id): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    let mut tx = state.db.begin().await.map_err(crate::error::AppError::DatabaseError)?;

    // Existence + cascade count, read before the DELETE (same transaction).
    let exists = sqlx::query!("SELECT id FROM applications WHERE id = ?", app_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    if exists.is_none() {
        // Drop rolls back (a no-op here — nothing was written).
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

    // Cap the response at 1000 rows: one query must not dump the whole DB
    // into a single response. `truncated` is always present (false under cap).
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
        // Plain values pass through unchanged.
        assert_eq!(escape_like("acme"), "acme");
        // Each pattern metacharacter gets a backslash prefix; the escape
        // character itself escapes itself.
        assert_eq!(escape_like("100%"), "100\\%");
        assert_eq!(escape_like("a_b"), "a\\_b");
        assert_eq!(escape_like("back\\"), "back\\\\");
        assert_eq!(escape_like("%_\\mix"), "\\%\\_\\\\mix");
    }
}
