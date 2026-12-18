-- no-transaction
-- 0164: expand conversations.kind CHECK with 'import' and 'onboarding'.
-- SQLite cannot ALTER a CHECK constraint, so the standard table rebuild is
-- required. The table definition mirrors 0001 exactly except for the CHECK list.
-- The leading "-- no-transaction" header makes sqlx 0.9 run this script in
-- autocommit mode, which is what allows PRAGMA foreign_keys = OFF to take
-- effect (it is a no-op inside a transaction). With FK enforcement off, the
-- implicit DELETE FROM that DROP TABLE performs does not cascade into the
-- child tables (conversation_messages, conversation_applications,
-- calibration_questions); their REFERENCES conversations(id) clauses resolve
-- by name and re-bind to the rebuilt table after the rename.
PRAGMA foreign_keys = OFF;

BEGIN;

CREATE TABLE "conversations_0002_new" (
    id TEXT NOT NULL PRIMARY KEY,
    title TEXT NOT NULL,
    model_id TEXT,
    created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
, kind TEXT NOT NULL DEFAULT 'chat' CHECK (kind IN ('chat','insight','import','onboarding')), revision INTEGER NOT NULL DEFAULT 0, last_seen_revision INTEGER NOT NULL DEFAULT 0, updated_at DATETIME NOT NULL DEFAULT '1970-01-01 00:00:00');

INSERT INTO "conversations_0002_new" (id, title, model_id, created_at, kind, revision, last_seen_revision, updated_at)
    SELECT id, title, model_id, created_at, kind, revision, last_seen_revision, updated_at
    FROM "conversations";

DROP TABLE "conversations";

ALTER TABLE "conversations_0002_new" RENAME TO "conversations";

COMMIT;

PRAGMA foreign_keys = ON;