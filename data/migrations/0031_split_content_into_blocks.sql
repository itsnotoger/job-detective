-- Plan 0087 inc 2: two-tier content model. Split each message's `content`
-- JSON array into `content_blocks` (one row per block — the close-to-wire
-- tier), then drop the column.
--
-- Backfill (per the spec in .plans/0087_content-type-column.md):
--   position   = the block's original JSON array index (json_each key)
--   content_type = the block's `type` field
--   payload    = the block's main content as a bare JSON value
--                (text/reasoning: the text as a JSON string;
--                 tool_use: input; tool_result: content)
--   meta       = protocol scaffolding as a JSON object
--                (text: {}; reasoning: {"signature":...} when present, else {};
--                 tool_use: {"id":...,"name":...}; tool_result: {"tool_use_id":...})
--   is_error   = tool_result status (0/1); NULL where the original block
--                carried no is_error key (66 legacy tool_result blocks) —
--                preserved so reassembly matches the original exactly
--   id         = surrogate uuid v4, generated the same way message ids are;
--                the pairing FK targets this, not the wire tool_use_id
--                (wire ids are not unique across rows)
--
-- Pairing: each tool_result block references the tool_use block in its
-- parent C row (the single R child of that C row) whose wire id matches
-- the result's tool_use_id. Wire ids are unique within a row (verified),
-- so the in-scope match is unambiguous; a duplicate would fail this
-- UPDATE loudly (no LIMIT). Unmatched results stay NULL (none live) and
-- surplus uses in paused C rows stay un-referenced (legal).
--
-- Verified on a copy of the live DB before dropping `content`
-- (2026-11-26): 4669 blocks — text 1443 / tool_use 1109 / reasoning 1064 /
-- tool_result 1053 (mix identical to the source content arrays); 0 orphan
-- results, 0 out-of-scope references; pairing parity holds (1054 uses in
-- C rows with an R child = 1053 referenced + 1 unpaired mid-round use;
-- 55 further uses sit in C rows with no R child); round-trip
-- regroup+reassemble exact for all 4669 blocks as JSON values.

CREATE TABLE content_blocks (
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

INSERT INTO content_blocks (id, message_id, position, content_type, payload, meta, is_error)
SELECT
  lower(hex(randomblob(4))) || '-' ||
    lower(hex(randomblob(2))) || '-' ||
    '4' || substr(lower(hex(randomblob(2))), 2) || '-' ||
    substr('89ab', 1 + abs(random()) % 4, 1) || substr(lower(hex(randomblob(2))), 2) || '-' ||
    lower(hex(randomblob(6))),
  m.id,
  CAST(je.key AS INTEGER),
  je.value->>'type',
  -- `->` (not json_extract / ->>): payload must be bare JSON *text* — the
  -- arrow form keeps string values JSON-quoted, which json_extract would
  -- collapse to bare SQL text (round-trip would not match).
  CASE je.value->>'type'
    WHEN 'text'        THEN je.value->'text'
    WHEN 'reasoning'   THEN je.value->'text'
    WHEN 'tool_use'    THEN je.value->'input'
    WHEN 'tool_result' THEN je.value->'content'
  END,
  CASE je.value->>'type'
    WHEN 'text'        THEN '{}'
    WHEN 'reasoning'   THEN CASE WHEN je.value->>'signature' IS NULL THEN '{}' ELSE json_object('signature', je.value->>'signature') END
    WHEN 'tool_use'    THEN json_object('id', je.value->>'id', 'name', je.value->>'name')
    WHEN 'tool_result' THEN json_object('tool_use_id', je.value->>'tool_use_id')
  END,
  CASE WHEN je.value->>'type' = 'tool_result' THEN json_extract(je.value, '$.is_error') ELSE NULL END
FROM conversation_messages m, json_each(m.content) AS je;

UPDATE content_blocks
SET references_tool_use_block_id = (
  SELECT u.id
  FROM content_blocks u
  WHERE u.content_type = 'tool_use'
    AND u.message_id = (
      SELECT c.parent_message_id FROM conversation_messages c WHERE c.id = content_blocks.message_id
    )
    AND json_extract(u.meta, '$.id') = json_extract(content_blocks.meta, '$.tool_use_id')
)
WHERE content_type = 'tool_result';

ALTER TABLE conversation_messages DROP COLUMN content;
