-- Add tree-based message versioning columns.
-- parent_message_id: FK to the message this one branched from (NULL for root).
-- sibling_order: ordering among children of the same parent.
-- version: display version number (1=original, 2=first retry, etc.).
-- selected_path: JSON array of message IDs on the active traversal path.

ALTER TABLE conversation_messages ADD COLUMN parent_message_id TEXT REFERENCES conversation_messages(id);
ALTER TABLE conversation_messages ADD COLUMN sibling_order INTEGER NOT NULL DEFAULT 0;
ALTER TABLE conversation_messages ADD COLUMN version INTEGER NOT NULL DEFAULT 1;
ALTER TABLE conversations ADD COLUMN selected_path TEXT NOT NULL DEFAULT '[]';

-- Backfill existing messages into a linear chain:
-- each message points to the previous one (by rowid order).
UPDATE conversation_messages
SET parent_message_id = (
    SELECT m2.id FROM conversation_messages m2
    WHERE m2.conversation_id = conversation_messages.conversation_id
      AND m2.rowid < conversation_messages.rowid
    ORDER BY m2.rowid DESC LIMIT 1
)
WHERE parent_message_id IS NULL;
