-- no-transaction
-- Make identifiers NOT NULL: applications.id, conversations.id,
-- conversation_messages.id, conversation_messages.conversation_id.
--
-- SQLite has no "ALTER COLUMN ... SET NOT NULL"; each table is rebuilt:
--   CREATE <t>_new -> INSERT SELECT -> DROP <t> -> ALTER TABLE RENAME.
-- Parents first so every REFERENCES target exists at CREATE time:
--   applications -> conversations -> conversation_messages.
--
-- Self-FK: conversation_messages_new.parent_message_id references the OLD name
-- conversation_messages(id) (the name the table has after RENAME). SQLite does NOT
-- rewrite self-references inside the renamed table's own schema on ALTER TABLE RENAME
-- (verified empirically); a _new reference would dangle.
--
-- `-- no-transaction` is REQUIRED: sqlx wraps each migration in its own txn by default and
-- PRAGMA foreign_keys is a no-op inside a txn, so the DROPs below would fail with FK
-- enforcement still ON (live child rows reference the tables).
PRAGMA foreign_keys=OFF;
BEGIN;

CREATE TABLE applications_new (
    id TEXT PRIMARY KEY NOT NULL,
    company TEXT NOT NULL,
    company_score INTEGER,
    llm_score INTEGER,
    apply_date DATETIME DEFAULT CURRENT_TIMESTAMP,
    source TEXT,
    resume_version TEXT,
    job_title TEXT,
    job_description TEXT,
    applicants INTEGER,
    cover_letter TEXT,
    response_delay INTEGER,
    initial_response TEXT,
    interview_invite BOOLEAN DEFAULT 0,
    code_challenge BOOLEAN DEFAULT 0,
    first_interview BOOLEAN DEFAULT 0,
    tech_interview BOOLEAN DEFAULT 0,
    declined_referred BOOLEAN DEFAULT 0,
    score INTEGER,
    reasons TEXT,
    job_type TEXT,
    extra_stats TEXT DEFAULT '{}',
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);
INSERT INTO applications_new (
    id, company, company_score, llm_score, apply_date, source, resume_version,
    job_title, job_description, applicants, cover_letter, response_delay,
    initial_response, interview_invite, code_challenge, first_interview,
    tech_interview, declined_referred, score, reasons, job_type, extra_stats, created_at
)
SELECT
    id, company, company_score, llm_score, apply_date, source, resume_version,
    job_title, job_description, applicants, cover_letter, response_delay,
    initial_response, interview_invite, code_challenge, first_interview,
    tech_interview, declined_referred, score, reasons, job_type, extra_stats, created_at
FROM applications;
DROP TABLE applications;
ALTER TABLE applications_new RENAME TO applications;

CREATE TABLE conversations_new (
    id TEXT PRIMARY KEY NOT NULL,
    application_id TEXT REFERENCES applications(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    model_id TEXT,
    base_url TEXT,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);
INSERT INTO conversations_new (id, application_id, title, model_id, base_url, created_at)
SELECT id, application_id, title, model_id, base_url, created_at FROM conversations;
DROP TABLE conversations;
ALTER TABLE conversations_new RENAME TO conversations;

CREATE TABLE conversation_messages_new (
    id TEXT PRIMARY KEY NOT NULL,
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    role TEXT NOT NULL, -- 'user' or 'assistant'
    content TEXT NOT NULL,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    parent_message_id TEXT REFERENCES conversation_messages(id),
    variant INTEGER NOT NULL DEFAULT 1,
    branch_viewed_child_variant INTEGER NOT NULL DEFAULT 1
);
INSERT INTO conversation_messages_new (
    id, conversation_id, role, content, created_at, parent_message_id, variant,
    branch_viewed_child_variant
)
SELECT
    id, conversation_id, role, content, created_at, parent_message_id, variant,
    branch_viewed_child_variant
FROM conversation_messages;
DROP TABLE conversation_messages;
ALTER TABLE conversation_messages_new RENAME TO conversation_messages;

-- Indexes die with their tables; recreate the 0002 indexes on the final name.
CREATE INDEX IF NOT EXISTS idx_conversation_messages_conversation_id
    ON conversation_messages(conversation_id);
CREATE INDEX IF NOT EXISTS idx_conversation_messages_created_at
    ON conversation_messages(created_at);

COMMIT;
PRAGMA foreign_keys=ON;
