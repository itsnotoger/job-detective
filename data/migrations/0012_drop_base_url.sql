-- Drop the dead `base_url` column from conversations.
-- Written by the chat INSERT (state.api_url — already available in
-- env/config), never read by any handler, query, or migration.
ALTER TABLE conversations DROP COLUMN base_url;
