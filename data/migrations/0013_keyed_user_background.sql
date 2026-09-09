-- Rebuild user_background as a keyed table so a test can structurally
-- never clobber the real (default) background. The current single row
-- (id = 1) is carried over to key = 'default'.
CREATE TABLE user_background_new (
    key        TEXT PRIMARY KEY NOT NULL,
    content    TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);
INSERT INTO user_background_new (key, content, updated_at)
    SELECT 'default', content, updated_at FROM user_background;
DROP TABLE user_background;
ALTER TABLE user_background_new RENAME TO user_background;
