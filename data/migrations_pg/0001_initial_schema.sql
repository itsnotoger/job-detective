CREATE TABLE IF NOT EXISTS applications (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company TEXT NOT NULL,
    company_score INTEGER,
    llm_score INTEGER,
    apply_date TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP,
    source TEXT,
    resume_version TEXT,
    job_title TEXT,
    job_description TEXT,
    applicants INTEGER,
    cover_letter TEXT,
    response_delay INTEGER,
    initial_response TEXT,
    interview_invite BOOLEAN DEFAULT FALSE,
    code_challenge BOOLEAN DEFAULT FALSE,
    first_interview BOOLEAN DEFAULT FALSE,
    tech_interview BOOLEAN DEFAULT FALSE,
    declined_referred BOOLEAN DEFAULT FALSE,
    score INTEGER,
    reasons TEXT,
    job_type TEXT,
    extra_stats JSONB DEFAULT '{}'::jsonb,
    created_at TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS conversations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    application_id UUID REFERENCES applications(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    content TEXT NOT NULL,
    model_id TEXT,
    base_url TEXT,
    parent_id TEXT,
    created_at TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS conversation_messages (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    conversation_id UUID REFERENCES conversations(id) ON DELETE CASCADE,
    role TEXT NOT NULL, -- 'user' or 'assistant'
    content TEXT NOT NULL,
    created_at TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP
);