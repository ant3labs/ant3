-- Manifest-declared plugin storage domains and host-approved read-only views.
CREATE TABLE IF NOT EXISTS plugin_domain_registry (
    plugin_id TEXT NOT NULL,
    domain TEXT NOT NULL,
    table_name TEXT NOT NULL UNIQUE,
    scope TEXT NOT NULL CHECK (scope IN ('device', 'workshop')),
    schema_version INTEGER NOT NULL CHECK (schema_version >= 1),
    schema_hash TEXT NOT NULL,
    schema_json TEXT NOT NULL CHECK (json_valid(schema_json)),
    record_count INTEGER NOT NULL DEFAULT 0 CHECK (record_count >= 0),
    data_bytes INTEGER NOT NULL DEFAULT 0 CHECK (data_bytes >= 0),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (plugin_id, domain)
);

CREATE TABLE IF NOT EXISTS plugin_domain_views (
    reader_plugin_id TEXT NOT NULL,
    view_name TEXT NOT NULL,
    owner_plugin_id TEXT NOT NULL,
    domain TEXT NOT NULL,
    columns_json TEXT NOT NULL CHECK (json_valid(columns_json)),
    created_at INTEGER NOT NULL,
    PRIMARY KEY (reader_plugin_id, view_name)
);

CREATE INDEX IF NOT EXISTS plugin_domain_views_owner
    ON plugin_domain_views(owner_plugin_id, domain);
