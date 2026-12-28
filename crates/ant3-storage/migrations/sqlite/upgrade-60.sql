-- Persistent tool-effect ledger. Recovery uses committed entries to reconcile
-- missing receipts and uses the declared policy to decide whether an
-- unresolved dispatch may be retried safely.
CREATE TABLE IF NOT EXISTS tool_effects(
  attempt_id TEXT NOT NULL,
  call_id TEXT NOT NULL,
  tool TEXT NOT NULL,
  effect_policy TEXT NOT NULL,
  effect_key TEXT,
  args_digest TEXT NOT NULL,
  status TEXT NOT NULL,
  result_digest TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY(attempt_id, call_id)
);
CREATE INDEX IF NOT EXISTS tool_effects_status ON tool_effects(status, updated_at);
