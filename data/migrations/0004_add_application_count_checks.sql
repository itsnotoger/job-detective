-- no-transaction
-- 0171: add CHECK (col >= 0) to the five applications integer count columns
-- (applicants, commute_minutes, prep_time_minutes, trial_effort_minutes,
-- nudge_count), so negative values hit the database CHECK wall as the
-- import_application description claims. SQLite cannot ALTER TABLE ADD
-- CONSTRAINT, so the standard table rebuild is required. The leading
-- "-- no-transaction" header makes sqlx run this script in autocommit mode,
-- which is what allows PRAGMA foreign_keys = OFF to take effect (it is a
-- no-op inside a transaction). With FK enforcement off, the implicit
-- DELETE FROM in DROP TABLE does not cascade: conversation_applications'
-- application_id REFERENCES applications(id) ON DELETE CASCADE would
-- otherwise wipe every link row. Child REFERENCES clauses resolve by name
-- and re-bind to the rebuilt table after the rename. A CHECK expression
-- evaluating to NULL passes in SQLite, so NULL counts remain allowed.
PRAGMA foreign_keys = OFF;

BEGIN;

CREATE TABLE "applications_0004_new" (
    id                      TEXT PRIMARY KEY NOT NULL,
    company_name             TEXT NOT NULL,
    company_size             TEXT CHECK (company_size IN ('1-10', '11-50', '51-250', '251-1000', '1000+', 'unknown')),
    applicants               INTEGER CHECK (applicants >= 0),
    industry                 TEXT,
    job_title               TEXT NOT NULL,
    normalized_role          TEXT,
    seniority                TEXT CHECK (seniority IN ('entry', 'mid', 'senior', 'lead_mgmt', 'general')),
    work_arrangement         TEXT CHECK (work_arrangement IN ('onsite', 'hybrid', 'remote')),
    location                 TEXT,
    commute_minutes          INTEGER CHECK (commute_minutes >= 0),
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
    prep_time_minutes         INTEGER CHECK (prep_time_minutes >= 0),

    action_state              TEXT NOT NULL CHECK (action_state IN ('to_apply', 'our_turn', 'their_turn', 'closed', 'reopened')),
    next_action               TEXT,
    nudge_count               INTEGER CHECK (nudge_count >= 0),
    date_last_nudge           TEXT,
    stage_screen              TEXT CHECK (stage_screen IN ('not_applicable', 'scheduled', 'passed', 'failed')),
    stage_interview_1         TEXT CHECK (stage_interview_1 IN ('not_applicable', 'scheduled', 'passed', 'failed')),
    stage_interview_2         TEXT CHECK (stage_interview_2 IN ('not_applicable', 'scheduled', 'passed', 'failed')),
    stage_interview_3         TEXT CHECK (stage_interview_3 IN ('not_applicable', 'scheduled', 'passed', 'failed')),
    stage_trial               TEXT CHECK (stage_trial IN ('not_applicable', 'scheduled', 'passed', 'failed')),
    trial_effort_minutes      INTEGER CHECK (trial_effort_minutes >= 0),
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

INSERT INTO "applications_0004_new" (id, company_name, company_size, applicants, industry, job_title, normalized_role, seniority, work_arrangement, location, commute_minutes, employment_type, compensation_listed, job_description_text, job_posting_url, date_posted, date_applied, date_first_response, date_last_activity, created_at, discovery_source, application_method, referral_contact, resume_version, cover_letter_type, work_sample_sent, prep_time_minutes, action_state, next_action, nudge_count, date_last_nudge, stage_screen, stage_interview_1, stage_interview_2, stage_interview_3, stage_trial, trial_effort_minutes, revision, outcome, rejection_reason_enum, rejection_wording, vibe_user_to_company_score, vibe_company_to_user_score, interview_key_takeaway, offer_details, activity_log, verdict_score, company_score, boilerplate, integrity, energy_draw)
    SELECT id, company_name, company_size, applicants, industry, job_title, normalized_role, seniority, work_arrangement, location, commute_minutes, employment_type, compensation_listed, job_description_text, job_posting_url, date_posted, date_applied, date_first_response, date_last_activity, created_at, discovery_source, application_method, referral_contact, resume_version, cover_letter_type, work_sample_sent, prep_time_minutes, action_state, next_action, nudge_count, date_last_nudge, stage_screen, stage_interview_1, stage_interview_2, stage_interview_3, stage_trial, trial_effort_minutes, revision, outcome, rejection_reason_enum, rejection_wording, vibe_user_to_company_score, vibe_company_to_user_score, interview_key_takeaway, offer_details, activity_log, verdict_score, company_score, boilerplate, integrity, energy_draw
    FROM "applications";

DROP TABLE "applications";

ALTER TABLE "applications_0004_new" RENAME TO "applications";

COMMIT;

PRAGMA foreign_keys = ON;