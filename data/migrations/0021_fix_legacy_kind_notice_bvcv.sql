-- Fix stale branch_viewed_child_variant on legacy kind-notice synthetic Ns.
--
-- DD3 (plan 0102) introduced the branch-point discriminator in
-- walk_selected_path: a synthetic N is a branch point iff
-- run_id = 'r_' || parent.id AND the parent's role is 'user' (a kind-notice N).
-- DD3 also added a chat.rs post-op that stamps bvcv = 1 on the kind-notice N
-- for NEW conversations.
--
-- Conversations created after DD1 (which stamped run_id = 'r_' || U.id onto
-- the kind notice) but before DD3 have a kind-notice N whose stored
-- branch_viewed_child_variant is still 0 — stale under the old contract,
-- where the N was not a branch point. DD3's discriminator now classifies that
-- N as a branch point, and walk_selected_path reads the stored bvcv = 0 as
-- "view child variant 0", finds no such child, and errors.
--
-- Set bvcv = 1 (the only child's variant) on exactly those rows. Idempotent:
-- once bvcv = 1 the WHERE clause no longer matches.

UPDATE conversation_messages AS n
SET branch_viewed_child_variant = 1
WHERE n.role = 'synthetic'
  AND n.branch_viewed_child_variant = 0
  AND EXISTS (
    SELECT 1 FROM conversation_messages AS u
    WHERE u.id = n.parent_message_id
      AND u.role = 'user'
      AND n.run_id = 'r_' || u.id
  );
