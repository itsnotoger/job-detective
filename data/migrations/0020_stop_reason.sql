-- no-transaction
-- Add the nullable `stop_reason` column to conversation_messages (plan 0099 D13,
-- O5 token-limit resume) and apply the role-based CHECK constraint.
--
-- The column stores the RAW provider stop/finish reason string (a faithful
-- union of every Anthropic stop_reason and OpenAI finish_reason value), so the
-- DB records exactly what the provider said. It is a property of LLM assistant
-- turns ONLY, so:
--   * assistant rows are non-NULL and one of the known provider values;
--   * non-assistant rows (user / tool_use / tool_result / synthetic) are NULL.
--
-- Column shape (user preference — avoid NULLs on the LLM-turn rows / allow
-- lazy filling): `stop_reason TEXT DEFAULT 'end_turn'`. The DEFAULT lets a
-- future assistant row be lazily left unfilled (it fills 'end_turn', the
-- normal-completion reason); the CHECK below then prevents an assistant row
-- from ever being lazily left NULL. Non-assistant rows must be written with an
-- explicit NULL (the DEFAULT would otherwise hand them 'end_turn' and trip the
-- CHECK), which the backend insert path does.
--
-- Backfill: pre-0099 assistant rows completed normally -> 'end_turn'; pre-0099
-- non-assistant rows stay NULL (a stop reason is a property of the LLM turn
-- only).
--
-- SQLite has no "ALTER TABLE ... ADD CONSTRAINT", so the role-based CHECK is
-- added by rebuilding the table (the 0011 pattern):
--   CREATE conversation_messages_new -> INSERT SELECT (with the backfill) ->
--   DROP -> ALTER TABLE RENAME.
--
-- Self-FK: parent_message_id references the OLD name conversation_messages(id)
-- (the name the table has after RENAME). SQLite does NOT rewrite self-references
-- inside the renamed table's own schema on ALTER TABLE RENAME; a _new reference
-- would dangle.
--
-- `-- no-transaction` is REQUIRED: sqlx wraps each migration in its own txn by
-- default and PRAGMA foreign_keys is a no-op inside a txn, so the DROP below
-- would fail with FK enforcement still ON (live child rows reference the table).
PRAGMA foreign_keys=OFF;
BEGIN;

CREATE TABLE conversation_messages_new (
    id TEXT PRIMARY KEY NOT NULL,
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    content TEXT NOT NULL,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    parent_message_id TEXT REFERENCES conversation_messages(id),
    variant INTEGER NOT NULL DEFAULT 1,
    branch_viewed_child_variant INTEGER NOT NULL DEFAULT 1,
    content_type TEXT NOT NULL DEFAULT 'text',
    run_id TEXT CHECK (run_id IS NULL OR run_id GLOB 'r_*'),
    -- The raw provider stop/finish reason (assistant turns only). Non-NULL and
    -- a known value on assistant rows; NULL on every other role.
    stop_reason TEXT DEFAULT 'end_turn',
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

INSERT INTO conversation_messages_new (
    id, conversation_id, role, content, created_at, parent_message_id, variant,
    branch_viewed_child_variant, content_type, run_id, stop_reason
)
SELECT
    id, conversation_id, role, content, created_at, parent_message_id, variant,
    branch_viewed_child_variant, content_type, run_id,
    -- Backfill: assistant rows completed normally -> 'end_turn'; every other
    -- role stays NULL (a stop reason is a property of the LLM turn only).
    CASE WHEN role = 'assistant' THEN 'end_turn' ELSE NULL END
FROM conversation_messages;

DROP TABLE conversation_messages;
ALTER TABLE conversation_messages_new RENAME TO conversation_messages;
    -- self-FK references the OLD name; resolves after the RENAME (0010/0011 precedent)

-- Indexes die with their tables; recreate the 0002 indexes on the final name.
CREATE INDEX IF NOT EXISTS idx_conversation_messages_conversation_id
    ON conversation_messages(conversation_id);
CREATE INDEX IF NOT EXISTS idx_conversation_messages_created_at
    ON conversation_messages(created_at);

COMMIT;
PRAGMA foreign_keys=ON;
