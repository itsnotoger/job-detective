-- Marker foundation (plan 0111 Inc 2, D4): adds three columns to
-- `conversations` for the unseen-response markers and the sidebar sort.
--
--   revision             — bumped `revision = revision + 1` in every
--                          content-commit transaction (from Inc 3 on)
--   last_seen_revision   — set `:= revision` in the view-GET transaction
--                          (from Inc 3 on)
--   updated_at           — last content activity, `datetime('now')`
--                          convention (wall clock, sorting only)
--
-- The columns are DORMANT until Inc 3: nothing reads or writes them yet, and
-- `GET /conversations` is untouched.
--
-- The two INTEGER counters use the exact 0018 pattern (`revision` on
-- applications): DEFAULT 0 means "no commits yet" / "never viewed", so 0 = 0
-- leaves existing rows without an unseen dot and no counter backfill is
-- needed — the defaults ARE the initial states.
--
-- `updated_at` is added with a constant placeholder default because SQLite's
-- `ALTER TABLE ... ADD COLUMN` cannot take an expression default like
-- `(datetime('now'))` (the 0018/0019 constant-default pattern). The UPDATE
-- below backfills every existing row in the same migration with the same
-- last-activity derivation `job_links.rs` already uses (plan 0042 D4): the
-- conversation's MAX message `created_at`, falling back to the conversation's
-- own `created_at` for message-less rows. The placeholder (the Unix epoch) is
-- therefore never observed.
ALTER TABLE conversations ADD COLUMN revision INTEGER NOT NULL DEFAULT 0;
ALTER TABLE conversations ADD COLUMN last_seen_revision INTEGER NOT NULL DEFAULT 0;
ALTER TABLE conversations ADD COLUMN updated_at DATETIME NOT NULL DEFAULT '1970-01-01 00:00:00';
UPDATE conversations
SET updated_at = COALESCE(
    (SELECT MAX(created_at) FROM conversation_messages WHERE conversation_messages.conversation_id = conversations.id),
    conversations.created_at
);
