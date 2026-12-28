-- Distinguish operator pauses from daemon shutdown draining. Existing pauses
-- keep the operator meaning.
ALTER TABLE run_pauses ADD COLUMN reason TEXT NOT NULL DEFAULT 'operator';
