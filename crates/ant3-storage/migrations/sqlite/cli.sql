-- Local CLI/server coordination and presentation preferences.
CREATE TABLE IF NOT EXISTS cli_server(
    id INTEGER PRIMARY KEY CHECK(id=1),
    generation TEXT NOT NULL,
    port INTEGER NOT NULL,
    request TEXT,
    version TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS cli_preferences(
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
