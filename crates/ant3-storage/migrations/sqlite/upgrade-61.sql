-- Per-Run cumulative usage and an event lookup index for the stall watchdog.
CREATE TABLE IF NOT EXISTS run_usage(
  run_id TEXT PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE,
  rounds INTEGER NOT NULL DEFAULT 0,
  tool_calls INTEGER NOT NULL DEFAULT 0,
  tokens INTEGER NOT NULL DEFAULT 0,
  soft_notified INTEGER NOT NULL DEFAULT 0,
  updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS events_subject_at ON events(subject, at);
