CREATE TABLE IF NOT EXISTS applications (
    id TEXT PRIMARY KEY,
    company TEXT NOT NULL,
    company_score INTEGER,
    llm_score INTEGER,
    apply_date DATETIME DEFAULT CURRENT_TIMESTAMP,
    source TEXT,
    resume_version TEXT,
    job_title TEXT,
    job_description TEXT,
    applicants INTEGER,
    cover_letter TEXT,
    response_delay INTEGER,
    initial_response TEXT,
    interview_invite BOOLEAN DEFAULT 0,
    code_challenge BOOLEAN DEFAULT 0,
    first_interview BOOLEAN DEFAULT 0,
    tech_interview BOOLEAN DEFAULT 0,
    declined_referred BOOLEAN DEFAULT 0,
    score INTEGER,
    reasons TEXT,
    job_type TEXT,
    extra_stats TEXT DEFAULT '{}',
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS conversations (
    id TEXT PRIMARY KEY,
    application_id TEXT REFERENCES applications(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    content TEXT NOT NULL,
    model_id TEXT,
    base_url TEXT,
    parent_id TEXT,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS conversation_messages (
    id TEXT PRIMARY KEY,
    conversation_id TEXT REFERENCES conversations(id) ON DELETE CASCADE,
    role TEXT NOT NULL, -- 'user' or 'assistant'
    content TEXT NOT NULL,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);