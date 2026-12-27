-- Durable cursors for generic contribution event subscriptions.
CREATE TABLE IF NOT EXISTS contribution_event_cursors(
    plugin_id TEXT NOT NULL,
    subscription_id TEXT NOT NULL,
    cursor INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY(plugin_id, subscription_id)
);
