CREATE TABLE IF NOT EXISTS user_background (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    content TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL DEFAULT (now())
);
INSERT INTO user_background(id) VALUES(1) ON CONFLICT(id) DO NOTHING;
