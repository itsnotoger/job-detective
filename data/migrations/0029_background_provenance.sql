-- Background provenance (plan 0128 Inc 2 — D2 + D3): make the derive-to-save
-- flow trackable — which model wrote the saved background, which recorded
-- answers it reflects, and a durable pending draft.
--
-- D3 — user_background gains four nullable, no-default provenance columns:
--   draft              — the pending derived draft (now DB-backed; was
--                        in-memory frontend state; the D4/D5 lifecycle)
--   draft_model        — the model that produced the pending draft
--   derived_from_model — the model that wrote the current SAVED content
--                        (NULL = hand-written; D6)
--   derived_at         — when the current saved content was derived
-- All nullable with NO defaults (the close-to-wire "no accidental defaults"
-- rule): a row with none of them set is a plain hand-written background.
-- Inc 3/4 consume these; Inc 2 only adds them.
ALTER TABLE user_background ADD COLUMN draft TEXT;
ALTER TABLE user_background ADD COLUMN draft_model TEXT;
ALTER TABLE user_background ADD COLUMN derived_from_model TEXT;
ALTER TABLE user_background ADD COLUMN derived_at TEXT;
--
-- D2 — calibration_questions.derived -> background_included. Inc 2 does the
-- rename, and moves the derive flag write and the ask_calibration gate
-- (`WHERE background_included = 0`) to the new name — behavior-
-- preserving: the column still carries the old one-way "a derive ran over
-- this row" ratchet value. The new meaning — "this question's answer is
-- included in the currently saved background", a snapshot of the saved text
-- rewritten wholesale on every save — arrives with Inc 4's save-time
-- inclusion pass (D1). DEFAULT 0 stays (airtight: a freshly recorded answer
-- is, by definition, not in the already-saved background). RENAME COLUMN
-- (SQLite >= 3.25.0; the provisioner bundles a modern SQLite) preserves the
-- column's NOT NULL + DEFAULT 0 attributes.
ALTER TABLE calibration_questions RENAME COLUMN derived TO background_included;
