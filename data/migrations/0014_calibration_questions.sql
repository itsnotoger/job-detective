-- Calibration Q&A storage (plan 0036): recorded question + answer pairs,
-- optionally tied to a job (application). A NULL application_id means the
-- question is global (not tied to a job). Deleting a job cascades to its
-- recorded Q&A, matching conversations.application_id.
CREATE TABLE calibration_questions (
    id             TEXT PRIMARY KEY NOT NULL,
    application_id TEXT REFERENCES applications(id) ON DELETE CASCADE,
    question       TEXT NOT NULL,
    answer         TEXT NOT NULL,
    created_at     TEXT NOT NULL DEFAULT (datetime('now'))
);
