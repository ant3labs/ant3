-- Device identity and sharing state. The link crate owns protocol behavior,
-- while Storage owns these tables and their schema history.
CREATE TABLE IF NOT EXISTS identity(
    id INTEGER PRIMARY KEY CHECK(id=1),
    host_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS pairing_links(
    id TEXT PRIMARY KEY NOT NULL,
    secret_hash TEXT UNIQUE NOT NULL,
    expires_at INTEGER NOT NULL,
    label TEXT,
    permissions INTEGER NOT NULL,
    url TEXT
);
CREATE TABLE IF NOT EXISTS paired_clients(
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    secret_hash TEXT UNIQUE NOT NULL,
    expires_at INTEGER NOT NULL,
    permissions INTEGER NOT NULL,
    last_seen INTEGER,
    device_type TEXT
);
CREATE TABLE IF NOT EXISTS route_identity(
    id INTEGER PRIMARY KEY CHECK(id=1),
    seed BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS linked_environments(
    id TEXT PRIMARY KEY,
    route_catalog TEXT
);
