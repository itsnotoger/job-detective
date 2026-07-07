-- Rename conversation_messages.version to variant for clarity.
-- Uses add-copy-drop since SQLite does not support ALTER TABLE ... RENAME COLUMN.
ALTER TABLE conversation_messages ADD COLUMN variant INTEGER NOT NULL DEFAULT 1;
UPDATE conversation_messages SET variant = version WHERE version IS NOT NULL;
ALTER TABLE conversation_messages DROP COLUMN version;
