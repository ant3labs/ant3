-- Incremental session persistence: a small mutable header row plus immutable
-- sealed event rows. Version 58 removes the legacy single-document sessions
-- table and clears prior runtime state.
CREATE TABLE IF NOT EXISTS session_headers(
  id TEXT PRIMARY KEY,
  revision INTEGER NOT NULL,
  header TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS session_events(
  session_id TEXT NOT NULL REFERENCES session_headers(id) ON DELETE CASCADE,
  idx INTEGER NOT NULL,
  body TEXT NOT NULL,
  PRIMARY KEY(session_id, idx)
);
CREATE INDEX IF NOT EXISTS events_kind_at ON events(kind, at);
