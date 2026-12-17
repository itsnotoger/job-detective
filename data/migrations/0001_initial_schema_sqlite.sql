CREATE TABLE IF NOT EXISTS "applications" (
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

    action_state              TEXT NOT NULL CHECK (action_state IN ('to_apply', 'our_turn', 'their_turn', 'closed', 'reopened')),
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

CREATE TABLE IF NOT EXISTS "conversations" (
    id TEXT NOT NULL PRIMARY KEY,
    title TEXT NOT NULL,
    model_id TEXT,
    created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
, kind TEXT NOT NULL DEFAULT 'chat' CHECK (kind IN ('chat','insight')), revision INTEGER NOT NULL DEFAULT 0, last_seen_revision INTEGER NOT NULL DEFAULT 0, updated_at DATETIME NOT NULL DEFAULT '1970-01-01 00:00:00');

CREATE TABLE IF NOT EXISTS "conversation_messages" (
    id TEXT PRIMARY KEY NOT NULL,
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    parent_message_id TEXT REFERENCES conversation_messages(id),
    variant INTEGER NOT NULL DEFAULT 1,
    branch_viewed_child_variant INTEGER NOT NULL DEFAULT 1,
    run_id TEXT CHECK (run_id IS NULL OR run_id GLOB 'r_*'),
    stop_reason TEXT DEFAULT 'end_turn', provisional BOOLEAN NOT NULL DEFAULT 0, source_variant INTEGER NULL, revision INTEGER NOT NULL DEFAULT 0, last_seen_revision INTEGER NOT NULL DEFAULT 0,
    UNIQUE (parent_message_id, variant),
    CHECK (
        (role = 'assistant'
            AND stop_reason IS NOT NULL
            AND stop_reason IN (
                'end_turn', 'max_tokens', 'stop_sequence', 'tool_use', 'refusal',
                'stop', 'length', 'tool_calls', 'function_call', 'content_filter'
            ))
        OR
        (role <> 'assistant' AND stop_reason IS NULL)
    )
);

CREATE TABLE IF NOT EXISTS "user_background" (
    key        TEXT PRIMARY KEY NOT NULL,
    content    TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
, draft TEXT, draft_model TEXT, derived_from_model TEXT, derived_at TEXT);

CREATE TABLE IF NOT EXISTS calibration_questions (
    id             TEXT PRIMARY KEY NOT NULL,
    question       TEXT NOT NULL,
    answer         TEXT NOT NULL,
    created_at     TEXT NOT NULL DEFAULT (datetime('now'))
, background_included BOOLEAN NOT NULL DEFAULT 0, created_by TEXT, origin_conversation_id TEXT REFERENCES conversations(id) ON DELETE SET NULL, origin_message_id TEXT REFERENCES conversation_messages(id) ON DELETE SET NULL);

CREATE TABLE IF NOT EXISTS content_blocks (
  id                         TEXT PRIMARY KEY,
  message_id                 TEXT NOT NULL REFERENCES conversation_messages(id) ON DELETE CASCADE,
  position                   INTEGER NOT NULL,
  content_type               TEXT NOT NULL CHECK (content_type IN ('text','reasoning','tool_use','tool_result')),
  payload                    TEXT NOT NULL,
  meta                       TEXT NOT NULL,
  is_error                   BOOLEAN,
  references_tool_use_block_id TEXT REFERENCES content_blocks(id) ON DELETE CASCADE,
  UNIQUE (message_id, position),
  CHECK (references_tool_use_block_id IS NULL OR content_type = 'tool_result'),
  CHECK (is_error IS NULL OR content_type = 'tool_result')
);

CREATE TABLE IF NOT EXISTS conversation_applications (
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    application_id  TEXT NOT NULL REFERENCES applications(id) ON DELETE CASCADE,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (conversation_id, application_id)
);

CREATE INDEX IF NOT EXISTS idx_conversation_applications_application_id ON conversation_applications(application_id);

CREATE INDEX IF NOT EXISTS idx_conversation_messages_conversation_id
    ON conversation_messages(conversation_id);

CREATE INDEX IF NOT EXISTS idx_conversation_messages_created_at
    ON conversation_messages(created_at);

INSERT OR IGNORE INTO user_background(key, content) VALUES('default','');
