-- Built-in plugin activation state and managed external MCP connections.
CREATE TABLE IF NOT EXISTS builtin_plugin_states(
    id TEXT PRIMARY KEY,
    enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
    updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS mcp_connections(
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    transport TEXT NOT NULL CHECK(transport IN ('http','stdio')),
    config TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
