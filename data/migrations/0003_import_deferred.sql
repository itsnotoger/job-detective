CREATE TABLE IF NOT EXISTS import_deferred_rows (
    id              TEXT PRIMARY KEY NOT NULL,
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    created_at      DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    -- NOT NULL: the import digest phase groups deferrals by uncertainty type; a row stating no reason cannot be grouped.
    reason          TEXT NOT NULL,
    payload         TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_import_deferred_rows_conversation_id
    ON import_deferred_rows(conversation_id);