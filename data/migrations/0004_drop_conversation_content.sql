-- Drop the deprecated `content` column from conversations table.
-- The column was removed from the model and all queries; SQLite requires
-- explicit migration since ALTER TABLE DROP COLUMN is the only way.
ALTER TABLE conversations DROP COLUMN content;
