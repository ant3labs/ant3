-- Device-wide model usage ledger for sliding-window token/request caps.
CREATE TABLE IF NOT EXISTS global_model_usage(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  at INTEGER NOT NULL,
  purpose TEXT NOT NULL,
  tokens INTEGER NOT NULL DEFAULT 0,
  unknown_usage INTEGER NOT NULL DEFAULT 0 CHECK(unknown_usage IN (0,1))
);
CREATE INDEX IF NOT EXISTS global_model_usage_at ON global_model_usage(at,id);
