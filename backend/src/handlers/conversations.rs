use crate::db::AppState;
use crate::error::AppResult;
use crate::handlers::models::{Severity, ValidateResponse, Violation, ViolationType};
use crate::models::{ApiConversationMessage, Conversation, ConversationMessage, ViewRequest};
use crate::tree;
use axum::{extract::State, Json};
use chrono::NaiveDateTime;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Arc;
use tracing::{info, warn};

/// A conversation with its messages, for the frontend sidebar.
#[derive(Serialize)]
pub struct ConversationWithMessages {
    pub id: String,
    pub title: String,
    pub model_id: Option<String>,
    /// Root→leaf message IDs with their variant positions: `[[id, variant], ...]`.
    pub selected_path_variants: Vec<(String, i64)>,
    pub messages: Vec<ApiConversationMessage>,
    /// Dense map: every node with ≥1 child → the stored viewed child variant.
    #[serde(default)]
    pub branch_viewed_child_variant: HashMap<String, i64>,
    /// The marker set at this GET (plan 0111 Inc 3, D4): `last_seen_revision`
    /// is the `revision` the GET's seen-mark set (== the content revision this
    /// snapshot represents), and `updated_at` the conv's last content activity.
    /// The client patches its list-cache entry from these (the dot clears and
    /// the sort position is maintained without a full list refetch).
    pub last_seen_revision: i64,
    pub updated_at: NaiveDateTime,
    /// The generation watermark (plan 0111 Inc 4, D7): the `seq` of the last
    /// relay line published by this conversation's in-flight generation, read
    /// from the registry BEFORE the DB query below — so every unit with
    /// `seq <= active_generation_seq` is guaranteed to be in this snapshot
    /// (commit-before-send). `null` when the conversation is idle (no active
    /// generation). The client attaches to the stream and applies only lines
    /// with `seq > watermark` — the monotonic seq check alone bounds any
    /// ring-replay / live overlap (plan 0125 Inc 1 removed the id-dedup).
    pub active_generation_seq: Option<u64>,
    /// The nodes THIS GET just marked seen (plan 0124 Inc 1, S3): the
    /// viewed-path nodes whose `revision > last_seen_revision` before the
    /// same-tx seen-mark, in path (root→leaf) order. The frontend keys the
    /// just-revealed run border (chrome) off this; a re-sync on an unchanged
    /// path marks nothing new, so the border clears on the next sync.
    pub just_seen: Vec<String>,
}

/// Conversation list item (no content).
#[derive(Serialize)]
pub struct ConversationListItem {
    pub id: String,
    pub title: String,
    pub model_id: Option<String>,
    /// The conversation kind (plan 0046 D3): `'chat'` or `'insight'` — the
    /// sidebar tags insight conversations and the Insights view filters on it.
    pub kind: String,
    /// Unseen marker (plan 0111 Inc 3, D4; re-based onto the node derivation
    /// by plan 0124 Inc 1): true iff ANY node of the conversation is unseen
    /// (`EXISTS` over the nodes where `revision > last_seen_revision`) —
    /// computed server-side, no clock in the determination. The sidebar's dot
    /// is rendered from this flag (no client-side unseen state).
    pub unseen: bool,
    /// The content-marker counters (plan 0111 Inc 3, D4): `revision` counts
    /// the conversation's content commits; `last_seen_revision` is the
    /// revision the last view-GET marked seen. The unseen-content count is
    /// `revision - last_seen_revision`.
    pub revision: i64,
    pub last_seen_revision: i64,
    /// Last content activity (wall clock, sorting only — D4). The list is
    /// ordered `updated_at DESC`; the client patches its list-cache entry's
    /// position from this on a sync.
    pub updated_at: NaiveDateTime,
}

/// List all conversations for the sidebar.
pub async fn list_conversations(State(state): State<Arc<AppState>>) -> AppResult<Json<Vec<ConversationListItem>>> {
    // The sidebar list (plan 0111 Inc 3, D4): sorted `updated_at DESC` (a conv
    // you open does not jiggle to the top — opening touches last_seen_revision,
    // not updated_at), each item carrying the derived `unseen` flag + the
    // marker counters for the client list-cache patch. Plan 0124 Inc 1
    // re-bases `unseen` onto the NODE derivation: a conversation is unseen iff
    // ANY of its nodes is (`EXISTS` over the nodes — the conversation-level
    // pair stays, still bumped/marked as today, but no longer decides the dot
    // — so re-opening a conv with unseen siblings keeps the dot lit: the
    // revisit bug fix). Computed server-side, no clock in the determination.
    let rows = sqlx::query!(
        r#"SELECT id, title, model_id, kind, revision, last_seen_revision, updated_at,
                      EXISTS(SELECT 1 FROM conversation_messages m
                             WHERE m.conversation_id = conversations.id
                               AND m.revision > m.last_seen_revision) AS unseen
               FROM conversations ORDER BY updated_at DESC"#
    )
    .fetch_all(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let conversations: Vec<ConversationListItem> = rows
        .into_iter()
        .map(|r| {
            ConversationListItem {
                id: r.id,
                title: r.title,
                model_id: r.model_id,
                kind: r.kind,
                // SQLite `EXISTS` is a 0/1 INTEGER column (query! maps it to
                // i64); the flag is its truth value.
                unseen: r.unseen != 0,
                revision: r.revision,
                last_seen_revision: r.last_seen_revision,
                updated_at: r.updated_at,
            }
        })
        .collect();

    info!("GET /conversations count={}", conversations.len());
    Ok(Json(conversations))
}

/// Plan 0102 DD3 branching-point discriminator. A branching point is a U node,
/// OR a user-run-member N (a synthetic child of a U with run_id `'r_'||U.id`) —
/// the common ancestor of every assistant run under the user turn. A
/// staleness/truncation notice (run_id = the run's own id) and a chat-flow
/// run-boundary notice (run_id NULL) are pass-throughs, never branching points.
/// `role_by_id` maps each message id to its role (the N check needs the parent's
/// role); callers AND the result with a has-child check.
fn is_branching_point(
    role: &str,
    run_id: Option<&str>,
    parent_id: Option<&str>,
    role_by_id: &std::collections::HashMap<&str, &str>,
) -> bool {
    match role {
        "user" => true,
        "synthetic" => match (run_id, parent_id) {
            (Some(rid), Some(pid)) => {
                role_by_id.get(pid).is_some_and(|parent_role| *parent_role == "user") && rid == format!("r_{}", pid)
            }
            _ => false,
        },
        _ => false,
    }
}

/// Get a single conversation with its full message history.
pub async fn get_conversation(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(conversation_id): axum::extract::Path<String>,
) -> AppResult<Json<ConversationWithMessages>> {
    // The view-GET sets seen-marks in the SAME transaction as the message
    // snapshot: the conversation-level mark (plan 0111 Inc 3, D4 — `conversations.
    // last_seen_revision := revision`) AND, generalized by plan 0124 Inc 1,
    // the node-level mark (`conversation_messages.last_seen_revision :=
    // revision` for the nodes on the SELECTED PATH — the viewed path's nodes
    // only, so unseen siblings stay unseen: the revisit-clears-unseen bug
    // fix). The header read, the snapshot SELECT, and the marks share one
    // write transaction (SQLite serializes writers, so no content commit
    // interleaves them). Opening touches `last_seen_revision`, NOT
    // `updated_at` — so a conv you open does not jiggle to the top (D4 sort
    // stability). The payload carries per-node `unseen` (post-mark) +
    // `just_seen` (the nodes this GET just marked seen, S3).

    // The generation watermark (plan 0111 Inc 4, D7): read from the registry
    // BEFORE the DB query, so every unit with `seq <= active_generation_seq`
    // is guaranteed to be in this snapshot (commit-before-send). `None` when
    // the conversation is idle.
    let active_generation_seq = state.generations.get(&conversation_id).map(|g| g.watermark());

    // The viewed path (plan 0124 Inc 1): walked BEFORE the write tx, so the
    // same-tx seen-mark below can scope to its nodes (and the payload carries
    // the path — the post-commit walk the response used to use had the same
    // race property under the single-writer invariant; the pre-tx read is
    // that same class). An empty conversation (no root) is a VALID empty
    // result, not an error: walk_selected_path errors on a missing root
    // ("No root message found"), which would conflate "empty" (valid) with
    // "corrupted non-empty" (error) — so guard with find_root here.
    let selected_path_variants = if tree::find_root(&state.db, &conversation_id).await?.is_some() {
        tree::walk_selected_path(&state.db, &conversation_id).await?
    } else {
        Vec::new()
    };

    let mut tx = state.db.begin().await?;

    let row = sqlx::query!(
        "SELECT id, title, model_id, revision, updated_at FROM conversations WHERE id = ?",
        conversation_id
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        if matches!(e, sqlx::Error::RowNotFound) {
            crate::error::AppError::ValidationError(format!("Conversation not found: {}", conversation_id))
        } else {
            crate::error::AppError::DatabaseError(e)
        }
    })?;

    let conv = Conversation { id: row.id, title: row.title, model_id: row.model_id };
    // The marker returned to the client (list-cache patching, D4):
    // `last_seen_revision` is the `revision` the seen-mark below sets to (==
    // the content revision this snapshot represents), and `updated_at` the
    // conv's last content activity. Both are read from the header in this same
    // transaction, so they are the snapshot's exact markers.
    let last_seen_revision = row.revision;
    let updated_at = row.updated_at;

    // The snapshot read (BEFORE the marks: the seen-marks below are computed
    // from it in the SAME transaction, so its values are the exact pre-mark
    // state of this snapshot).
    let rows = sqlx::query_as!(
        ConversationMessage,
        "SELECT id, conversation_id, role, content, content_type, created_at, parent_message_id, variant, branch_viewed_child_variant, run_id, stop_reason, provisional, revision, last_seen_revision FROM conversation_messages WHERE conversation_id = ? ORDER BY created_at ASC",
        conversation_id
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // just_seen (plan 0124 Inc 1, S3): the viewed-path nodes THIS GET is
    // about to mark seen — computed from the pre-mark snapshot above, in path
    // (root→leaf) order.
    let pre_unseen_ids: std::collections::HashSet<&str> =
        rows.iter().filter(|r| r.revision > r.last_seen_revision).map(|r| r.id.as_str()).collect();
    let just_seen: Vec<String> = selected_path_variants
        .iter()
        .filter(|(id, _)| pre_unseen_ids.contains(id.as_str()))
        .map(|(id, _)| id.clone())
        .collect();

    // The conversation-level seen-mark: set last_seen_revision := revision,
    // atomic with the snapshot read (the 0111 pair stays — plan 0124 retires
    // nothing; the node mark below is the generalized marker).
    sqlx::query!("UPDATE conversations SET last_seen_revision = revision WHERE id = ?", conversation_id)
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;

    // The node-level seen-mark (plan 0124 Inc 1): last_seen_revision :=
    // revision for the nodes on the selected path — scoped to the VIEWED
    // PATH, not the whole conversation (the revisit-clears-unseen bug fix:
    // unseen siblings stay unseen). Same transaction, same no-interleaving
    // guarantee as the conversation mark (SQLite serializes writers).
    for (id, _) in &selected_path_variants {
        sqlx::query!(
            "UPDATE conversation_messages SET last_seen_revision = revision WHERE id = ? AND conversation_id = ?",
            id,
            conversation_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    }

    tx.commit().await.map_err(crate::error::AppError::DatabaseError)?;

    // API boundary (plan 0041 Phase 3): the DB `content` column is a canonical
    // content-block array, and the frontend consumes it as such — the GET
    // returns the DECODED block array + the `content_type` discriminator.
    // Decode strictly; unparseable content is a clear error, never a default
    // (shared by the load path and the run relay via `from_db_row`, plan 0099
    // inc 4 O7-enrich).
    let mut messages: Vec<ApiConversationMessage> =
        rows.into_iter().map(ApiConversationMessage::from_db_row).collect::<AppResult<Vec<_>>>()?;

    // Post-mark derivation (plan 0124 Inc 1): the viewed-path nodes were
    // marked seen in the tx above, so the payload shows them seen — `unseen`
    // from `from_db_row` is the PRE-mark read (the rows are loaded before the
    // marks). A re-sync on an unchanged path marks nothing new: just_seen is
    // empty and every path node reads seen (the 0111 D4 no-flicker argument,
    // node-for-node).
    let path_ids: std::collections::HashSet<&str> = selected_path_variants.iter().map(|(id, _)| id.as_str()).collect();
    for m in &mut messages {
        if path_ids.contains(m.id.as_str()) {
            m.unseen = false;
        }
    }

    info!("GET /conversations/:id id={} msg_count={} just_seen={}", conversation_id, messages.len(), just_seen.len());

    // Build the dense branch_viewed_child_variant map (plan 0102 DD3): every
    // BRANCHING-POINT node with ≥1 child → the stored viewed child variant. A
    // branching point is a U node, OR a user-run-member N (a synthetic child of
    // a U with run_id 'r_'||U.id) — the common ancestor of every assistant run
    // under the user turn. Non-branching-point rows store 0 and carry no key.
    // The keyed set is STRUCTURAL (branching point AND >=1 child), NOT the
    // column value (DEFAULT 1, stale on a childless node).
    let child_parents: std::collections::HashSet<&str> =
        messages.iter().filter_map(|m| m.parent_message_id.as_deref()).collect();
    // The N discriminator needs the parent's role, so index messages by id.
    let role_by_id: std::collections::HashMap<&str, &str> =
        messages.iter().map(|m| (m.id.as_str(), m.role.as_str())).collect();
    let branch_viewed_child_variant: HashMap<String, i64> = messages
        .iter()
        .filter(|m| {
            // A key is present iff the node is a branching point (plan 0102 DD3)
            // AND has >=1 child (structural keyed-ness, not the column value).
            child_parents.contains(m.id.as_str())
                && is_branching_point(m.role.as_str(), m.run_id.as_deref(), m.parent_message_id.as_deref(), &role_by_id)
        })
        .map(|m| (m.id.clone(), m.branch_viewed_child_variant))
        .collect();

    Ok(Json(ConversationWithMessages {
        id: conv.id,
        title: conv.title,
        model_id: conv.model_id,
        selected_path_variants,
        messages,
        branch_viewed_child_variant,
        last_seen_revision,
        updated_at,
        active_generation_seq,
        just_seen,
    }))
}

/// GET /conversations/:id/validate (plan 0051 inc 3a; rescoped read-only in
/// plan 0055; generalized by plan 0099 D9): report the TRUE-CORRUPTION
/// violations in a conversation. **Read-only** — each violation carries only
/// semantic keys (`type`, `node_id`, `on_active_path`, `level`); the `type`
/// enum is the unit of meaning and the frontend owns all human copy. No fix is
/// proposed or applied here.
///
/// **D9 — the generalized validation contract.** Every non-terminal leaf of the
/// D4 run-phase machine is a LEGAL state — an interrupted/resumable run whose
/// next step is named by the machine (and advanced by the `continue` endpoint)
/// — NOT a violation. The leaf classes are: a childless `U` (run never started;
/// next step = first LLM round), a `C` with a pending **continuation**
/// `tool_use` (paused at a request boundary; next step = answer → R → next
/// round), a `C` with a pending **non-continuation** `tool_use` (interrupted
/// mid-round; next step = execute tools → R → next round), and an `R`
/// (interrupted between rounds; next step = next LLM round). The old
/// `childless_u` and `truncated_run` categories are gone: a childless `U` and a
/// `C`/`R` leaf are legal resumable states, not corruption — they report as
/// clean (`violations == []`). True corruption REMAINS a violation:
/// - `invariant` (safety net): the persisted dense bvcv map fails the shared
///   pre-write validator (checks 1-3). A malformed persisted bvcv flags a
///   backend bug (the public API cannot produce one, since every edit op
///   validates pre-write). `on_active_path` is always `false`.
/// - `misplaced_notice`: a `role='synthetic'` staleness notice whose parent is
///   a `role='assistant'` node — the pre-0081 legacy shape (the current API
///   only ever parents a synthetic under a `user` node). Non-blocking; a
///   WARNING. `on_active_path` is always `false` (a mid-conversation synthetic
///   is never the current leaf).
/// - `notice_leaf`: a LEAF, CORRECTLY PLACED (parented under a `user` node)
///   `role='synthetic'` run-boundary notice (its run was deleted, leaving the
///   path ending in the notice — chat rejects a turn from it, plan 0096). An
///   ERROR. The only PATH-TIED kind: `on_active_path` is true when the notice is
///   the current leaf. Not flagged: a mid-tree synthetic (U -> N -> head, a
///   non-leaf) or a MISPLACED synthetic (parented under an assistant) — the
///   latter is only `misplaced_notice` (a warning), not a run-boundary dead end.
///
/// Every violation carries a `level`: `invariant` and `notice_leaf` are
/// `error`; `misplaced_notice` is `warning`.
///
/// `on_active_path` is true iff the node is the conversation's current leaf —
/// only the path-tied kind (`notice_leaf`) is marked; the leaf walk runs only
/// when a `notice_leaf` is present (an `invariant`-only or `misplaced_notice`-
/// only result skips the walk). A clean conversation — including one whose leaf
/// is a legal resumable state (a childless `U`, a `C`, or an `R`) — returns
/// `violations == []` (a 200, not an error) and short-circuits before computing
/// the leaf, so an empty conversation never trips the leaf-walk.
///
/// The header fetch mirrors [`get_conversation`] exactly (a missing
/// conversation is a 400 `ValidationError`, not a 404).
pub async fn validate_conversation(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(conversation_id): axum::extract::Path<String>,
) -> AppResult<Json<ValidateResponse>> {
    // (1) Fetch the header, mirroring get_conversation exactly.
    let row = sqlx::query!("SELECT id, title, model_id FROM conversations WHERE id = ?", conversation_id)
        .fetch_one(&state.db)
        .await
        .map_err(|e| {
            if matches!(e, sqlx::Error::RowNotFound) {
                crate::error::AppError::ValidationError(format!("Conversation not found: {}", conversation_id))
            } else {
                crate::error::AppError::DatabaseError(e)
            }
        })?;
    let conv = Conversation { id: row.id, title: row.title, model_id: row.model_id };

    // D9 (plan 0099): a childless `U`, a `C` with a pending `tool_use`
    // (continuation pause OR interrupted mid-round), and an `R` are LEGAL
    // resumable leaf states (the D4 run-phase machine), not corruption — so
    // they are deliberately NOT queried here. The old `childless_u` /
    // `truncated_run` checks are gone; their leaves now report as clean.
    //
    // D13 (inc 5): a run cut short by the token limit leaves a childless `A`
    // node with `stop_reason=max_tokens` — ALSO a legal resumable leaf state
    // (advanced by `continue`), not corruption. It is role-wise a plain
    // childless assistant, so like a normal terminal `A` it is not flagged here.
    //
    // misplaced_notice: a synthetic staleness notice whose parent is an
    // assistant node AND `run_id IS NULL` — the pre-0081 legacy shape (the
    // current API only ever parents a synthetic under a user node).
    // Run-MEMBER synthetics are EXCLUDED via `run_id IS NULL`: plan 0099 D13
    // deliberately persists truncation notices as synthetic run members
    // (non-NULL `run_id`) under the truncated `A` node, and those are a legal,
    // expected shape — not a misplacement (plan 0112 item 8b). The pre-0081
    // legacy shape has `run_id NULL`, so it still matches. Non-blocking; a
    // WARNING.
    let misplaced_rows = sqlx::query!(
        r#"SELECT id FROM conversation_messages
           WHERE conversation_id = ? AND role = 'synthetic' AND run_id IS NULL
           AND EXISTS (
               SELECT 1 FROM conversation_messages p
               WHERE p.id = conversation_messages.parent_message_id
               AND p.role = 'assistant'
           )"#,
        conversation_id
    )
    .fetch_all(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    // notice_leaf: a LEAF synthetic run-boundary notice that is CORRECTLY
    // PLACED (parented under a `user` node — the current API only ever parents
    // a synthetic under a user node) whose run was deleted, leaving the path
    // ending in the notice — chat rejects a turn from it, plan 0096). The only
    // path-tied kind: the violating node is a leaf, so on_active_path is set in
    // the leaf walk. Shapes that are NOT flagged here:
    //  - a mid-tree synthetic (U -> N -> head, a non-leaf);
    //  - a MISPLACED synthetic (parented under an assistant) — the latter is
    //    only misplaced_notice (a warning), not a run-boundary dead end;
    //  - the FIRST-CLASS user-run N (plan 0102 DD1/DD3): a synthetic child of a
    //    user with `run_id = 'r_' || U.id` — the paused `[U, N]` user run, a
    //    legal continuable state the /continue form-B accepts (plan 0102
    //    Inc 5 Issue 2). It is excluded by the final NOT EXISTS, keyed on the
    //    user-run-member discriminator `run_id = 'r_' || parent.id`. A
    //    run_id-NULL leaf notice (the chat-flow staleness dead end) never
    //    matches that discriminator (NULL != anything), so it stays flagged;
    //  - a PROVISIONAL branch-flow notice (plan 0123 Inc 4, Option B): a
    //    synthetic leaf under a user node whose run is in flight. Its
    //    self-referencing run_id (plan 0123 Inc 5, S7) also does not match
    //    the user-run-member discriminator, so the exclusion is EXPLICIT
    //    (defensive + self-documenting): a provisional node is a live,
    //    in-flight state, never a dead end.
    // An ERROR.
    let notice_leaf_rows = sqlx::query!(
        r#"SELECT id FROM conversation_messages
           WHERE conversation_id = ? AND role = 'synthetic' AND provisional = 0
           AND EXISTS (
               SELECT 1 FROM conversation_messages p
               WHERE p.id = conversation_messages.parent_message_id
               AND p.role = 'user'
           )
           AND NOT EXISTS (
               SELECT 1 FROM conversation_messages c
               WHERE c.parent_message_id = conversation_messages.id
           )
           AND NOT EXISTS (
               SELECT 1 FROM conversation_messages p
               WHERE p.id = conversation_messages.parent_message_id
               AND p.role = 'user'
               AND conversation_messages.run_id = 'r_' || p.id
           )"#,
        conversation_id
    )
    .fetch_all(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;

    let mut violations: Vec<Violation> = Vec::new();

    for r in &misplaced_rows {
        violations.push(Violation {
            r#type: ViolationType::MisplacedNotice,
            node_id: r.id.clone(),
            on_active_path: false,
            level: Severity::Warning,
            // Set explicitly to 1 here; the collapse (step 5) bumps it for
            // each additional raw violation sharing this (type, level,
            // on_active_path) key.
            count: 1,
        });
    }

    for r in &notice_leaf_rows {
        violations.push(Violation {
            r#type: ViolationType::NoticeLeaf,
            node_id: r.id.clone(),
            // Set in (4) once the current leaf is known.
            on_active_path: false,
            level: Severity::Error,
            // Set explicitly to 1 here; the collapse (step 5) bumps it for
            // each additional raw violation sharing this (type, level,
            // on_active_path) key.
            count: 1,
        });
    }

    // (2) invariant (safety net): reconstruct the PERSISTED dense bvcv map and
    // validate it with the shared pre-write validator under PathCheck::None.
    // Checks 1-3 run; the payload-relative check 4 has no persisted analog, so
    // it is skipped. A malformed persisted map is a BACKEND BUG — every public
    // edit op validates pre-write, so the API cannot produce one; this is a
    // pure safety net. The Err IS the finding (a violation to report), not an
    // error to propagate — no .expect(), no fallback.
    //
    // The keyed set is STRUCTURAL (branching-point node AND >=1 child), exactly
    // as get_conversation derives it — NOT the column value. The column has
    // DEFAULT 1 and is stale on a childless node (a dropped key keeps its last
    // value), so keyed-ness must never be inferred from the value; a childless
    // branching point is correctly left un-keyed by the structural filter.
    //
    // A branching point (plan 0102 DD3) is a U node OR a user-run-member N
    // (a synthetic child of a U with run_id 'r_'||U.id) — the common ancestor
    // of every assistant run under the user turn.
    let bvcv_rows = sqlx::query!(
        "SELECT id, role, parent_message_id, run_id, branch_viewed_child_variant FROM conversation_messages WHERE conversation_id = ?",
        conversation_id
    )
    .fetch_all(&state.db)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;
    let bvcv_child_parents: std::collections::HashSet<&str> =
        bvcv_rows.iter().filter_map(|r| r.parent_message_id.as_deref()).collect();
    // The N discriminator needs the parent's role, so index rows by id.
    let bvcv_role_by_id: std::collections::HashMap<&str, &str> =
        bvcv_rows.iter().map(|r| (r.id.as_str(), r.role.as_str())).collect();
    let persisted_bvcv: std::collections::HashMap<String, i64> = bvcv_rows
        .iter()
        .filter(|r| {
            // A key is present iff the node is a branching point (plan 0102 DD3)
            // AND has >=1 child (structural keyed-ness, not the column value).
            bvcv_child_parents.contains(r.id.as_str())
                && is_branching_point(
                    r.role.as_str(),
                    r.run_id.as_deref(),
                    r.parent_message_id.as_deref(),
                    &bvcv_role_by_id,
                )
        })
        .map(|r| (r.id.clone(), r.branch_viewed_child_variant))
        .collect();
    if let Err(e) = crate::handlers::bvcv::validate_dense_bvcv(
        &state,
        &conv.id,
        &persisted_bvcv,
        crate::handlers::bvcv::PathCheck::None,
    )
    .await
    {
        // Read the id STRUCTURALLY from the failure — never parsed from the
        // message (plan 0072 G1).
        violations.push(Violation {
            r#type: ViolationType::Invariant,
            node_id: crate::handlers::bvcv::invariant_node_id(&e, &conv.id),
            on_active_path: false,
            level: Severity::Error,
            // The invariant is a single global finding — it pushes exactly one
            // raw violation, so its collapsed entry always yields count == 1.
            count: 1,
        });
    }

    // (3) Empty short-circuit: a conversation with no corruption returns
    // immediately without computing the leaf. This is also the D9 outcome for
    // every legal resumable leaf (a childless `U`, a `C`, or an `R`) — they
    // produce no violation, so the report is `[]`. An empty conversation has no
    // leaf to walk, so it never trips the walk either.
    if violations.is_empty() {
        return Ok(Json(ValidateResponse { violations }));
    }

    // (4) Mark on_active_path for the path-tied violation only (notice_leaf) —
    // a violating node is a leaf, and only the current leaf is "active". An
    // invariant violation is a global structural defect (always
    // on_active_path=false) and does NOT need the leaf walk, so the walk runs
    // only when a notice_leaf is present.
    let needs_leaf = violations.iter().any(|v| matches!(v.r#type, ViolationType::NoticeLeaf));
    if needs_leaf {
        match tree::find_current_leaf(&state.db, &conv.id).await {
            Ok(current_leaf) => {
                for v in &mut violations {
                    if matches!(v.r#type, ViolationType::NoticeLeaf) {
                        v.on_active_path = v.node_id == current_leaf;
                    }
                }
            }
            Err(e) => {
                // The selected path can't be walked (e.g. a malformed persisted
                // bvcv with a dangling variant). That defect is already reported
                // as an `Invariant` violation above — the walk merely follows the
                // same bvcv and trips on it. We cannot mark on_active_path, but
                // the root cause is in the report; log the raw error and return
                // what we have rather than 500-ing the diagnostic surface.
                warn!("GET /validate: could not determine current leaf for {conversation_id}: {e}");
            }
        }
    }

    // (5) Collapse duplicate violations (plan 0112 item 8a): N raw violations
    // sharing the same `(type, level, on_active_path)` identity merge into ONE
    // entry carrying `count == N`. The user-visible identity of an issue is its
    // `(type, level, on_active_path)` — `level` is a function of `type` and the
    // wire carries no message text (the human copy is frontend, keyed by `type`
    // alone) — so that triple is exactly what the user sees. The collapsed
    // entry's `node_id` holds the FIRST/representative node id seen for that
    // key (so the frontend snippet stays meaningful). Output stays in
    // first-seen order so tests are stable. `invariant` pushes exactly one raw
    // violation, so it always collapses to a single entry with count == 1.
    //
    // Runs AFTER the on_active_path marking (step 4) so the key uses each
    // violation's finalized on_active_path (a notice_leaf that is the current
    // leaf collapses separately from the others).
    let mut collapsed: Vec<Violation> = Vec::with_capacity(violations.len());
    let mut seen: std::collections::HashMap<(ViolationType, Severity, bool), usize> = std::collections::HashMap::new();
    for v in violations {
        let key = (v.r#type, v.level, v.on_active_path);
        match seen.get(&key) {
            Some(&idx) => collapsed[idx].count += 1,
            None => {
                seen.insert(key, collapsed.len());
                collapsed.push(Violation {
                    r#type: v.r#type,
                    node_id: v.node_id,
                    on_active_path: v.on_active_path,
                    level: v.level,
                    count: 1,
                });
            }
        }
    }
    violations = collapsed;

    info!(
        "GET /conversations/:id/validate id={} distinct_violations={} total_violations={}",
        conversation_id,
        violations.len(),
        violations.iter().map(|v| v.count).sum::<u32>()
    );

    Ok(Json(ValidateResponse { violations }))
}

/// PUT /conversations/:id/view
///
/// Persist the dense navigation state (bvcv) for a conversation with **no
/// structural change**. The request carries the COMPLETE dense map (dense in);
/// the backend validates it with the shared [`crate::handlers::bvcv::
/// validate_dense_bvcv`] under `PathCheck::SelectedPath` — the same three
/// structural checks as before (unknown keys, missing keys, child-exists),
/// plus the root→down walk following the payload, which returns the NEW viewed
/// path (the walk can never fail: checks 2-3 make it total). Then, in ONE
/// transaction: the per-node bvcv UPDATEs AND — plan 0124 Inc 1 (axis A1: the
/// bvcv change IS the seen event, no new endpoint) — the node-level seen-mark
/// for the new path's nodes (`last_seen_revision := revision`). Only the stored
/// `branch_viewed_child_variant` values and the path nodes' seen markers
/// change; tree structure is untouched. The response echoes the persisted map
/// (dense out) + `just_seen` (the path nodes this call just marked seen — the
/// mark's own affected-row counts, pre-mark state, same tx).
///
/// This closes the 0031 reload-revert limitation: a client can durably record
/// "the user is viewing sibling v2" between edit ops, so reloading restores the
/// last *viewed* path, not just the last *edited* path.
///
/// FRONTEND-ONLY SURFACE: this endpoint exists for the browser's durable
/// navigation (plan 0033). It is NOT a navigation primitive for the test
/// suite: the testkit produces navigation state only via the public
/// navigation ops (edit ops + `switch_sibling`) and must never call this
/// endpoint to set state — writing state directly would let a test assert the
/// view it wants instead of navigating there, hiding state-management bugs.
pub async fn put_conversation_view(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(conversation_id): axum::extract::Path<String>,
    Json(payload): Json<ViewRequest>,
) -> AppResult<Json<serde_json::Value>> {
    // A bad conversation id is a 400, not a silent no-op: the validator would
    // otherwise pass an empty tree against an empty map and echo success.
    let row = sqlx::query!("SELECT id FROM conversations WHERE id = ?", conversation_id)
        .fetch_optional(&state.db)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
    if row.is_none() {
        return Err(crate::error::AppError::ValidationError(format!("Conversation not found: {}", conversation_id)));
    }

    // Dense bvcv validation: unknown keys, missing keys, child-exists — and
    // the SelectedPath walk (plan 0124 Inc 1): root→down following the
    // payload, returning the NEW viewed path. A pure navigation declares the
    // whole view at once, so the walked path IS the mark's scope. Structurally
    // `Some` in this mode (an empty conversation walks to an empty path);
    // `unwrap_or_default` is the no-op arm, not a fallback.
    let validated = crate::handlers::bvcv::validate_dense_bvcv(
        &state,
        &conversation_id,
        &payload.branch_viewed_child_variant,
        crate::handlers::bvcv::PathCheck::SelectedPath,
    )
    .await?;
    let selected_path = validated.selected_path.unwrap_or_default();

    // Persist: scoped per-node bvcv UPDATEs in one transaction (reused query —
    // the same statement the edit op uses at apps.rs). Every key is a real
    // node with ≥1 child (checks 1-3), so each UPDATE matches exactly one row.
    // The node-level seen-mark (plan 0124 Inc 1) joins the SAME transaction:
    // the new path's nodes enter the view, so last_seen_revision := revision.
    let mut tx = state.db.begin().await.map_err(crate::error::AppError::DatabaseError)?;
    for (id, variant) in &payload.branch_viewed_child_variant {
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
    // just_seen (S3): a path node is marked iff it was UNSEEN before this
    // call — the mark's WHERE clause makes that the match condition, so the
    // affected-row count IS the pre-mark determination (same tx, no clock).
    let mut just_seen: Vec<String> = Vec::new();
    for (id, _) in &selected_path {
        let result = sqlx::query!(
            "UPDATE conversation_messages SET last_seen_revision = revision WHERE id = ? AND conversation_id = ? AND revision > last_seen_revision",
            id,
            conversation_id
        )
        .execute(&mut *tx)
        .await
        .map_err(crate::error::AppError::DatabaseError)?;
        if result.rows_affected() > 0 {
            just_seen.push(id.clone());
        }
    }
    // The conversation-level `unseen` (plan 0124 Inc 4): the SAME any-node-
    // unseen derivation as the list projection (an `EXISTS` over the nodes),
    // computed in this SAME transaction AFTER the seen-marks above — the
    // POST-mark state the frontend applies to its sidebar entry + compass
    // cache without re-fetching. False only when the mark cleared the last
    // unseen node (every node now seen), true while unseen siblings remain.
    let conv_unseen_row = sqlx::query!(
        "SELECT EXISTS(SELECT 1 FROM conversation_messages WHERE conversation_id = ? AND revision > last_seen_revision) AS unseen",
        conversation_id
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(crate::error::AppError::DatabaseError)?;
    tx.commit().await.map_err(crate::error::AppError::DatabaseError)?;

    info!(
        "PUT /conversations/:id/view id={} entries={} just_seen={}",
        conversation_id,
        payload.branch_viewed_child_variant.len(),
        just_seen.len()
    );

    Ok(Json(serde_json::json!({
        "status": "ok",
        "branch_viewed_child_variant": payload.branch_viewed_child_variant,
        "just_seen": just_seen,
        "unseen": conv_unseen_row.unseen != 0,
    })))
}
