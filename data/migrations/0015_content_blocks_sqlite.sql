-- Content blocks (plan 0041 keystone): a conversation message's `content`
-- becomes ALWAYS a canonical JSON content-block array, with an explicit
-- `content_type` discriminator naming the node's kind ("text" / "tool_use" /
-- "tool_result"). No new role values; roles stay "user" / "assistant". The
-- discriminator is validated in code, not by a CHECK constraint.
--
-- Backfill: wrap every existing plain-text row into a single Text block so
-- the whole column is uniformly block-shaped after this migration.
-- `json_object` JSON-encodes the text value (escaping newlines/quotes), and
-- `json_array` wraps the single block. `json(content)` cannot be used here —
-- it requires its argument to already be valid JSON and throws otherwise.
ALTER TABLE conversation_messages ADD COLUMN content_type TEXT NOT NULL DEFAULT 'text';
UPDATE conversation_messages SET content = json_array(json_object('type', 'text', 'text', content));
