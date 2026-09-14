-- 0016: the run as unit of operation (plan 0050, increment 2).
-- (a) role split: content_type is today's discriminator; after this, role and
--     content_type agree on the tool pair.
-- (b) run_id column: 'r_' || head id on every run member, NULL on U nodes.
-- (c) variant zeroing (U nodes + run-internal members; heads keep 1..M) and
--     bvcv zeroing (all non-U rows; U rows keep the viewed head variant).
-- (d) run_id backfill: heads = non-user nodes whose parent is a role=user node;
--     propagate down the chain, never across a U node.

-- (a) role split
UPDATE conversation_messages
SET role = 'tool_use'
WHERE role = 'assistant' AND content_type = 'tool_use';

UPDATE conversation_messages
SET role = 'tool_result'
WHERE role = 'user' AND content_type = 'tool_result';

-- (b) run_id column
ALTER TABLE conversation_messages
ADD COLUMN run_id TEXT CHECK (run_id IS NULL OR run_id GLOB 'r_*');

-- (c1) variant zeroing: rows whose parent is not a role=user node
--      (root U via NULL parent + all run-internal members; heads excluded)
UPDATE conversation_messages AS cm
SET variant = 0
WHERE NOT EXISTS (
    SELECT 1
    FROM conversation_messages AS p
    WHERE p.id = cm.parent_message_id AND p.role = 'user'
);

-- (c2) bvcv zeroing: all non-user rows (after (a), role='user' is exactly U)
UPDATE conversation_messages
SET branch_viewed_child_variant = 0
WHERE role <> 'user';

-- (d) run_id backfill via recursive CTE.
--     Base: heads (non-user node whose parent is a role=user node).
--     Recurse: children of run members — excluding role='user', because the
--     run's final member's child is the NEXT turn's U node, which must stay NULL.
WITH RECURSIVE run_members(id, run_id) AS (
    SELECT cm.id, 'r_' || cm.id
    FROM conversation_messages AS cm
    JOIN conversation_messages AS p ON p.id = cm.parent_message_id
    WHERE p.role = 'user' AND cm.role <> 'user'
    UNION ALL
    SELECT cm.id, rm.run_id
    FROM conversation_messages AS cm
    JOIN run_members AS rm ON rm.id = cm.parent_message_id
    WHERE cm.role <> 'user'
)
UPDATE conversation_messages
SET run_id = (SELECT rm.run_id FROM run_members AS rm WHERE rm.id = conversation_messages.id);
