//! Backend state math for `update_progress` / `edit_job_details`: derives column values from
//! model-reported events; loud errors replace silent repair, never fallbacks or defaults.

use crate::error::{AppError, AppResult};
use crate::models::{Application, JobDetailsEdit, ProgressUpdate, STAGE_LABELS};
use sqlx::Executor;

pub(crate) fn today() -> String {
    chrono::Utc::now().format("%Y-%m-%d").to_string()
}

pub(crate) fn append_log_line(existing: Option<&str>, line: &str) -> String {
    match existing {
        Some(s) if !s.trim().is_empty() => format!("{s}\n{line}"),
        _ => line.to_string(),
    }
}

fn stage_column(stage: &str) -> AppResult<&'static str> {
    match stage {
        "screen" => Ok("stage_screen"),
        "interview_1" => Ok("stage_interview_1"),
        "interview_2" => Ok("stage_interview_2"),
        "interview_3" => Ok("stage_interview_3"),
        "trial" => Ok("stage_trial"),
        other => Err(AppError::ValidationError(format!(
            "update_progress: unknown stage `{other}` — valid stages: screen, interview_1, interview_2, interview_3, trial"
        ))),
    }
}

fn validate_stage_status(status: &str) -> AppResult<()> {
    if !STAGE_LABELS.contains(&status) {
        return Err(AppError::ValidationError(format!(
            "update_progress: unknown stage status `{status}` — valid statuses: {}",
            STAGE_LABELS.join(", ")
        )));
    }
    Ok(())
}

/// Employer-side evidence for the `date_first_response` auto-set predicate: any stage label other
/// than not_applicable, an outcome, rejection fields, or offer details. Keyed on employer-side
/// evidence only — our own action_state transitions are not a response *from them*.
fn carries_employer_side_evidence(u: &ProgressUpdate) -> bool {
    u.outcome.is_some()
        || u.rejection_reason_enum.is_some()
        || u.rejection_wording.is_some()
        || u.offer_details.is_some()
        || u.stage_updates.as_ref().is_some_and(|updates| updates.iter().any(|s| s.status != "not_applicable"))
}

pub async fn apply_progress_update<'e, E: Executor<'e, Database = sqlx::Sqlite>>(
    db: E,
    app_id: &str,
    row: &Application,
    u: &ProgressUpdate,
) -> AppResult<Option<String>> {
    if u.activity_log_entry.trim().is_empty() {
        return Err(AppError::ValidationError(
            "update_progress requires a non-empty `activity_log_entry` — every call leaves a dated activity_log trail"
                .to_string(),
        ));
    }
    if let Some(delta) = u.trial_minutes_spent {
        if delta <= 0 {
            return Err(AppError::ValidationError(format!(
                "update_progress: `trial_minutes_spent` must be a positive increment (got {delta}) — it adds minutes to trial_effort_minutes, never sets an absolute value"
            )));
        }
    }

    let mut stage_assignments: Vec<(&'static str, &str)> = Vec::new();
    for su in u.stage_updates.iter().flatten() {
        let col = stage_column(&su.stage)?;
        validate_stage_status(&su.status)?;
        match stage_assignments.iter_mut().find(|(c, _)| *c == col) {
            Some(slot) => slot.1 = su.status.as_str(),
            None => stage_assignments.push((col, su.status.as_str())),
        }
    }

    let today = today();

    let final_action_state = match &u.outcome {
        Some(_) => "closed".to_string(),
        None => u.action_state.clone().unwrap_or_else(|| row.action_state.clone()),
    };

    let final_outcome: Option<String> = match &u.outcome {
        Some(v) => Some(v.clone()),
        None => match final_action_state.as_str() {
            "reopened" => Some(row.outcome.clone().ok_or_else(|| {
                AppError::ValidationError(format!(
                    "Application {app_id} cannot be reopened: its outcome is NULL — reopening preserves the last terminal outcome reached, which this application never recorded. Close it with an `outcome` first."
                ))
            })?),
            "closed" => Some(row.outcome.clone().ok_or_else(|| {
                AppError::ValidationError(format!(
                    "Application {app_id} cannot be closed: no terminal outcome on record — closing requires an `outcome` in the same call (or pass a live action_state instead)"
                ))
            })?),
            "to_apply" | "our_turn" | "their_turn" => None,
            // Invalid enums pass through untouched so the DB CHECK rejects them raw rather than us guessing intent.
            _ => row.outcome.clone(),
        },
    };

    let (final_next_action, next_action_cleared) = match final_action_state.as_str() {
        "their_turn" | "closed" => {
            let cleared = (u.next_action.is_some() || row.next_action.is_some()).then(|| {
                format!("next_action cleared: the resulting state {final_action_state} does not carry a pending action")
            });
            (None, cleared)
        }
        _ => (u.next_action.clone().or_else(|| row.next_action.clone()), None),
    };

    let final_first_response: Option<String> = match &u.date_first_response {
        Some(v) => Some(v.clone()),
        None if row.date_first_response.is_none() && carries_employer_side_evidence(u) => Some(today.clone()),
        None => row.date_first_response.clone(),
    };

    let final_nudge_count =
        if u.sent_nudge == Some(true) { Some(row.nudge_count.unwrap_or(0) + 1) } else { row.nudge_count };
    let final_date_last_nudge =
        if u.sent_nudge == Some(true) { Some(today.clone()) } else { row.date_last_nudge.clone() };
    let final_trial_effort = match u.trial_minutes_spent {
        Some(delta) => Some(row.trial_effort_minutes.unwrap_or(0) + delta),
        None => row.trial_effort_minutes,
    };

    let final_activity_log =
        append_log_line(row.activity_log.as_deref(), &format!("[{today}] {}", u.activity_log_entry));

    let mut qb = sqlx::QueryBuilder::<sqlx::Sqlite>::new("UPDATE applications SET ");
    qb.push("action_state = ").push_bind(final_action_state);
    qb.push(", outcome = ").push_bind(final_outcome);
    qb.push(", next_action = ").push_bind(final_next_action);
    qb.push(", date_first_response = ").push_bind(final_first_response);
    qb.push(", activity_log = ").push_bind(final_activity_log);
    qb.push(", date_last_activity = ").push_bind(today.clone());

    macro_rules! push_opt {
        ($col:expr, $val:expr) => {
            if let Some(v) = $val {
                qb.push(", ");
                qb.push($col);
                qb.push(" = ");
                qb.push_bind(v);
            }
        };
    }

    push_opt!("date_applied", u.date_applied.clone());
    push_opt!("rejection_reason_enum", u.rejection_reason_enum.clone());
    push_opt!("rejection_wording", u.rejection_wording.clone());
    push_opt!("offer_details", u.offer_details.clone());
    push_opt!("interview_key_takeaway", u.interview_key_takeaway.clone());
    push_opt!("vibe_user_to_company_score", u.vibe_user_to_company_score);
    push_opt!("vibe_company_to_user_score", u.vibe_company_to_user_score);
    push_opt!("verdict_score", u.verdict_score);
    push_opt!("boilerplate", u.boilerplate.clone());
    push_opt!("integrity", u.integrity.clone());
    push_opt!("energy_draw", u.energy_draw.clone());
    push_opt!("application_method", u.application_method.clone());
    push_opt!("referral_contact", u.referral_contact.clone());
    push_opt!("resume_version", u.resume_version.clone());
    push_opt!("cover_letter_type", u.cover_letter_type.clone());
    push_opt!("work_sample_sent", u.work_sample_sent.clone());
    push_opt!("prep_time_minutes", u.prep_time_minutes);

    for (col, val) in stage_assignments {
        qb.push(", ");
        qb.push(col);
        qb.push(" = ");
        qb.push_bind(val);
    }

    if final_nudge_count != row.nudge_count || final_date_last_nudge != row.date_last_nudge {
        qb.push(", nudge_count = ").push_bind(final_nudge_count);
        qb.push(", date_last_nudge = ").push_bind(final_date_last_nudge);
    }
    if let Some(effort) = final_trial_effort {
        if Some(effort) != row.trial_effort_minutes {
            qb.push(", trial_effort_minutes = ").push_bind(effort);
        }
    }

    qb.push(", revision = revision + 1");
    qb.push(" WHERE id = ");
    qb.push_bind(app_id.to_string());

    qb.build().execute(db).await.map_err(AppError::DatabaseError)?;

    Ok(next_action_cleared)
}

pub async fn apply_job_details_edit<'e, E: Executor<'e, Database = sqlx::Sqlite>>(
    db: E,
    app_id: &str,
    row: &Application,
    e: &JobDetailsEdit,
) -> AppResult<usize> {
    if let Some(activity_log_entry) = &e.activity_log_entry {
        if activity_log_entry.trim().is_empty() {
            return Err(AppError::ValidationError(
                "edit_job_details: `activity_log_entry` must be non-empty when supplied — a blank line leaves no meaningful trail"
                    .to_string(),
            ));
        }
    }

    let mut qb = sqlx::QueryBuilder::<sqlx::Sqlite>::new("UPDATE applications SET ");
    let mut fields_updated = 0usize;

    macro_rules! push_clearable {
        ($col:expr, $val:expr) => {
            if let Some(inner) = $val.clone() {
                if fields_updated > 0 {
                    qb.push(", ");
                }
                qb.push($col);
                qb.push(" = ");
                qb.push_bind(inner);
                fields_updated += 1;
            }
        };
    }

    push_clearable!("normalized_role", e.normalized_role);
    push_clearable!("industry", e.industry);
    push_clearable!("company_size", e.company_size);
    push_clearable!("seniority", e.seniority);
    push_clearable!("work_arrangement", e.work_arrangement);
    push_clearable!("location", e.location);
    push_clearable!("employment_type", e.employment_type);
    push_clearable!("commute_minutes", e.commute_minutes);
    push_clearable!("compensation_listed", e.compensation_listed);
    push_clearable!("applicants", e.applicants);
    push_clearable!("job_description_text", e.job_description_text);
    push_clearable!("job_posting_url", e.job_posting_url);
    push_clearable!("date_posted", e.date_posted);

    if let Some(activity_log_entry) = &e.activity_log_entry {
        if fields_updated > 0 {
            qb.push(", ");
        }
        let today = today();
        qb.push("activity_log = ")
            .push_bind(append_log_line(row.activity_log.as_deref(), &format!("[{today}] {activity_log_entry}")));
        qb.push(", date_last_activity = ").push_bind(today);
        fields_updated += 1;
    }

    if fields_updated == 0 {
        return Ok(0);
    }

    qb.push(", revision = revision + 1");
    qb.push(" WHERE id = ");
    qb.push_bind(app_id.to_string());

    qb.build().execute(db).await.map_err(AppError::DatabaseError)?;

    Ok(fields_updated)
}
