-- Remove deprecated columns from conversations table.
-- Navigation state is now derived from branch_viewed_child_variant tree walk.
-- parent_id was never wired up — forking uses URL path params instead.
ALTER TABLE conversations DROP COLUMN selected_path;
ALTER TABLE conversations DROP COLUMN parent_id;
