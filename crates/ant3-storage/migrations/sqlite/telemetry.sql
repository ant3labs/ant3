CREATE TABLE IF NOT EXISTS otel_export(
    id INTEGER PRIMARY KEY CHECK(id IN (0,1)),
    enabled INTEGER NOT NULL DEFAULT 0,
    endpoints TEXT NOT NULL,
    ca_pem TEXT NOT NULL,
    ingest_key TEXT NOT NULL,
    enabled_at INTEGER NOT NULL,
    last_seq INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS execution_events_by_run ON events(subject,seq);
CREATE INDEX IF NOT EXISTS otel_settlements ON events(seq) WHERE kind='run.settled';
