-- De-scope calibration from jobs (plan 0048 D1/D4): drop `application_id`
-- and its FK from calibration_questions — the Q&A library is global (about
-- the user, not the thread). All rows are preserved (id/question/answer/
-- created_at); the job-delete cascade is removed with the column.
--
-- `application_id` is a child-side FK (REFERENCES applications(id)), which
-- SQLite's ALTER TABLE ... DROP COLUMN handles (SQLite >= 3.35) — the same
-- pattern as 0009 and 0012. The FK definition is removed with the column.
ALTER TABLE calibration_questions DROP COLUMN application_id;
