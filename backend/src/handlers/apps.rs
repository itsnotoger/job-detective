use axum::{extract::State, Json, extract::Path};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use crate::models::{Application, ApplicationInput, ApplicationListItem, ApplicationQuery, ApplicationUpdate, QueryToolRequest, QueryToolResponse, UpdateMessageRequest, DeleteMessageRequest};
use crate::db::{AppState, validate_query};
use crate::error::AppResult;

#[derive(Deserialize)]
pub struct UpdateMessageParams {
    pub id: String,
    pub msg_id: String,
}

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
    let app_id = create_application_row(&state, &payload).await?;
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
pub async fn create_application_row(
    state: &AppState,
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
    .execute(&state.db)
    .await?;

    Ok(app_id)
}

/// `GET /applications`
///
/// Full-row list projection: every [`Application`] field plus `created_at`,
/// newest first (`ORDER BY created_at DESC`) — the order the frontend list
/// view wants (recent jobs at the top). Plan 0042 D2 widens the list to the
/// full row so the front-door table and its expand are zero-fetch (no
/// per-row `GET /applications/:id`). This is a projection widening only —
/// every column already exists on the `applications` table.
pub async fn list_applications(
    State(state): State<Arc<AppState>>,
) -> AppResult<Json<Vec<ApplicationListItem>>> {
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
pub async fn fetch_application(state: &AppState, id: &str) -> AppResult<Application> {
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
    .fetch_optional(&state.db)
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
pub async fn fetch_application_revision(state: &AppState, id: &str) -> AppResult<Option<i64>> {
    let revision: Option<i64> = sqlx::query_scalar!("SELECT revision FROM applications WHERE id = ?", id)
        .fetch_optional(&state.db)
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
    let row = fetch_application(&state, &app_id).await?;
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
    let fields_updated = apply_application_update(&state, &app_id, &payload).await?;
    Ok(Json(serde_json::json!({
        "status": "updated",
        "application_id": app_id,
        "fields_updated": fields_updated,
    })))
}

/// Shared partial-update write path (plan 0043 Inc 5) — the single copy of the
/// `PUT /applications/:id` UPDATE. Both the UI handler and the
/// `update_application` native tool call this, so the revision bumps
/// consistently regardless of who writes. Semantics:
/// - a field **present** in the JSON (including an empty string) sets that
///   column — `Some(v)` → the column becomes `v`;
/// - a field **absent or `null`** leaves the column unchanged (no column is
///   touched for it).
///
/// The UPDATE is built with `sqlx::QueryBuilder`: only literal, whitelisted
/// column names are ever pushed into the statement; all *values* are bound.
/// `fields_updated` reports how many columns the body actually set; a 0-field
/// body is a no-op success (the row — and the revision — are untouched, and
/// the count `0` is returned). 404 (`NotFound`) when no application has that
/// id. Returns the number of columns set (`0` for a no-op).
pub async fn apply_application_update(
    state: &AppState,
    app_id: &str,
    fields: &ApplicationUpdate,
) -> AppResult<usize> {
    // Existence pre-check: a missing id is a 404, not a silent no-op.
    let exists = sqlx::query!("SELECT id FROM applications WHERE id = ?", app_id)
        .fetch_optional(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    if exists.is_none() {
        return Err(crate::error::AppError::NotFound(format!(
            "application {app_id} not found"
        )));
    }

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

    push_opt!(qb, "company", &fields.company);
    push_opt!(qb, "company_score", &fields.company_score);
    push_opt!(qb, "llm_score", &fields.llm_score);
    push_opt!(qb, "source", &fields.source);
    push_opt!(qb, "resume_version", &fields.resume_version);
    push_opt!(qb, "job_title", &fields.job_title);
    push_opt!(qb, "job_description", &fields.job_description);
    push_opt!(qb, "applicants", &fields.applicants);
    push_opt!(qb, "cover_letter", &fields.cover_letter);
    push_opt!(qb, "response_delay", &fields.response_delay);
    push_opt!(qb, "initial_response", &fields.initial_response);
    push_opt!(qb, "interview_invite", &fields.interview_invite);
    push_opt!(qb, "code_challenge", &fields.code_challenge);
    push_opt!(qb, "first_interview", &fields.first_interview);
    push_opt!(qb, "tech_interview", &fields.tech_interview);
    push_opt!(qb, "declined_referred", &fields.declined_referred);
    push_opt!(qb, "score", &fields.score);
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
    qb.push_bind(&app_id);

    qb.build()
        .execute(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    Ok(fields_updated)
}

/// Escape a user-supplied value for a `LIKE` pattern (plan 0043 Inc 6): the
/// pattern metacharacters `%`, `_`, and the escape character `\` itself are
/// backslash-escaped, so the value matches LITERALLY. The matching clause
/// carries `ESCAPE '\'`. Pure — unit-tested without a DB.
fn escape_like(value: &str) -> String {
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
/// function can never emit a bare list SELECT, whatever the caller).
///
/// `limit` (plan 0078 Inc 2) is an optional SQL `LIMIT` on the result set:
/// `Some(n)` caps the rows fetched at the SQL level (the model-bound tool
/// passes `N+1` so it can detect truncation without loading the whole table);
/// `None` returns the full matched set (the default, preserving the
/// handler's original unbounded behavior for any future HTTP caller).
pub async fn query_applications(
    state: &AppState,
    query: &ApplicationQuery,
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

    let rows = qb
        .build_query_as::<Application>()
        .fetch_all(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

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
    let mut tx = state
        .db
        .begin()
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    // Existence + cascade count, read before the DELETE (same transaction).
    let exists = sqlx::query!("SELECT id FROM applications WHERE id = ?", app_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    if exists.is_none() {
        // Drop rolls back (a no-op here — nothing was written).
        return Err(crate::error::AppError::NotFound(format!(
            "application {app_id} not found"
        )));
    }

    let link_count = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM conversation_applications WHERE application_id = ?",
        app_id
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    sqlx::query!("DELETE FROM applications WHERE id = ?", app_id)
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    tx.commit()
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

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
    let rows = builder
        .build()
        .fetch_all(&state.db_ro)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    let results: Vec<serde_json::Value> = rows.into_iter().map(|row| {
        crate::db::row_to_json_value(&row)
    }).collect();

    // Cap the response at 1000 rows: one query must not dump the whole DB
    // into a single response. `truncated` is always present (false under cap).
    const ROW_CAP: usize = 1000;
    let truncated = results.len() > ROW_CAP;
    let data: Vec<serde_json::Value> = if truncated {
        results.into_iter().take(ROW_CAP).collect()
    } else {
        results
    };

    Ok(Json(crate::models::QueryToolResponse { data, truncated }))
}

/// PUT /conversations/:id/messages/:msg_id
///
/// Edit a message's content and sync the client's navigation state (bvcv).
///
/// Dense contract: the request carries the COMPLETE pre-op dense map —
/// every node with ≥1 child → the viewed child's variant (including `=1`
/// entries); leaf rows carry no entry. The shared validator
/// (`bvcv::validate_dense_bvcv`) runs pre-write and rejects unknown keys,
/// missing keys, dangling variants, and path inconsistency (the target must
/// be on the viewed path — edit ops require the target to be visible,
/// mirroring chat/branch/fork). The target must exist and belong to this
/// conversation (the `:id` param is enforced, not ignored).
///
/// An edit changes only content, never tree structure, so the post-op dense
/// map equals the pre-op one: the response returns the request map verbatim,
/// and a transaction persists the content and the complete map with
/// conversation-scoped UPDATEs.
pub async fn update_message(
    State(state): State<Arc<AppState>>,
    Path(params): Path<UpdateMessageParams>,
    Json(payload): Json<UpdateMessageRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let conv_id = &params.id;
    let msg_id = &params.msg_id;

    // 1. Fetch + scope target: it must exist and belong to this conversation.
    let target = sqlx::query!(
        "SELECT id, conversation_id, parent_message_id, variant, content FROM conversation_messages WHERE id = ?",
        msg_id
    )
    .fetch_optional(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let target = target.ok_or_else(|| {
        crate::error::AppError::ValidationError(format!("message {} not found", msg_id))
    })?;

    if target.conversation_id != *conv_id {
        return Err(crate::error::AppError::ValidationError(format!(
            "message {} does not belong to conversation {}",
            msg_id, conv_id
        )));
    }

    // 2. Dense bvcv validation (pre-write): unknown keys, missing keys,
    //    dangling variants, and path consistency (target on the viewed path).
    crate::handlers::bvcv::validate_dense_bvcv(
        &state,
        conv_id,
        &payload.branch_viewed_child_variant,
        crate::handlers::bvcv::PathCheck::TargetViewed(msg_id),
    )
    .await?;

    // 3. Transaction: scoped content UPDATE + per-entry scoped bvcv UPDATEs.
    let mut tx = state.db.begin().await?;

    // An edit rebuilds the Text block from the new text, but must carry any
    // persisted Reasoning blocks over verbatim (including the Anthropic
    // signature, which is non-recoverable once dropped — plan 0071 F1).
    let current_blocks = crate::content::decode_content(&target.content)?;
    let mut new_blocks: Vec<crate::content::ContentBlock> = current_blocks
        .into_iter()
        .filter(|b| matches!(b, crate::content::ContentBlock::Reasoning { .. }))
        .collect();
    new_blocks.push(crate::content::ContentBlock::Text {
        text: payload.content,
    });
    let new_content = crate::content::encode_content(&new_blocks)?;
    sqlx::query!(
        "UPDATE conversation_messages SET content = ?, content_type = ? WHERE id = ? AND conversation_id = ?",
        new_content,
        "text",
        msg_id,
        conv_id
    )
    .execute(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    for (id, variant) in &payload.branch_viewed_child_variant {
        sqlx::query!(
            "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ? AND conversation_id = ?",
            *variant,
            id,
            conv_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    tx.commit()
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    // 4. Response: the request map verbatim — an edit changes only content,
    //    never tree structure, so the post-op dense map equals the pre-op one.
    let branch_viewed_child_variant = payload.branch_viewed_child_variant;

    Ok(Json(serde_json::json!({
        "status": "success",
        "branch_viewed_child_variant": branch_viewed_child_variant,
    })))
}

/// DELETE /conversations/:id/messages/:msg_id
///
/// Subtree delete with an optional sibling-set modifier. No reparenting:
/// the target's whole descendant subtree is removed, and the parent's
/// SURVIVING children are repacked to dense 1..M.
///
/// The body (everything after the target fetch + scope check) is shared
/// with `delete_run` (DELETE /conversations/:id/runs/:run_id — the run head
/// as target, the run's U node as the repack anchor) via `execute_delete`;
/// the semantics below apply to both, with P the anchor.
///
/// T = target, P = T's parent, S = the delete set (a descendant closure):
/// - single mode (default): S = {T} ∪ descendants(T)
/// - sibling-set mode (`delete_sibling_set = true`): S = every child of P
///   ∪ their descendants (all of P's children and everything below them)
/// - root target: S = {T} ∪ descendants(T) (a root has no parent, hence no
///   sibling set)
///
/// Dense contract: the request carries the COMPLETE pre-op dense map —
/// every node with ≥1 child → the viewed child's variant (including `=1`
/// entries); leaf rows carry no entry. The shared validator
/// (`bvcv::validate_dense_bvcv`) runs pre-write (before the edge rejection
/// and any transaction) and rejects unknown keys, missing keys, and
/// dangling variants — with `PathCheck::None`, no path check: a delete may
/// target a node that is NOT on the viewed path (that is what "navigate to
/// a different sibling" exists for); the path rules are this handler's own
/// (the edge rejection below). The missing-keys check guarantees every node
/// with ≥1 child is a payload key — what makes the direct payload indexings
/// below safe. The validator also returns `rows` = every node of the
/// conversation (id, variant, parent) — this handler derives the children
/// map, S, the survivors, and the clamp from `rows`, with no extra SELECT.
///
/// Repack + clamp (only when P exists): survivors = P's children not in S,
/// in variant order; M = survivors.len. The survivors are repacked to dense
/// 1..M. P's post-op bvcv, from the pre-op value v_old = payload[P] (the
/// variant P was viewing) and the viewed child C = P's child at v_old (the
/// validator's child-exists check guarantees C exists):
/// - M == 0 (P became a leaf): drop P's entry (a leaf carries no entry —
///   the dense contract's key set is exactly the nodes with ≥1 child).
/// - C ∈ S (the viewed child was deleted): new_p = v_old.min(M) — the view
///   clamps to the last survivor at/before the deleted slot.
/// - C survives: new_p = C's 1-based index within the survivors.
///
/// Edge rejection (pre-write, 400): root with children — S would be the
/// whole conversation, and there is no parent to repack ("cannot delete
/// root message …"). The old viewed-leaf rejection is REMOVED: under
/// subtree delete, deleting a leaf (including the viewed leaf) is allowed —
/// the view just clamps. Root leaf is allowed (the conversation becomes
/// empty).
///
/// The response carries the post-op dense map: payload minus every S
/// member's key (deleted rows can no longer be keys), with P set to new_p /
/// dropped per the clamp rule. It is ALSO the persisted map — dense in,
/// dense out — so the testkit can sync its navigation state.
///
/// Self-FK `parent_message_id` has no `ON DELETE` (SQLite default NO ACTION)
/// and that is deliberate: the handler deletes S deepest-first (children
/// before parents) inside the transaction, so the FK never fires for a
/// correct handler. An orphan would mean a handler bug, and NO ACTION
/// surfaces it as a constraint error instead of silently cascading.
/// Precedent: "Document, don't constrain"
/// (`data/migrations/0011_unique_parent_variant.sql`, the comment near its
/// self-FK).
pub async fn delete_message(
    State(state): State<Arc<AppState>>,
    Path(params): Path<UpdateMessageParams>,
    Json(payload): Json<DeleteMessageRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let conv_id = &params.id;
    let msg_id = &params.msg_id;

    // 1. Fetch + scope target: it must exist and belong to this conversation.
    let target = sqlx::query!(
        "SELECT id, conversation_id, parent_message_id, variant FROM conversation_messages WHERE id = ?",
        msg_id
    )
    .fetch_optional(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let target = target.ok_or_else(|| {
        crate::error::AppError::ValidationError(format!("message {} not found", msg_id))
    })?;

    if target.conversation_id != *conv_id {
        return Err(crate::error::AppError::ValidationError(format!(
            "message {} does not belong to conversation {}",
            msg_id, conv_id
        )));
    }

    // 2-8. The delete body (dense bvcv validation with PathCheck::None,
    // children map, top set, S, edge rejection, post-op response map,
    // deepest-first tx) is shared with `delete_run` via `execute_delete` —
    // anchor is the target's parent (None only for a root target).
    execute_delete(
        &state,
        conv_id,
        &target.id,
        target.parent_message_id.as_deref(),
        payload.delete_sibling_set,
        &payload.branch_viewed_child_variant,
    )
    .await
}

/// Shared delete body for `delete_message` and `delete_run`: everything
/// after the target fetch + scope check — steps 2-8 of `delete_message`'s
/// doc (dense bvcv validation with `PathCheck::None`, the children map, the
/// top set, S, the edge rejection, the post-op response map, the
/// deepest-first transaction). `anchor` is the node whose children get
/// repacked (= the target's parent; `None` only for a root target). A run
/// head always has a U parent, so on the run route the root edge rejection
/// can never fire.
async fn execute_delete(
    state: &Arc<AppState>,
    conversation_id: &str,
    target_id: &str,
    anchor: Option<&str>,
    sibling_set: bool,
    bvcv: &HashMap<String, i64>,
) -> AppResult<Json<serde_json::Value>> {
    // 2. Dense bvcv validation (pre-write): checks 1-3 only (unknown keys,
    //    missing keys, dangling variants) — no path check. A delete may
    //    target a node that is NOT on the viewed path (that is what
    //    "navigate to a different sibling" exists for). Captured: `rows` is
    //    every node of the conversation (id, variant, parent) — the source
    //    for the children map, S, the survivors, and the clamp, so no extra
    //    SELECT is needed.
    let validated = crate::handlers::bvcv::validate_dense_bvcv(
        state,
        conversation_id,
        bvcv,
        crate::handlers::bvcv::PathCheck::None,
    )
    .await?;

    // parent id -> [(child id, child variant)], variant-ascending.
    let mut children_of: HashMap<String, Vec<(String, i64)>> = HashMap::new();
    for r in &validated.rows {
        if let Some(p) = &r.parent_message_id {
            children_of
                .entry(p.clone())
                .or_default()
                .push((r.id.clone(), r.variant));
        }
    }
    for children in children_of.values_mut() {
        children.sort_by_key(|(_, variant)| *variant);
    }

    // 3. Top-level delete set: single mode -> [T]; sibling-set mode -> every
    //    child of P (T is one of them); root target -> [T] (degenerate).
    let top_set: Vec<String> = match (sibling_set, anchor) {
        (true, Some(p)) => children_of
            .get(p)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|(id, _)| id)
            .collect(),
        _ => vec![target_id.to_string()],
    };

    // 4. S = the descendant closure of top_set; depth = distance from the
    //    top set (top members: 0). BFS following children_of: because S is a
    //    closure, every child of a node in S is in S, so this reaches
    //    exactly S.
    let mut s_vec: Vec<String> = top_set.clone();
    let mut depth: HashMap<String, i64> = top_set.iter().map(|t| (t.clone(), 0i64)).collect();
    let mut i = 0;
    while i < s_vec.len() {
        let node = s_vec[i].clone();
        let d = depth[&node];
        if let Some(children) = children_of.get(&node) {
            for (child, _) in children {
                if !depth.contains_key(child) {
                    depth.insert(child.clone(), d + 1);
                    s_vec.push(child.clone());
                }
            }
        }
        i += 1;
    }
    let s_set: HashSet<String> = s_vec.iter().cloned().collect();

    // 5. Edge rejection (pre-write, 400): root with children — S would be
    //    the whole conversation, and there is no parent to repack. (The old
    //    viewed-leaf rejection is gone: under subtree delete, deleting a
    //    leaf — including the viewed leaf — is allowed; the view clamps.)
    if anchor.is_none() && s_vec.len() > 1 {
        return Err(crate::error::AppError::ValidationError(format!(
            "cannot delete root message {}: deleting it would remove the whole conversation",
            target_id
        )));
    }

    // 6. P's survivors (P's children not in S, variant order) + clamp; build
    //    the post-op dense response map (== the persisted map: dense in,
    //    dense out).
    let survivors: Vec<(String, i64)> = match anchor {
        Some(p) => children_of
            .get(p)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|(id, _)| !s_set.contains(id))
            .collect(),
        None => Vec::new(),
    };

    let mut response = bvcv.clone();
    for id in &s_vec {
        response.remove(id);
    }
    if let Some(p) = anchor {
        let m = survivors.len() as i64;
        if m == 0 {
            // P became a leaf: a leaf carries no entry.
            response.remove(p);
        } else {
            // v_old — direct index: P has ≥1 child pre-op, so the validator's
            // missing-keys check guarantees the key.
            let v_old = bvcv[p];
            // C = P's child at v_old (the client's viewed child; the
            // validator's child-exists check guarantees C exists).
            let c_id = children_of
                .get(p)
                .and_then(|children| {
                    children
                        .iter()
                        .find(|(_, variant)| *variant == v_old)
                        .map(|(id, _)| id.clone())
                })
                .ok_or_else(|| {
                    crate::error::AppError::InternalError(anyhow::anyhow!(
                        "subtree delete: no child of {} with variant {} (validated pre-write)",
                        p, v_old
                    ))
                })?;
            let new_p = if s_set.contains(&c_id) {
                // The viewed child was deleted: clamp to the last survivor
                // at/before the deleted slot.
                v_old.min(m)
            } else {
                // C survives: its 1-based index within the survivors. C is
                // P's child at v_old and C ∉ S, so C ∈ survivors — the
                // position is always found (loud guard, mirroring the
                // child-exists guard above; no silent fallback).
                let pos = survivors
                    .iter()
                    .position(|(id, _)| id == &c_id)
                    .ok_or_else(|| {
                        crate::error::AppError::InternalError(anyhow::anyhow!(
                            "subtree delete: surviving viewed child {} not among P's survivors (validated pre-write)",
                            c_id
                        ))
                    })?;
                (pos as i64) + 1
            };
            response.insert(p.to_string(), new_p);
        }
    }

    // 7. Transaction, FK-safe + collision-free:
    // (a) delete S deepest-first — a child's depth is always its parent's
    //     depth + 1, so children go before parents and the NO-ACTION
    //     self-FK never fires;
    // (b) repack P's survivors to dense 1..M ascending — survivors' old
    //     variants are a strictly-increasing sequence s_i with s_i >= i, and
    //     the deleted slots are already free after (a), so no
    //     (parent, variant) collision;
    // (c) persist the post-op bvcv map (stored == response).
    let mut tx = state.db.begin().await?;

    let mut ordered = s_vec.clone();
    ordered.sort_by(|a, b| {
        let da = depth.get(a.as_str()).copied().unwrap_or(0);
        let db = depth.get(b.as_str()).copied().unwrap_or(0);
        db.cmp(&da)
    });
    for id in &ordered {
        sqlx::query!(
            "DELETE FROM conversation_messages WHERE id = ? AND conversation_id = ?",
            id,
            conversation_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }
    for (k, (id, _)) in survivors.iter().enumerate() {
        sqlx::query!(
            "UPDATE conversation_messages SET variant = ? WHERE id = ? AND conversation_id = ?",
            (k as i64) + 1,
            id,
            conversation_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }
    for (id, variant) in &response {
        sqlx::query!(
            "UPDATE conversation_messages SET branch_viewed_child_variant = ? WHERE id = ? AND conversation_id = ?",
            *variant,
            id,
            conversation_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    tx.commit()
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    // 8. Response: the post-op dense map (== the persisted map).
    Ok(Json(serde_json::json!({
        "status": "deleted",
        "branch_viewed_child_variant": response,
    })))
}

/// DELETE /conversations/:id/runs/:run_id
///
/// Delete a whole RUN (plan 0050 increment 3: the run as unit of operation).
/// The target is the run's TOPMOST node — the run member (run_id = the
/// run's id) whose parent is not a member of the same run: the head on a
/// plain run, the staleness notice N on a branch-noticed run (plan 0078 F4 —
/// N is a run member, so the whole noticed run, notice included, is one
/// subtree). The body is the same shared subtree delete as `delete_message`
/// (`execute_delete`), with the run's U node (the topmost node's parent) as
/// the repack anchor: `delete_sibling_set` deletes every child of the U node
/// (all sibling runs), single mode deletes just this run. No path check:
/// deleting a run does not require the run to be viewed (`PathCheck::None`,
/// as in `delete_message`).
///
/// Guards before the delete body: the run id must be `'r_'`-prefixed, must
/// resolve to a head with a consistent stored run_id, must belong to the
/// URL's conversation, must have exactly ONE topmost node by run_id
/// membership (0 or >1 → loud corruption error), and that topmost node's
/// parent must be a role='user' node (the U node) — a legacy NULL-run_id
/// notice trips this last check loudly, by design (no fallbacks).
pub async fn delete_run(
    State(state): State<Arc<AppState>>,
    Path((conversation_id, run_id)): Path<(String, String)>,
    Json(payload): Json<DeleteMessageRequest>,
) -> AppResult<Json<serde_json::Value>> {
    // 1. run_id contract: must be `'r_'`-prefixed (a run id, not a bare node
    // id). A bare node id is a 400 naming the offending value.
    let head_id = match run_id.strip_prefix("r_") {
        Some(h) => h,
        None => {
            return Err(crate::error::AppError::ValidationError(format!(
                "run_id must start with 'r_' (got {})",
                run_id
            )))
        }
    };

    // 2. PK lookup of the head row. Not found → 404 naming the run_id (no
    // fallback).
    let head = sqlx::query!(
        "SELECT id, conversation_id, role, content, content_type, parent_message_id, variant, run_id
         FROM conversation_messages WHERE id = ?",
        head_id
    )
    .fetch_optional(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?
    .ok_or_else(|| crate::error::AppError::NotFound(format!(
        "run head not found for run_id {} (head id {})",
        run_id, head_id
    )))?;

    // 3. Consistency (corruption check): the head row's stored run_id must
    // equal the requested run_id exactly. A mismatch means the id was not this
    // row's run id — fail loudly, no fallback.
    if head.run_id.as_deref() != Some(run_id.as_str()) {
        return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
            "run head {} has stored run_id {:?}, but the request named {} — id/run_id mismatch (corruption)",
            head.id, head.run_id, run_id
        )));
    }

    // 4. Conversation guard: the head must belong to the URL's conversation —
    // a cross-conversation id must not silently operate on the other
    // conversation. Checked before the topmost resolution so a
    // cross-conversation head is a 404 (not a 500 from the wrong
    // conversation's tree).
    if head.conversation_id != conversation_id {
        return Err(crate::error::AppError::NotFound(format!(
            "run {} (run_id {}) is in conversation {}, not conversation {}",
            head.id, run_id, head.conversation_id, conversation_id
        )));
    }

    // 5. The delete target is the run's TOPMOST node: the run member (run_id
    // = the run's id) whose parent is NULL or NOT a member of the same run
    // (run_id membership — run ids are a first-class citizen; membership is
    // `run_id` equality, not structural inference). A plain run's topmost is
    // its head (parent = the U node, run_id NULL); a branch-noticed run's
    // (plan 0078 F4) topmost is the staleness notice N, a run member
    // (run_id = the run's id) hanging off the U node. Exactly one such row
    // must exist — zero or several means corruption, fail loudly, no
    // fallbacks. (A legacy NULL-run_id notice is not a run member, so it
    // leaves the head as topmost with the synthetic N as its parent — the
    // user-role check below then fails loudly, by design.)
    let topmost_rows = sqlx::query!(
        r#"SELECT m.id AS id, m.parent_message_id AS parent_message_id
           FROM conversation_messages AS m
           LEFT JOIN conversation_messages AS p ON p.id = m.parent_message_id
           WHERE m.conversation_id = ? AND m.run_id = ?
             AND (m.parent_message_id IS NULL OR p.run_id IS NULL OR p.run_id != ?)"#,
        conversation_id,
        run_id,
        run_id
    )
    .fetch_all(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;
    if topmost_rows.len() != 1 {
        return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
            "run {} (head {}) has {} topmost node(s) by run_id membership (expected exactly 1) — run structure corruption",
            run_id, head_id, topmost_rows.len()
        )));
    }
    let topmost = &topmost_rows[0];

    // 6. The repack anchor is the topmost node's parent, which must exist and
    // be a role=user node (the run's U node). A missing or non-user parent is
    // corruption.
    let u_id = topmost.parent_message_id.as_ref().ok_or_else(|| {
        crate::error::AppError::InternalError(anyhow::anyhow!(
            "run {} (run_id {}) topmost node {} has no parent_message_id (expected the run's U node)",
            head.id, run_id, topmost.id
        ))
    })?;
    let u_row = sqlx::query!(
        "SELECT id, role FROM conversation_messages WHERE id = ?",
        u_id
    )
    .fetch_optional(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?
    .ok_or_else(|| crate::error::AppError::InternalError(anyhow::anyhow!(
        "run {} (run_id {}) topmost node {}'s parent (U node) {} not found",
        head.id, run_id, topmost.id, u_id
    )))?;
    if u_row.role != "user" {
        return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
            "run {} (run_id {}) topmost node {}'s parent {} has role '{}' — the topmost node's parent must be a U node (role 'user')",
            head.id, run_id, topmost.id, u_id, u_row.role
        )));
    }

    // 7. The delete body: target = the run's topmost node (the head on a
    // plain run, the staleness notice on a branch-noticed run — plan 0078
    // F4), anchor = the U node (guard 6 proved the anchor is the topmost
    // node's parent, so the root edge rejection can never fire here — a run
    // always hangs under a U node).
    execute_delete(
        &state,
        &conversation_id,
        &topmost.id,
        Some(u_id.as_str()),
        payload.delete_sibling_set,
        &payload.branch_viewed_child_variant,
    )
    .await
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
