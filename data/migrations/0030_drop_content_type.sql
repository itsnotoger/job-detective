-- Drop the dead `content_type` column from conversation_messages.
-- Per-row node-kind discriminator with a strict 1:1 functional
-- dependency on `role` across all live rows — it carries zero
-- information beyond role, and no backend site branches on it.
ALTER TABLE conversation_messages DROP COLUMN content_type;
