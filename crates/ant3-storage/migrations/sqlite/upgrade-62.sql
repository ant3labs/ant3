-- Per-Run execution configuration snapshots and bounded checkpoint samples.
CREATE TABLE IF NOT EXISTS run_configs(
  run_id TEXT PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE,
  captured_at INTEGER NOT NULL,
  digest TEXT NOT NULL,
  body TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS checkpoint_samples(
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  at INTEGER NOT NULL,
  duration_ms INTEGER NOT NULL,
  bytes INTEGER NOT NULL
);
