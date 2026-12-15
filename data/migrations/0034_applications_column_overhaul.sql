-- no-transaction
-- With FK enforcement ON, DROP TABLE applications would silently cascade-delete
-- conversation_applications rows (0017's ON DELETE CASCADE); PRAGMA foreign_keys
-- is a no-op inside sqlx's outer transaction.
-- `outcome` means "last terminal outcome reached", preserved through 'reopened'.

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
    stage_screen              INTEGER CHECK (stage_screen IN (0, 1, 2, -1)),
    stage_interview_1         INTEGER CHECK (stage_interview_1 IN (0, 1, 2, -1)),
    stage_interview_2         INTEGER CHECK (stage_interview_2 IN (0, 1, 2, -1)),
    stage_interview_3         INTEGER CHECK (stage_interview_3 IN (0, 1, 2, -1)),
    stage_trial               INTEGER CHECK (stage_trial IN (0, 1, 2, -1)),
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

DROP TABLE applications;
ALTER TABLE applications_new RENAME TO applications;

COMMIT;
PRAGMA foreign_keys=ON;