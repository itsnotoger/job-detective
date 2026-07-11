-- Add branch_viewed_child_variant column to track which child variant is viewed at each branching point.
-- Each message that has children stores which of its children is currently viewed.
-- Default 1 = first child is the viewed variant.
ALTER TABLE conversation_messages ADD COLUMN branch_viewed_child_variant INTEGER NOT NULL DEFAULT 1;
