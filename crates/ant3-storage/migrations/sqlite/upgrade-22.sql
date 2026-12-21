DROP TABLE IF EXISTS workspace_verification_reads;
DROP TABLE IF EXISTS verification_reads;
DROP TABLE IF EXISTS goal_verifications;
DROP TABLE IF EXISTS verification_policies;
DROP TABLE IF EXISTS goal_rework_scopes;
DROP TABLE IF EXISTS goal_rework_allocations;
DROP TABLE IF EXISTS task_delegations;
DROP TABLE IF EXISTS task_delegation_scopes;
DROP TABLE IF EXISTS task_attempts;
DROP TABLE IF EXISTS task_claim_policies;
DROP TABLE IF EXISTS goal_context_reviews;
DROP TABLE IF EXISTS goal_context_snapshots;
DROP TABLE IF EXISTS goal_context;
DROP TABLE IF EXISTS channel_notifications;
DROP TABLE IF EXISTS channel_posts;
DROP TABLE IF EXISTS channel_members;
DROP TABLE IF EXISTS goal_team_channels;
DROP TABLE IF EXISTS channels;
DROP TABLE IF EXISTS autonomy_intents;
DROP TABLE IF EXISTS artifacts;
DROP TABLE IF EXISTS goal_rounds;
DROP TABLE IF EXISTS work_items;
DROP TABLE IF EXISTS goals;

CREATE TABLE messages_new(
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    sender_kind TEXT NOT NULL,
    sender_instance_id TEXT REFERENCES instances(id),
    source_run_id TEXT REFERENCES runs(id),
    recipient_id TEXT NOT NULL REFERENCES instances(id),
    text TEXT NOT NULL,
    correlation_id TEXT NOT NULL,
    causation_id TEXT REFERENCES messages_new(id),
    depth INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);
INSERT INTO messages_new
    SELECT seq,id,sender_kind,sender_instance_id,source_run_id,recipient_id,text,
           correlation_id,causation_id,depth,created_at
    FROM messages ORDER BY seq;
DROP TABLE messages;
ALTER TABLE messages_new RENAME TO messages;
CREATE INDEX IF NOT EXISTS messages_correlation ON messages(correlation_id,seq);
CREATE INDEX IF NOT EXISTS messages_recipient ON messages(recipient_id,seq);
CREATE INDEX IF NOT EXISTS messages_sender ON messages(sender_instance_id,seq);
CREATE INDEX IF NOT EXISTS messages_source_run ON messages(source_run_id);

CREATE TABLE workspace_artifacts_new(
    id TEXT PRIMARY KEY,
    instance_id TEXT NOT NULL REFERENCES instances(id),
    run_id TEXT NOT NULL REFERENCES runs(id),
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    path TEXT,
    media_type TEXT NOT NULL,
    content TEXT NOT NULL,
    digest TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);
INSERT INTO workspace_artifacts_new
    SELECT id,instance_id,run_id,kind,name,path,media_type,content,digest,bytes,created_at
    FROM workspace_artifacts;
DROP TABLE workspace_artifacts;
ALTER TABLE workspace_artifacts_new RENAME TO workspace_artifacts;
