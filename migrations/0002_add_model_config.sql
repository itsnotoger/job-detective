CREATE TABLE IF NOT EXISTS conversations (
    id TEXT PRIMARY KEY,
    application_id TEXT REFERENCES applications(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    content TEXT NOT NULL,
    model_id TEXT DEFAULT 'claude-3-5-sonnet-20240620',
    base_url TEXT DEFAULT 'https://api.anthropic.com/v1',
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);
