PRAGMA journal_mode=WAL;
PRAGMA foreign_keys=ON;
CREATE TABLE IF NOT EXISTS presets(name TEXT NOT NULL,version TEXT NOT NULL,body TEXT NOT NULL,created_at INTEGER NOT NULL,retired INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(name,version));
CREATE TABLE IF NOT EXISTS plugins(id TEXT NOT NULL,version TEXT NOT NULL,body TEXT NOT NULL,digest TEXT NOT NULL,created_at INTEGER NOT NULL,kind TEXT NOT NULL DEFAULT 'prompt-bundle' CHECK(kind IN ('prompt-bundle','process')),state TEXT,health_at INTEGER,health_error TEXT,PRIMARY KEY(id,version));
CREATE TABLE IF NOT EXISTS instances(id TEXT PRIMARY KEY,fleet_id TEXT NOT NULL,preset_name TEXT NOT NULL,preset_version TEXT NOT NULL,state TEXT NOT NULL,snapshot TEXT NOT NULL,created_at INTEGER NOT NULL,expires_at INTEGER,slot INTEGER,generation INTEGER,FOREIGN KEY(preset_name,preset_version) REFERENCES presets(name,version));
CREATE TABLE IF NOT EXISTS runs(id TEXT PRIMARY KEY,instance_id TEXT NOT NULL REFERENCES instances(id),state TEXT NOT NULL,cancel_requested INTEGER NOT NULL DEFAULT 0,input TEXT NOT NULL,report TEXT,created_at INTEGER NOT NULL,started_at INTEGER,finished_at INTEGER,
  review_task_id TEXT REFERENCES board_tasks(id),
  review_decision TEXT,review_feedback TEXT,review_result TEXT,review_split_count INTEGER,
  review_author_kind TEXT,review_created_at INTEGER,review_order INTEGER
);
CREATE INDEX IF NOT EXISTS runs_state ON runs(state,created_at);
CREATE TABLE IF NOT EXISTS run_leases (
  run_id TEXT PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE,
  worker_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  token TEXT NOT NULL,
  expires_at INTEGER,
  dispatched INTEGER NOT NULL DEFAULT 0 CHECK(dispatched IN (0,1))
);
CREATE INDEX IF NOT EXISTS run_leases_due ON run_leases(expires_at) WHERE expires_at IS NOT NULL;
CREATE TABLE IF NOT EXISTS run_waits (
  run_id TEXT PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE,
  resume_count INTEGER NOT NULL DEFAULT 0,
  wake_at INTEGER
);
CREATE INDEX IF NOT EXISTS run_waits_due ON run_waits(wake_at) WHERE wake_at IS NOT NULL;
CREATE TABLE IF NOT EXISTS run_pauses (
  run_id TEXT PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE,
  reason TEXT NOT NULL DEFAULT 'operator'
);
CREATE TABLE IF NOT EXISTS task_inputs (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  root_id TEXT NOT NULL REFERENCES board_tasks(id),
  run_id TEXT REFERENCES runs(id),
  question_id TEXT UNIQUE,
  command_key TEXT NOT NULL,
  text TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  UNIQUE(root_id, command_key)
);
CREATE INDEX IF NOT EXISTS task_inputs_root ON task_inputs(root_id,seq);
CREATE TABLE IF NOT EXISTS run_followups (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  root_id TEXT NOT NULL REFERENCES board_tasks(id),
  run_id TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
  command_key TEXT NOT NULL,
  text TEXT NOT NULL,
  delivered INTEGER NOT NULL DEFAULT 0,
  UNIQUE(root_id,command_key)
);
CREATE INDEX IF NOT EXISTS pending_followups ON run_followups(run_id,delivered,seq);
CREATE TABLE IF NOT EXISTS run_approvals (
  id TEXT PRIMARY KEY,
  run_id TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
  prompt TEXT NOT NULL,
  expires_at INTEGER NOT NULL,
  decision INTEGER,
  command_key TEXT
);
CREATE INDEX IF NOT EXISTS pending_approvals ON run_approvals(run_id,decision);
CREATE TABLE IF NOT EXISTS run_input_cursors (
  run_id TEXT PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE,
  seq INTEGER NOT NULL,
  closed INTEGER NOT NULL DEFAULT 0
);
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
CREATE TABLE IF NOT EXISTS commands(
  scope TEXT NOT NULL,
  key TEXT NOT NULL,
  fingerprint TEXT NOT NULL,
  response TEXT NOT NULL,
  run_id TEXT REFERENCES runs(id),
  operation_id TEXT,
  operation_fleet_id TEXT REFERENCES fleets(id),
  operation_kind TEXT,operation_revision INTEGER,operation_target_count INTEGER,
  operation_state TEXT,operation_created_at INTEGER,operation_started_at INTEGER,
  operation_finished_at INTEGER,operation_order INTEGER,
  PRIMARY KEY(scope,key)
);
CREATE TABLE IF NOT EXISTS events(seq INTEGER PRIMARY KEY AUTOINCREMENT,kind TEXT NOT NULL,subject TEXT NOT NULL,body TEXT NOT NULL,at INTEGER NOT NULL,
  ledger_root_id TEXT REFERENCES board_tasks(id), ledger_run_id TEXT REFERENCES runs(id),
  ledger_at INTEGER, ledger_order INTEGER, ledger_internal INTEGER NOT NULL DEFAULT 0
);
CREATE UNIQUE INDEX IF NOT EXISTS workspace_message_request ON events(subject) WHERE kind='chat.message';
CREATE INDEX IF NOT EXISTS workspace_message_history ON events(seq) WHERE kind='chat.message';
CREATE INDEX IF NOT EXISTS events_kind_at ON events(kind, at);
CREATE INDEX IF NOT EXISTS events_subject_at ON events(subject, at);
CREATE TABLE IF NOT EXISTS run_usage(
  run_id TEXT PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE,
  rounds INTEGER NOT NULL DEFAULT 0,
  tool_calls INTEGER NOT NULL DEFAULT 0,
  tokens INTEGER NOT NULL DEFAULT 0,
  soft_notified INTEGER NOT NULL DEFAULT 0,
  updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS tool_effects(
  attempt_id TEXT NOT NULL,
  call_id TEXT NOT NULL,
  tool TEXT NOT NULL,
  effect_policy TEXT NOT NULL,
  effect_key TEXT,
  args_digest TEXT NOT NULL,
  status TEXT NOT NULL,
  result_digest TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY(attempt_id, call_id)
);
CREATE INDEX IF NOT EXISTS tool_effects_status ON tool_effects(status, updated_at);
CREATE TABLE IF NOT EXISTS run_configs(
  run_id TEXT PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE,
  captured_at INTEGER NOT NULL,
  digest TEXT NOT NULL,
  body TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS checkpoint_samples(
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  at INTEGER NOT NULL,
  duration_ms INTEGER NOT NULL,
  bytes INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS global_model_usage(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  at INTEGER NOT NULL,
  purpose TEXT NOT NULL,
  tokens INTEGER NOT NULL DEFAULT 0,
  unknown_usage INTEGER NOT NULL DEFAULT 0 CHECK(unknown_usage IN (0,1))
);
CREATE INDEX IF NOT EXISTS global_model_usage_at ON global_model_usage(at,id);
CREATE TABLE IF NOT EXISTS fleets(id TEXT PRIMARY KEY,preset_name TEXT NOT NULL,preset_version TEXT NOT NULL,snapshot TEXT NOT NULL,mode TEXT NOT NULL,desired_count INTEGER NOT NULL,state TEXT NOT NULL,revision INTEGER NOT NULL,ttl_seconds INTEGER,created_at INTEGER NOT NULL,wandering INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS fleet_slots(fleet_id TEXT NOT NULL REFERENCES fleets(id),slot INTEGER NOT NULL,generation INTEGER NOT NULL,enabled INTEGER NOT NULL,fulfilled INTEGER NOT NULL,instance_id TEXT REFERENCES instances(id),PRIMARY KEY(fleet_id,slot));
CREATE INDEX IF NOT EXISTS instances_fleet_state ON instances(fleet_id,state);
CREATE INDEX IF NOT EXISTS runs_instance_state ON runs(instance_id,state);
CREATE UNIQUE INDEX IF NOT EXISTS fleet_slots_instance ON fleet_slots(instance_id) WHERE instance_id IS NOT NULL;
CREATE TABLE IF NOT EXISTS messages(seq INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT NOT NULL UNIQUE,sender_kind TEXT NOT NULL,sender_instance_id TEXT REFERENCES instances(id),source_run_id TEXT REFERENCES runs(id),recipient_id TEXT NOT NULL REFERENCES instances(id),text TEXT NOT NULL,correlation_id TEXT NOT NULL,causation_id TEXT REFERENCES messages(id),depth INTEGER NOT NULL,created_at INTEGER NOT NULL,
  delivery_state TEXT NOT NULL DEFAULT 'pending',
  delivery_attempts INTEGER NOT NULL DEFAULT 0,
  delivered_at INTEGER,
  delivery_error TEXT,
  delivery_resolution TEXT,
  delivery_resolved_at INTEGER,
  inbox_state TEXT,
  inbox_run_id TEXT REFERENCES runs(id),
  received_at INTEGER,
  ack_at INTEGER,
  finished_at INTEGER,
  inbox_error TEXT,
  inbox_resolution TEXT,
  inbox_resolved_at INTEGER
);
CREATE INDEX IF NOT EXISTS messages_correlation ON messages(correlation_id,seq);
CREATE INDEX IF NOT EXISTS messages_recipient ON messages(recipient_id,seq);
CREATE INDEX IF NOT EXISTS messages_sender ON messages(sender_instance_id,seq);
CREATE INDEX IF NOT EXISTS messages_source_run ON messages(source_run_id);
CREATE TABLE IF NOT EXISTS workspace_artifacts(id TEXT PRIMARY KEY,instance_id TEXT NOT NULL REFERENCES instances(id),run_id TEXT NOT NULL REFERENCES runs(id),kind TEXT NOT NULL,name TEXT NOT NULL,path TEXT,media_type TEXT NOT NULL,content TEXT NOT NULL,digest TEXT NOT NULL,bytes INTEGER NOT NULL,created_at INTEGER NOT NULL);
-- Operator-tunable runtime mechanics (see ant3_platform::settings).
CREATE TABLE IF NOT EXISTS settings(
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS builtin_plugin_states(
  id TEXT PRIMARY KEY,
  enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
  updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS plugin_config(
  plugin_id TEXT NOT NULL,
  section_id TEXT NOT NULL,
  scope TEXT NOT NULL DEFAULT 'device',
  scope_id TEXT NOT NULL DEFAULT '',
  body TEXT NOT NULL,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY(plugin_id, section_id, scope, scope_id)
);
CREATE TABLE IF NOT EXISTS contribution_event_cursors(
  plugin_id TEXT NOT NULL,
  subscription_id TEXT NOT NULL,
  cursor INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY(plugin_id, subscription_id)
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
CREATE TABLE IF NOT EXISTS colony_memory_documents(
 id TEXT PRIMARY KEY NOT NULL,
 name TEXT NOT NULL,
 text TEXT NOT NULL,
 revision INTEGER NOT NULL DEFAULT 1
);

-- Device-local lessons. A forgotten key retains only a digest and revision.
CREATE TABLE IF NOT EXISTS learned_memory(
 id TEXT PRIMARY KEY, kind TEXT, scope TEXT, name TEXT, text TEXT,
 source_run TEXT, evidence TEXT, observed_at INTEGER, expires_at INTEGER,
 revision INTEGER NOT NULL DEFAULT 1, corrected INTEGER NOT NULL DEFAULT 0,
 confirmations INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX IF NOT EXISTS learned_memory_active ON learned_memory(observed_at DESC) WHERE text IS NOT NULL;

CREATE TABLE IF NOT EXISTS model_services (
    id TEXT PRIMARY KEY,
    protocol TEXT NOT NULL,
    name TEXT NOT NULL,
    base_url TEXT NOT NULL,
    models TEXT NOT NULL CHECK (json_valid(models) AND json_array_length(models) > 0),
    api_key TEXT NOT NULL,
    is_default INTEGER NOT NULL DEFAULT 0 CHECK (is_default IN (0, 1)),
    default_model TEXT,
    reasoning TEXT NOT NULL DEFAULT '{}',
    options TEXT NOT NULL DEFAULT '{}',
    capacity TEXT NOT NULL DEFAULT '{}'
);
CREATE UNIQUE INDEX IF NOT EXISTS model_services_one_default
ON model_services(is_default) WHERE is_default = 1;

CREATE TABLE IF NOT EXISTS colony_environment_folders (
    id TEXT PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    generation INTEGER NOT NULL DEFAULT 1,
    state TEXT NOT NULL DEFAULT 'queued' CHECK (state IN ('queued','scanning','ready','partial','failed')),
    indexed_at INTEGER,
    entry_count INTEGER NOT NULL DEFAULT 0,
    error TEXT
);
CREATE TABLE IF NOT EXISTS colony_environment_entries (
    folder_id TEXT NOT NULL REFERENCES colony_environment_folders(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('file','directory')),
    modified_at INTEGER,
    PRIMARY KEY (folder_id, path)
) WITHOUT ROWID;

-- Workshop knowledge. Only the live revision participates in retrieval.
CREATE TABLE IF NOT EXISTS colony_knowledge(
 rowid INTEGER PRIMARY KEY, id TEXT NOT NULL UNIQUE, revision INTEGER NOT NULL, updated_at INTEGER NOT NULL, body TEXT
);
CREATE INDEX IF NOT EXISTS knowledge_recent ON colony_knowledge(updated_at DESC);
CREATE TABLE IF NOT EXISTS colony_knowledge_history(
 id TEXT NOT NULL, revision INTEGER NOT NULL, body TEXT NOT NULL, PRIMARY KEY(id,revision)
);
CREATE VIRTUAL TABLE IF NOT EXISTS colony_recall USING fts5(topic,aspect,content,tokenize='unicode61');

-- Device-local working files. Published artifacts keep their own immutable lifetime.
CREATE TABLE IF NOT EXISTS workspace_versions(digest TEXT PRIMARY KEY, content BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS workspace_changes(
    seq INTEGER PRIMARY KEY, path TEXT NOT NULL, task_id TEXT NOT NULL, run_id TEXT NOT NULL,
    previous_digest TEXT REFERENCES workspace_versions(digest), digest TEXT, created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS workspace_changes_path ON workspace_changes(path,seq);
CREATE INDEX IF NOT EXISTS workspace_changes_task ON workspace_changes(task_id,seq);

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

CREATE TABLE IF NOT EXISTS run_attachments(
 run_id TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
 position INTEGER NOT NULL,
 name TEXT NOT NULL,
 media_type TEXT NOT NULL,
 content BLOB NOT NULL,
 PRIMARY KEY(run_id,position)
);
