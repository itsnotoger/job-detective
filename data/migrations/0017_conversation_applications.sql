-- no-transaction
PRAGMA foreign_keys = OFF;
CREATE TABLE conversation_applications (
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    application_id  TEXT NOT NULL REFERENCES applications(id) ON DELETE CASCADE,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (conversation_id, application_id)
);
INSERT OR IGNORE INTO conversation_applications (conversation_id, application_id, created_at)
SELECT id, application_id, created_at FROM conversations WHERE application_id IS NOT NULL;
CREATE INDEX idx_conversation_applications_application_id ON conversation_applications(application_id);
BEGIN;
CREATE TABLE conversations_new (
    id TEXT NOT NULL PRIMARY KEY,
    title TEXT NOT NULL,
    model_id TEXT,
    created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
);
INSERT INTO conversations_new (id, title, model_id, created_at)
    SELECT id, title, model_id, created_at FROM conversations;
DROP TABLE conversations;
ALTER TABLE conversations_new RENAME TO conversations;
COMMIT;
