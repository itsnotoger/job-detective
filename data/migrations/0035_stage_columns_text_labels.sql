-- no-transaction
-- Convert the five tristate stage columns from INTEGER (0, 1, 2, -1) to TEXT labels
-- ('not_applicable', 'scheduled', 'passed', 'failed') — user decision 2026-12-15
-- (plan 0084): query_sql legibility for the LLM and end-to-end label consistency;
-- performance cost negligible. Wire vocabulary is unchanged (labels on the wire);
-- storage now holds the labels themselves, so the backend's mapping layer becomes
-- identity and is removed in a follow-up increment.
--
-- SQLite has no "ALTER COLUMN ... TYPE"; each table is rebuilt 0034-style:
--   CREATE applications_new -> INSERT SELECT (with backfill) -> DROP -> RENAME.
-- Backfill map: -1 -> 'failed', 0 -> 'not_applicable', 1 -> 'scheduled',
-- 2 -> 'passed'. NULL stays NULL ("not yet reached", F5 — CASE without ELSE).
-- Every other column, constraint and the cross-column CHECK are preserved exactly.
-- No indexes or triggers exist on applications (verified against sqlite_master);
-- the only FK child is conversation_applications (0017), whose rows reference
-- applications(id) by name and survive the rebuild untouched: all application rows
-- are copied across, so no orphan can arise.
-- `-- no-transaction` is REQUIRED (0010 precedent): sqlx wraps each migration in its
-- own txn by default and PRAGMA foreign_keys is a no-op inside a txn; with FK
-- enforcement ON the DROP would silently cascade-delete conversation_applications rows.

PRAGMA foreign_keys=OFF;
BEGIN;

CREATE TABLE applications_new (
    id                      TEXT PRIMARY KEY NOT NULL,
    company_name             TEXT NOT NULL,
    company_size             TEXT CHECK (company_size IN ('1-10', '11-50', '51-250', '251-1000', '1000+', 'unknown')),
    applicants               INTEGER,
    industry                 TEXT,
    job_title               TEXT NOT NULL,
    normalized_role          TEXT,
    seniority                TEXT CHECK (seniority IN ('entry', 'mid', 'senior', 'lead_mgmt', 'general')),
    work_arrangement         TEXT CHECK (work_arrangement IN ('onsite', 'hybrid', 'remote')),
    location                 TEXT,
    commute_minutes          INTEGER,
    employment_type          TEXT CHECK (employment_type IN ('full_time', 'part_time', 'contract', 'shift_temp')),
    compensation_listed      TEXT,
    job_description_text     TEXT,
    job_posting_url          TEXT,

    date_posted              TEXT,
    date_applied             TEXT,
    date_first_response      TEXT,
    date_last_activity       TEXT,
    created_at               TEXT,

    discovery_source          TEXT CHECK (discovery_source IN ('linkedin', 'indeed', 'company_site', 'referral', 'agency', 'walk_in', 'other')),
    application_method        TEXT CHECK (application_method IN ('easy_apply', 'ats_portal', 'direct_email', 'in_person')),
    referral_contact          TEXT,
    resume_version            TEXT,
    cover_letter_type         TEXT CHECK (cover_letter_type IN ('none', 'template', 'light_edit', 'tailored')),
    work_sample_sent          TEXT,
    prep_time_minutes         INTEGER,

    action_state              TEXT NOT NULL CHECK (action_state IN ('to_apply', 'ball_in_our_court', 'awaiting_reply', 'closed', 'reopened')),
    next_action               TEXT,
    nudge_count               INTEGER,
    date_last_nudge           TEXT,
    stage_screen              TEXT CHECK (stage_screen IN ('not_applicable', 'scheduled', 'passed', 'failed')),
    stage_interview_1         TEXT CHECK (stage_interview_1 IN ('not_applicable', 'scheduled', 'passed', 'failed')),
    stage_interview_2         TEXT CHECK (stage_interview_2 IN ('not_applicable', 'scheduled', 'passed', 'failed')),
    stage_interview_3         TEXT CHECK (stage_interview_3 IN ('not_applicable', 'scheduled', 'passed', 'failed')),
    stage_trial               TEXT CHECK (stage_trial IN ('not_applicable', 'scheduled', 'passed', 'failed')),
    trial_effort_minutes      INTEGER,
    revision                  INTEGER NOT NULL,

    outcome                   TEXT CHECK (outcome IN ('offer_accepted', 'offer_declined', 'rejected', 'withdrawn', 'ghosted')),
    rejection_reason_enum     TEXT CHECK (rejection_reason_enum IN ('automated', 'filled_internally', 'underqualified', 'overqualified', 'salary_mismatch', 'location_schedule', 'cancelled', 'unknown')),
    rejection_wording         TEXT,
    vibe_user_to_company_score REAL CHECK (vibe_user_to_company_score BETWEEN 1.0 AND 10.0),
    vibe_company_to_user_score  REAL CHECK (vibe_company_to_user_score BETWEEN 1.0 AND 10.0),
    interview_key_takeaway    TEXT,
    offer_details             TEXT,
    activity_log              TEXT,

    verdict_score             REAL CHECK (verdict_score BETWEEN 1.0 AND 10.0),
    company_score             REAL CHECK (company_score BETWEEN 1.0 AND 10.0),
    boilerplate               TEXT CHECK (boilerplate IN ('low', 'medium', 'high')),
    integrity                 TEXT CHECK (integrity IN ('performed', 'mixed', 'substantiated')),
    energy_draw               TEXT CHECK (energy_draw IN ('low', 'medium', 'high')),

    CHECK ((action_state IN ('closed', 'reopened')) = (outcome IS NOT NULL))
);

INSERT INTO applications_new (
    id, company_name, company_size, applicants, industry, job_title, normalized_role,
    seniority, work_arrangement, location, commute_minutes, employment_type,
    compensation_listed, job_description_text, job_posting_url, date_posted,
    date_applied, date_first_response, date_last_activity, created_at,
    discovery_source, application_method, referral_contact, resume_version,
    cover_letter_type, work_sample_sent, prep_time_minutes, action_state,
    next_action, nudge_count, date_last_nudge, stage_screen, stage_interview_1,
    stage_interview_2, stage_interview_3, stage_trial, trial_effort_minutes,
    revision, outcome, rejection_reason_enum, rejection_wording,
    vibe_user_to_company_score, vibe_company_to_user_score, interview_key_takeaway,
    offer_details, activity_log, verdict_score, company_score, boilerplate,
    integrity, energy_draw
)
SELECT
    id, company_name, company_size, applicants, industry, job_title, normalized_role,
    seniority, work_arrangement, location, commute_minutes, employment_type,
    compensation_listed, job_description_text, job_posting_url, date_posted,
    date_applied, date_first_response, date_last_activity, created_at,
    discovery_source, application_method, referral_contact, resume_version,
    cover_letter_type, work_sample_sent, prep_time_minutes, action_state,
    next_action, nudge_count, date_last_nudge,
    CASE stage_screen WHEN -1 THEN 'failed' WHEN 0 THEN 'not_applicable' WHEN 1 THEN 'scheduled' WHEN 2 THEN 'passed' END,
    CASE stage_interview_1 WHEN -1 THEN 'failed' WHEN 0 THEN 'not_applicable' WHEN 1 THEN 'scheduled' WHEN 2 THEN 'passed' END,
    CASE stage_interview_2 WHEN -1 THEN 'failed' WHEN 0 THEN 'not_applicable' WHEN 1 THEN 'scheduled' WHEN 2 THEN 'passed' END,
    CASE stage_interview_3 WHEN -1 THEN 'failed' WHEN 0 THEN 'not_applicable' WHEN 1 THEN 'scheduled' WHEN 2 THEN 'passed' END,
    CASE stage_trial WHEN -1 THEN 'failed' WHEN 0 THEN 'not_applicable' WHEN 1 THEN 'scheduled' WHEN 2 THEN 'passed' END,
    trial_effort_minutes, revision, outcome, rejection_reason_enum, rejection_wording,
    vibe_user_to_company_score, vibe_company_to_user_score, interview_key_takeaway,
    offer_details, activity_log, verdict_score, company_score, boilerplate,
    integrity, energy_draw
FROM applications;

DROP TABLE applications;
ALTER TABLE applications_new RENAME TO applications;

COMMIT;
PRAGMA foreign_keys=ON;