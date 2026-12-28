-- Incremental session persistence. Session headers keep the revision and
-- non-history fields; immutable sealed events are appended as separate rows.
-- Existing rows in sessions remain readable and migrate on their first save.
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
-- Support terminal stream-event retention without scanning the whole ledger.
CREATE INDEX IF NOT EXISTS events_kind_at ON events(kind, at);
