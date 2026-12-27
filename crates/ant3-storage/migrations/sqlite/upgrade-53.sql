-- Generic settings contributed by plugins.
CREATE TABLE IF NOT EXISTS plugin_config(
    plugin_id TEXT NOT NULL,
    section_id TEXT NOT NULL,
    scope TEXT NOT NULL DEFAULT 'device',
    scope_id TEXT NOT NULL DEFAULT '',
    body TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY(plugin_id, section_id, scope, scope_id)
);
