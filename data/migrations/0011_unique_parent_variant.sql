-- no-transaction
-- Add UNIQUE (parent_message_id, variant) to conversation_messages.
--
-- Siblings of the same parent must carry distinct variants; the bvcv contract
-- assumes this uniqueness and max_variant+1 is the only runtime guard.
--
-- SQLite has no "ALTER TABLE ... ADD UNIQUE"; the table is rebuilt:
--   CREATE conversation_messages_new -> INSERT SELECT -> DROP -> ALTER TABLE RENAME.
--
-- Self-FK: parent_message_id references the OLD name conversation_messages(id)
-- (the name the table has after RENAME). SQLite does NOT rewrite self-references
-- inside the renamed table's own schema on ALTER TABLE RENAME (verified empirically);
-- a _new reference would dangle.
--
-- `-- no-transaction` is REQUIRED: sqlx wraps each migration in its own txn by default and
-- PRAGMA foreign_keys is a no-op inside a txn, so the DROP below would fail with FK
-- enforcement still ON (live child rows reference the table).
--
-- Document, don't constrain: SQLite's UNIQUE treats NULLs as distinct, so multiple
-- roots (parent_message_id IS NULL) are tolerated by the constraint; single-root is
-- an app invariant enforced by the branch-target guard (a later batch).
PRAGMA foreign_keys=OFF;
BEGIN;

CREATE TABLE conversation_messages_new (
    id TEXT PRIMARY KEY NOT NULL,
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    role TEXT NOT NULL, -- 'user' or 'assistant'
    content TEXT NOT NULL,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    parent_message_id TEXT REFERENCES conversation_messages(id),
    variant INTEGER NOT NULL DEFAULT 1,
    branch_viewed_child_variant INTEGER NOT NULL DEFAULT 1,
    UNIQUE (parent_message_id, variant)
);
INSERT INTO conversation_messages_new (
    id, conversation_id, role, content, created_at, parent_message_id, variant,
    branch_viewed_child_variant
)
SELECT
    id, conversation_id, role, content, created_at, parent_message_id, variant,
    branch_viewed_child_variant
FROM conversation_messages;
    -- aborts loudly if pre-existing duplicates exist — desired
DROP TABLE conversation_messages;
ALTER TABLE conversation_messages_new RENAME TO conversation_messages;
    -- self-FK references the OLD name; resolves after the RENAME (0010 precedent)

-- Indexes die with their tables; recreate the 0002 indexes on the final name.
CREATE INDEX IF NOT EXISTS idx_conversation_messages_conversation_id
    ON conversation_messages(conversation_id);
CREATE INDEX IF NOT EXISTS idx_conversation_messages_created_at
    ON conversation_messages(created_at);

COMMIT;
PRAGMA foreign_keys=ON;
