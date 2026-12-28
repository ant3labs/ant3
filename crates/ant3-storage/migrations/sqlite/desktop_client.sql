CREATE TABLE IF NOT EXISTS connection_config (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    mode TEXT NOT NULL CHECK (mode IN ('local', 'external')),
    data_dir TEXT,
    port INTEGER,
    codex_config_dir TEXT,
    model TEXT
);
CREATE TABLE IF NOT EXISTS ant_numbers (
    workspace BLOB NOT NULL,
    instance_id TEXT NOT NULL,
    number INTEGER NOT NULL,
    PRIMARY KEY (workspace, instance_id)
);
CREATE TABLE IF NOT EXISTS thread_reading_positions (
    root_id TEXT PRIMARY KEY NOT NULL,
    row_kind TEXT NOT NULL CHECK (row_kind IN ('request', 'activity', 'result')),
    event_seq INTEGER,
    offset REAL NOT NULL,
    CHECK ((row_kind = 'activity') = (event_seq IS NOT NULL))
);
CREATE TABLE IF NOT EXISTS desktop_preferences (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS workshop_history (
    source TEXT PRIMARY KEY NOT NULL,
    snapshot TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS workshop_outbox (
    id TEXT PRIMARY KEY NOT NULL,
    source TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    title TEXT NOT NULL,
    instructions TEXT NOT NULL,
    error TEXT
);
CREATE TABLE IF NOT EXISTS linked_environments (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    endpoint TEXT UNIQUE NOT NULL,
    token TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS agent_imported_sessions (
    provider_id TEXT NOT NULL,
    source TEXT NOT NULL,
    session_id TEXT NOT NULL,
    project TEXT NOT NULL,
    modified_at INTEGER NOT NULL,
    title TEXT NOT NULL,
    messages TEXT NOT NULL,
    PRIMARY KEY (provider_id, source, session_id)
);
