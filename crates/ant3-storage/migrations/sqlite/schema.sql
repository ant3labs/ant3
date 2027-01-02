-- Runtime schema, version 64.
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
-- Unified scoped memory records (personal / colony) with provenance priority (manual > agent > auto).
CREATE TABLE IF NOT EXISTS memory_records(
 rowid INTEGER PRIMARY KEY,
 id TEXT NOT NULL UNIQUE,
 scope TEXT NOT NULL CHECK (scope IN ('personal','colony')),
 origin TEXT NOT NULL CHECK (origin IN ('manual','agent','auto')),
 kind TEXT NOT NULL DEFAULT 'document',
 topic_scope TEXT NOT NULL DEFAULT '*',
 title TEXT NOT NULL,
 text TEXT,
 source_run TEXT,
 evidence TEXT,
 revision INTEGER NOT NULL DEFAULT 1,
 confirmations INTEGER NOT NULL DEFAULT 1,
 created_at INTEGER NOT NULL,
 updated_at INTEGER NOT NULL,
 expires_at INTEGER
);
CREATE INDEX IF NOT EXISTS memory_records_scope_active
 ON memory_records(scope, updated_at DESC) WHERE text IS NOT NULL;
CREATE VIRTUAL TABLE IF NOT EXISTS memory_recall_fts
 USING fts5(title, content, tokenize='unicode61');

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
    modified_ns INTEGER,
    size INTEGER,
    content_indexed INTEGER NOT NULL DEFAULT 0,
    content_hash TEXT,
    PRIMARY KEY (folder_id, path)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS colony_environment_chunks (
    rowid INTEGER PRIMARY KEY,
    folder_id TEXT NOT NULL REFERENCES colony_environment_folders(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    chunk_index INTEGER NOT NULL,
    line_start INTEGER NOT NULL,
    line_end INTEGER NOT NULL,
    text TEXT NOT NULL,
    UNIQUE (folder_id, path, chunk_index)
);
CREATE INDEX IF NOT EXISTS colony_environment_chunks_path
    ON colony_environment_chunks(folder_id, path);
CREATE VIRTUAL TABLE IF NOT EXISTS colony_environment_fts
    USING fts5(path_tokens, content_tokens, tokenize='unicode61');

-- Scoped knowledge records (personal / colony) with provenance priority (manual > agent > auto).
CREATE TABLE IF NOT EXISTS knowledge_items(
 rowid INTEGER PRIMARY KEY,
 id TEXT NOT NULL UNIQUE,
 scope TEXT NOT NULL CHECK (scope IN ('personal','colony')),
 origin TEXT NOT NULL CHECK (origin IN ('manual','agent','auto')),
 revision INTEGER NOT NULL DEFAULT 1,
 updated_at INTEGER NOT NULL,
 body TEXT
);
CREATE INDEX IF NOT EXISTS knowledge_items_scope_recent
 ON knowledge_items(scope, updated_at DESC) WHERE body IS NOT NULL;
CREATE TABLE IF NOT EXISTS knowledge_history(
 id TEXT NOT NULL,
 revision INTEGER NOT NULL,
 body TEXT NOT NULL,
 PRIMARY KEY(id,revision)
);
CREATE VIRTUAL TABLE IF NOT EXISTS knowledge_recall_fts
 USING fts5(topic, aspect, content, tokenize='unicode61');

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

-- Board
CREATE TABLE IF NOT EXISTS board_tasks(
 id TEXT PRIMARY KEY,root_id TEXT NOT NULL,parent_id TEXT REFERENCES board_tasks(id),
 title TEXT NOT NULL,instructions TEXT NOT NULL,acceptance TEXT NOT NULL,
 state TEXT NOT NULL,depth INTEGER NOT NULL,route_state TEXT NOT NULL DEFAULT 'unassigned',
 preset_name TEXT,preset_version TEXT,route_reason TEXT,instance_id TEXT REFERENCES instances(id),
 run_id TEXT REFERENCES runs(id),source_run_id TEXT REFERENCES runs(id),result TEXT,error TEXT,verification TEXT,
 collaboration INTEGER NOT NULL DEFAULT 1,
 required_for_parent INTEGER NOT NULL DEFAULT 1 CHECK(required_for_parent IN (0,1)),
 review_level TEXT NOT NULL DEFAULT 'L3' CHECK(review_level IN ('L1','L2','L3','L4')),
 created_at INTEGER NOT NULL,finished_at INTEGER,
 progress_run_id TEXT REFERENCES runs(id),progress_message TEXT,progress_updated_at INTEGER,
 retry_attempts INTEGER NOT NULL DEFAULT 0,rework_chain INTEGER NOT NULL DEFAULT 0,
 rework_not_before INTEGER,
 routing_order INTEGER,routing_attempts INTEGER NOT NULL DEFAULT 0,
 routing_retry_at INTEGER,routing_state TEXT,routing_error TEXT,routing_model TEXT,
 energy_budget INTEGER,energy_reserved INTEGER NOT NULL DEFAULT 0,
 energy_spent INTEGER NOT NULL DEFAULT 0,energy_refunded INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS board_tasks_ready ON board_tasks(state,route_state,created_at);
CREATE INDEX IF NOT EXISTS board_tasks_root ON board_tasks(root_id,created_at);
CREATE TABLE IF NOT EXISTS task_approval_context(
 approval_id TEXT PRIMARY KEY REFERENCES run_approvals(id) ON DELETE CASCADE,
 root_id TEXT REFERENCES board_tasks(id) ON DELETE SET NULL,
 mode TEXT NOT NULL,
 task_scope INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS task_approval_grants ON task_approval_context(root_id) WHERE task_scope=1;
CREATE TRIGGER IF NOT EXISTS end_task_approval AFTER UPDATE OF state ON board_tasks
WHEN NEW.id=NEW.root_id AND NEW.state NOT IN ('pending','running','waiting')
BEGIN
 UPDATE task_approval_context SET root_id=NULL WHERE root_id=NEW.id AND task_scope=1;
END;
CREATE TABLE IF NOT EXISTS board_required_tools(
 task_id TEXT PRIMARY KEY REFERENCES board_tasks(id) ON DELETE CASCADE,
 tools TEXT NOT NULL CHECK(json_valid(tools) AND json_type(tools)='array')
);
CREATE TABLE IF NOT EXISTS board_portable_tasks(
 task_id TEXT PRIMARY KEY REFERENCES board_tasks(id) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS swarm_incarnations(
 instance_id TEXT PRIMARY KEY REFERENCES instances(id),
 agent_id TEXT NOT NULL, epoch INTEGER NOT NULL,
 UNIQUE(agent_id,epoch)
);
CREATE TABLE IF NOT EXISTS workshop_sources(
 worker_id TEXT PRIMARY KEY,label TEXT NOT NULL,available_until INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS board_evidence_sources(
 task_id TEXT PRIMARY KEY REFERENCES board_portable_tasks(task_id) ON DELETE CASCADE,
 worker_id TEXT NOT NULL, label TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS remote_run_dispatches(
 run_id TEXT PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE,
 generation INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS remote_worker_polls(
 worker_id TEXT PRIMARY KEY,
 available_until INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS board_title_jobs(
 task_id TEXT PRIMARY KEY REFERENCES board_tasks(id) ON DELETE CASCADE,
 initial_title TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS board_schedules(
 task_id TEXT PRIMARY KEY REFERENCES board_tasks(id) ON DELETE CASCADE,
 due_at INTEGER NOT NULL,
 interval_ms INTEGER,
 publication TEXT NOT NULL CHECK(json_valid(publication)),
 last_task_id TEXT REFERENCES board_tasks(id)
);
CREATE TABLE IF NOT EXISTS board_file_watches(
 task_id TEXT PRIMARY KEY REFERENCES board_schedules(task_id) ON DELETE CASCADE,
 folder_id TEXT NOT NULL,
 path TEXT NOT NULL,
 version TEXT NOT NULL,
 candidate TEXT,
 changed_at INTEGER,
 checked_at INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS board_schedules_due ON board_schedules(due_at);
CREATE TABLE IF NOT EXISTS board_conversation_context(
 task_id TEXT PRIMARY KEY REFERENCES board_tasks(id) ON DELETE CASCADE,
 snapshot TEXT NOT NULL CHECK(json_valid(snapshot))
);
CREATE TABLE IF NOT EXISTS board_task_attachments(
 task_id TEXT NOT NULL REFERENCES board_tasks(id) ON DELETE CASCADE,
 position INTEGER NOT NULL,
 name TEXT NOT NULL,
 media_type TEXT NOT NULL,
 content BLOB NOT NULL,
 PRIMARY KEY(task_id,position)
);
CREATE TABLE IF NOT EXISTS board_members(
 instance_id TEXT NOT NULL REFERENCES instances(id),
 root_id TEXT NOT NULL REFERENCES board_tasks(id),
 task_id TEXT REFERENCES board_tasks(id),run_id TEXT UNIQUE REFERENCES runs(id),
 claimed_task_id TEXT REFERENCES board_tasks(id),processed INTEGER NOT NULL DEFAULT 0,
 created_at INTEGER,invitation_order INTEGER,
 via_message TEXT REFERENCES messages(id),recruited_at INTEGER,
 PRIMARY KEY(instance_id,root_id),
 CHECK((run_id IS NULL AND task_id IS NULL AND created_at IS NULL)
       OR (run_id IS NOT NULL AND task_id IS NOT NULL AND created_at IS NOT NULL)),
 CHECK((via_message IS NULL) = (recruited_at IS NULL)),
 CHECK(run_id IS NOT NULL OR via_message IS NOT NULL)
);
CREATE UNIQUE INDEX IF NOT EXISTS board_members_invitation ON board_members(instance_id) WHERE run_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS board_members_root ON board_members(root_id);

CREATE TABLE IF NOT EXISTS board_settlement_followups(
 run_id TEXT PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE,
 task_id TEXT NOT NULL REFERENCES board_tasks(id) ON DELETE CASCADE,
 preset_name TEXT NOT NULL,preset_version TEXT NOT NULL,energy INTEGER NOT NULL,
 worker_reviewer INTEGER NOT NULL,soldier_reviewer INTEGER NOT NULL
);

-- Live contributions share the root's goal. Ownership and execution state
-- stay on board_tasks, so the usual leases, retries and cancellation apply.
CREATE TABLE IF NOT EXISTS board_opportunities(
 task_id TEXT PRIMARY KEY REFERENCES board_tasks(id) ON DELETE CASCADE,
 root_id TEXT NOT NULL REFERENCES board_tasks(id) ON DELETE CASCADE,
 cycle INTEGER NOT NULL, gap_key TEXT NOT NULL, opened_by TEXT NOT NULL REFERENCES runs(id),
 UNIQUE(root_id,cycle,gap_key)
);
CREATE INDEX IF NOT EXISTS board_goal_changes ON events(subject,seq) WHERE kind='board.workshop';
CREATE INDEX IF NOT EXISTS board_goal_cycles ON events(subject,seq) WHERE kind IN ('board.task_reviewed','task.input_received');
CREATE INDEX IF NOT EXISTS board_goal_waits ON events(subject,seq) WHERE kind='board.swarm_wait';
CREATE INDEX IF NOT EXISTS board_goal_splits ON events(subject,seq) WHERE kind='board.task_split';

CREATE TABLE IF NOT EXISTS board_coverage(
 root_id TEXT NOT NULL REFERENCES board_tasks(id) ON DELETE CASCADE,
 cycle INTEGER NOT NULL, gap_key TEXT NOT NULL, objective TEXT NOT NULL,
 status TEXT NOT NULL CHECK(status IN ('open','delegate','supported','limited')),
 evidence TEXT NOT NULL, PRIMARY KEY(root_id,cycle,gap_key)
);

-- Voluntary, read-only checks within existing runs. No new task or lease.
CREATE TABLE IF NOT EXISTS board_assists(
 root_id TEXT NOT NULL REFERENCES board_tasks(id) ON DELETE CASCADE,
 cycle INTEGER NOT NULL, gap_key TEXT NOT NULL, offered_by TEXT NOT NULL REFERENCES runs(id),
 taken_by TEXT REFERENCES runs(id), PRIMARY KEY(root_id,cycle,gap_key)
);

-- A provisional lead is not an acceptance obligation. An explicit plan supersedes it.
CREATE TABLE IF NOT EXISTS board_probes(
 root_id TEXT PRIMARY KEY REFERENCES board_tasks(id) ON DELETE CASCADE,
 cycle INTEGER NOT NULL, gap_key TEXT NOT NULL, objective TEXT NOT NULL,
 offered_by TEXT NOT NULL REFERENCES runs(id), receipt INTEGER NOT NULL
);

-- Optional metadata keeps existing interval, one-shot and file triggers valid.
CREATE TABLE IF NOT EXISTS board_schedule_options(
 task_id TEXT PRIMARY KEY REFERENCES board_schedules(task_id) ON DELETE CASCADE,
 reminder INTEGER NOT NULL DEFAULT 0 CHECK(reminder IN (0,1)),
 calendar TEXT CHECK(calendar IS NULL OR json_valid(calendar)),
 paused INTEGER NOT NULL DEFAULT 0 CHECK(paused IN (0,1))
);
CREATE TABLE IF NOT EXISTS user_skills(
 name TEXT PRIMARY KEY,
 description TEXT NOT NULL,
 instructions TEXT NOT NULL,
 revision INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS board_schedule_fires(
 task_id TEXT PRIMARY KEY REFERENCES board_tasks(id) ON DELETE CASCADE,
 schedule_id TEXT NOT NULL,
 due_at INTEGER NOT NULL,
 fired_at INTEGER NOT NULL,
 reminder INTEGER NOT NULL
);

-- Traces
CREATE TABLE IF NOT EXISTS board_traces(
 root_id TEXT NOT NULL REFERENCES board_tasks(id),
 key TEXT NOT NULL,
 kind TEXT NOT NULL,
 strength REAL NOT NULL,
 deposits INTEGER NOT NULL DEFAULT 0,
 created_at INTEGER NOT NULL,
 updated_at INTEGER NOT NULL,
 PRIMARY KEY(root_id,key)
);
CREATE TABLE IF NOT EXISTS preset_experience(
 preset_name TEXT NOT NULL,
 preset_version TEXT NOT NULL,
 successes INTEGER NOT NULL DEFAULT 0,
 failures INTEGER NOT NULL DEFAULT 0,
 energy_spent INTEGER NOT NULL DEFAULT 0,
 PRIMARY KEY(preset_name,preset_version)
);
CREATE TABLE IF NOT EXISTS board_verifications(
 id TEXT PRIMARY KEY,
 task_id TEXT NOT NULL REFERENCES board_tasks(id),
 attempt INTEGER NOT NULL,
 state TEXT NOT NULL,
 preset_name TEXT NOT NULL,
 preset_version TEXT NOT NULL,
 max_auto_reworks INTEGER NOT NULL,
 evidence TEXT NOT NULL,
 evidence_digest TEXT NOT NULL,
 acceptance TEXT NOT NULL,
 fleet_id TEXT REFERENCES fleets(id),
 instance_id TEXT REFERENCES instances(id),
 run_id TEXT UNIQUE REFERENCES runs(id),
 verdict TEXT,
 auto_rework INTEGER NOT NULL DEFAULT 0,
 error TEXT,
 created_at INTEGER NOT NULL,
 finished_at INTEGER,
 expires_at INTEGER NOT NULL,
 read_ranges TEXT NOT NULL DEFAULT '[]',
 UNIQUE(task_id,attempt)
);
CREATE INDEX IF NOT EXISTS board_verifications_active ON board_verifications(state,task_id);
CREATE TABLE IF NOT EXISTS board_notes(
 root_id TEXT NOT NULL REFERENCES board_tasks(id),
 key TEXT NOT NULL,
 revision INTEGER NOT NULL,
 body TEXT NOT NULL,
 status TEXT NOT NULL,
 support TEXT NOT NULL,
 support_score REAL NOT NULL,
 source_run_id TEXT NOT NULL REFERENCES runs(id),
 superseded_by INTEGER,
 created_at INTEGER NOT NULL,
 PRIMARY KEY(root_id,key,revision)
);
CREATE INDEX IF NOT EXISTS board_notes_root ON board_notes(root_id,key,revision DESC);

-- Sources
-- A directory of public sites, not a store of search queries or page contents.
CREATE TABLE IF NOT EXISTS information_source (
    domain TEXT PRIMARY KEY,
    url TEXT NOT NULL,
    name TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('search','news','community','technical','academic','primary','other')),
    search_template TEXT,
    topics TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(topics) AND json_type(topics)='array'),
    languages TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(languages) AND json_type(languages)='array'),
    reads INTEGER NOT NULL DEFAULT 0,
    useful INTEGER NOT NULL DEFAULT 0,
    failures INTEGER NOT NULL DEFAULT 0,
    origin TEXT NOT NULL CHECK(origin IN ('builtin','discovered')),
    last_outcome TEXT NOT NULL DEFAULT 'discovered' CHECK(last_outcome IN ('discovered','readable','useful','empty','login_required','challenge','timeout','network_error')),
    last_attempt_at INTEGER,
    last_success_at INTEGER,
    last_useful_at INTEGER,
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    updated_at INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX IF NOT EXISTS information_source_kind ON information_source(kind, domain);
CREATE TABLE IF NOT EXISTS information_source_catalog_state (
    domain TEXT PRIMARY KEY REFERENCES information_source(domain) ON DELETE CASCADE,
    revision INTEGER NOT NULL CHECK(revision > 0),
    deleted_at INTEGER
);
-- Candidates only: no seed is presented as successfully probed.
INSERT OR IGNORE INTO information_source(domain,url,name,kind,search_template,topics,languages,origin) VALUES
('cn.bing.com','https://cn.bing.com/','Bing 中国','search','https://cn.bing.com/search?q={query}','["通用"]','["多语言"]','builtin'),
('google.com','https://www.google.com/','Google','search','https://www.google.com/search?q={query}','["通用"]','["多语言"]','builtin'),
('bing.com','https://www.bing.com/','Bing','search','https://www.bing.com/search?q={query}','["通用"]','["多语言"]','builtin'),
('baidu.com','https://www.baidu.com/','百度','search','https://www.baidu.com/s?wd={query}','["通用"]','["zh"]','builtin'),
('duckduckgo.com','https://duckduckgo.com/','DuckDuckGo','search','https://html.duckduckgo.com/html/?q={query}','["通用"]','["多语言"]','builtin'),
('search.brave.com','https://search.brave.com/','Brave Search','search','https://search.brave.com/search?q={query}','["通用"]','["多语言"]','builtin'),
('sogou.com','https://www.sogou.com/','搜狗','search','https://www.sogou.com/web?query={query}','["通用"]','["zh"]','builtin'),
('so.com','https://www.so.com/','360 搜索','search','https://www.so.com/s?q={query}','["通用"]','["zh"]','builtin'),
('search.yahoo.com','https://search.yahoo.com/','Yahoo','search','https://search.yahoo.com/search?p={query}','["通用"]','["多语言"]','builtin'),
('so.toutiao.com','https://so.toutiao.com/','今日头条','news','https://so.toutiao.com/search?keyword={query}','["新闻"]','["zh"]','builtin'),
('news.google.com','https://news.google.com/','Google 新闻','news','https://news.google.com/search?q={query}','["新闻"]','["多语言"]','builtin'),
('zhihu.com','https://www.zhihu.com/','知乎','community','https://www.zhihu.com/search?type=content&q={query}','["经验讨论"]','["zh"]','builtin'),
('reddit.com','https://www.reddit.com/','Reddit','community','https://www.reddit.com/search/?q={query}','["经验讨论"]','["多语言"]','builtin'),
('search.bilibili.com','https://search.bilibili.com/','哔哩哔哩','community','https://search.bilibili.com/all?keyword={query}','["视频"]','["zh"]','builtin'),
('github.com','https://github.com/','GitHub','technical','https://github.com/search?q={query}&type=repositories','["技术", "开源"]','["多语言"]','builtin'),
('stackoverflow.com','https://stackoverflow.com/','Stack Overflow','technical','https://stackoverflow.com/search?q={query}','["技术"]','["en"]','builtin'),
('scholar.google.com','https://scholar.google.com/','Google Scholar','academic','https://scholar.google.com/scholar?q={query}','["学术"]','["多语言"]','builtin');

-- Indexed fields contain whitespace-separated tokens prepared by the application.
CREATE VIRTUAL TABLE IF NOT EXISTS information_source_search
    USING fts5(source_key UNINDEXED, domain, name, topics, languages, tokenize='unicode61');

-- CLI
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

-- Link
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

-- Workshop
-- Workshop replication state. Runtime code may use TEMP tables for request
-- scratch space, but persistent workshop tables are initialized by Storage.
CREATE TABLE IF NOT EXISTS workshop_commands(workshop TEXT,key TEXT,fingerprint TEXT,owner TEXT,body TEXT,created_at INTEGER,status INTEGER,PRIMARY KEY(workshop,key));
CREATE TABLE IF NOT EXISTS workshop_mirrors(workshop TEXT,peer TEXT,version INTEGER,body TEXT,PRIMARY KEY(workshop,peer));
CREATE TABLE IF NOT EXISTS workshop_records(workshop TEXT,key TEXT,body TEXT,PRIMARY KEY(workshop,key));
CREATE TABLE IF NOT EXISTS workshop_successors(workshop TEXT,key TEXT,run TEXT,fingerprint TEXT,target TEXT,expires INTEGER,body TEXT,PRIMARY KEY(workshop,run),UNIQUE(workshop,key));
CREATE TABLE IF NOT EXISTS workshop_lineage(workshop TEXT,task TEXT UNIQUE,agent TEXT,previous_run TEXT,PRIMARY KEY(workshop,previous_run));
CREATE TABLE IF NOT EXISTS workshop_replicas(workshop TEXT,source TEXT,artifact TEXT,digest TEXT,bytes INTEGER,verified_at INTEGER,PRIMARY KEY(workshop,artifact,digest));
CREATE TABLE IF NOT EXISTS workshop_chunks(workshop TEXT,artifact TEXT,digest TEXT,offset INTEGER,body BLOB,PRIMARY KEY(workshop,artifact,digest,offset));
CREATE TABLE IF NOT EXISTS workshop_chunk_hashes(workshop TEXT,artifact TEXT,digest TEXT,offset INTEGER,checksum TEXT NOT NULL,PRIMARY KEY(workshop,artifact,digest,offset),FOREIGN KEY(workshop,artifact,digest,offset) REFERENCES workshop_chunks(workshop,artifact,digest,offset) ON DELETE CASCADE);
CREATE TABLE IF NOT EXISTS workshop_participation(workshop TEXT,root TEXT,task TEXT UNIQUE,device TEXT,members TEXT,input TEXT,expires INTEGER,sent INTEGER DEFAULT 0,PRIMARY KEY(workshop,root));
CREATE TABLE IF NOT EXISTS workshop_activity_cursor(workshop TEXT,peer TEXT,seq INTEGER,PRIMARY KEY(workshop,peer));
CREATE TABLE IF NOT EXISTS workshop_chat(workshop TEXT,peer TEXT,seq INTEGER,local_seq INTEGER,PRIMARY KEY(workshop,peer,seq));
CREATE TABLE IF NOT EXISTS workshop_membership(id INTEGER PRIMARY KEY CHECK(id=1),body TEXT NOT NULL);

-- Workshop conversation
-- A Workshop Agent keeps its Harness checkpoints for the lifetime of its conversation.
CREATE TABLE IF NOT EXISTS workshop_sessions(
 id TEXT PRIMARY KEY REFERENCES instances(id),
 revision INTEGER NOT NULL DEFAULT 0,
 header TEXT,
 updated_at INTEGER
);
CREATE TABLE IF NOT EXISTS workshop_session_events(
 session_id TEXT NOT NULL REFERENCES workshop_sessions(id) ON DELETE CASCADE,
 idx INTEGER NOT NULL,
 body TEXT NOT NULL,
 PRIMARY KEY(session_id,idx)
);

-- Keep the original public timeline cursor, with the conversation payload owned here.
CREATE TABLE IF NOT EXISTS workshop_turns(
 seq INTEGER PRIMARY KEY REFERENCES events(seq),
 run_id TEXT NOT NULL UNIQUE REFERENCES runs(id),
 body TEXT NOT NULL CHECK(json_valid(body) AND json_type(body)='object')
);
CREATE TABLE IF NOT EXISTS workshop_task_origins(
 task_id TEXT PRIMARY KEY REFERENCES board_tasks(id) ON DELETE CASCADE,
 turn_seq INTEGER NOT NULL UNIQUE REFERENCES workshop_turns(seq)
);
CREATE TABLE IF NOT EXISTS workshop_run_inputs(
 seq INTEGER PRIMARY KEY AUTOINCREMENT,
 run_id TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
 command_key TEXT NOT NULL,
 text TEXT NOT NULL,
 created_at INTEGER NOT NULL,
 UNIQUE(run_id, command_key)
);
CREATE INDEX IF NOT EXISTS workshop_run_inputs_run ON workshop_run_inputs(run_id, seq);

-- Preserve the wire format for channel history and paired devices.
CREATE VIEW IF NOT EXISTS chat_message_events AS
 SELECT e.seq,e.at,e.subject,coalesce(t.body,e.body) AS body,t.run_id
 FROM events e LEFT JOIN workshop_turns t ON t.seq=e.seq
 WHERE e.kind='chat.message';

-- Remote worker
CREATE TABLE IF NOT EXISTS remote_worker_connection(
    id INTEGER PRIMARY KEY CHECK(id=1),
    body TEXT NOT NULL CHECK(json_valid(body))
);

-- Telemetry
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

-- Shared indexes and ledger views
CREATE INDEX IF NOT EXISTS runs_review_task
    ON runs(review_task_id,review_created_at,review_order)
    WHERE review_task_id IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS runs_review_order
    ON runs(review_order) WHERE review_order IS NOT NULL;

CREATE UNIQUE INDEX IF NOT EXISTS events_ledger_order
    ON events(kind,ledger_order) WHERE ledger_order IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS events_energy_settle_once
    ON events(ledger_run_id)
    WHERE kind='board.energy_posted' AND ledger_root_id IS NOT NULL
      AND json_extract(body,'$.kind') IN ('settle','settle_unknown');
CREATE UNIQUE INDEX IF NOT EXISTS events_trace_deposit_once
    ON events(ledger_root_id,json_extract(body,'$.key'),ledger_run_id,json_extract(body,'$.reason'))
    WHERE kind='board.trace_deposited' AND ledger_root_id IS NOT NULL
      AND json_extract(body,'$.reason') IN ('reuse','recruitment');
CREATE INDEX IF NOT EXISTS events_ledger_root
    ON events(kind,ledger_root_id,(ledger_order IS NULL),coalesce(ledger_order,seq))
    WHERE ledger_root_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS events_ledger_run
    ON events(kind,ledger_run_id) WHERE ledger_root_id IS NOT NULL;
CREATE VIEW IF NOT EXISTS energy_entries AS
SELECT ledger_root_id AS root_id,ledger_run_id AS run_id,
       json_extract(body,'$.kind') AS kind,
       json_extract(body,'$.amount') AS amount,
       json_extract(body,'$.available') AS balance,
       coalesce(ledger_at,at) AS created_at,ledger_order,seq
FROM events
WHERE kind='board.energy_posted' AND ledger_root_id IS NOT NULL;
CREATE VIEW IF NOT EXISTS trace_entries AS
SELECT ledger_root_id AS root_id,ledger_run_id AS source_run_id,
       json_extract(body,'$.key') AS key,
       json_extract(body,'$.reason') AS reason
FROM events
WHERE kind='board.trace_deposited' AND ledger_root_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS instances_expiry ON instances(expires_at)
WHERE state!='terminated' AND expires_at IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS instances_allocation
    ON instances(fleet_id,slot,generation);
CREATE UNIQUE INDEX IF NOT EXISTS board_tasks_routing_order
    ON board_tasks(routing_order) WHERE routing_order IS NOT NULL;
CREATE INDEX IF NOT EXISTS board_tasks_active_routing
    ON board_tasks(routing_retry_at) WHERE routing_state='routing';
CREATE UNIQUE INDEX IF NOT EXISTS messages_inbox_run
    ON messages(inbox_run_id) WHERE inbox_run_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS messages_pending_delivery
    ON messages(seq) WHERE delivery_state='pending';
CREATE INDEX IF NOT EXISTS messages_inbox_recipient
    ON messages(recipient_id,inbox_state) WHERE inbox_state IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS board_members_invitation_order
    ON board_members(invitation_order) WHERE invitation_order IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS commands_operation_id
    ON commands(operation_id) WHERE operation_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS commands_operation_fleet
    ON commands(operation_fleet_id,operation_created_at,operation_order)
    WHERE operation_fleet_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS commands_operation_active
    ON commands(operation_fleet_id)
    WHERE operation_state IN ('pending','running');
CREATE UNIQUE INDEX IF NOT EXISTS commands_operation_order
    ON commands(operation_order) WHERE operation_order IS NOT NULL;

-- Tool executions
CREATE VIEW IF NOT EXISTS tool_executions AS
WITH calls AS (
    SELECT seq, subject AS run_id, kind,
           json_extract(body,'$.data.call.id') AS call_id
    FROM events WHERE kind IN ('execution.tool_started','execution.tool_completed')
), pairs AS (
    SELECT *, lead(seq) OVER (PARTITION BY run_id,call_id ORDER BY seq) AS next_seq FROM calls
)
SELECT s.seq AS start_seq, c.seq AS receipt_seq, p.run_id, p.call_id,
       b.root_id, coalesce(b.claimed_task_id,b.task_id) AS task_id,
       json_extract(s.body,'$.data.call.name') AS tool,
       CASE WHEN json_extract(s.body,'$.data.call.name')='skill_load'
            THEN json_extract(s.body,'$.data.call.arguments.name') END AS skill,
       s.at AS started_at, c.at AS finished_at,
       coalesce(json_extract(c.body,'$.data.metrics.elapsed_ms'),max(0,c.at-s.at)) AS elapsed_ms,
       json_extract(c.body,'$.data.metrics.elapsed_ms') IS NULL AND c.seq IS NOT NULL AS estimated,
       CASE WHEN c.seq IS NULL THEN 'incomplete'
            ELSE coalesce(json_extract(c.body,'$.data.receipt.outcome'),'unknown') END AS outcome,
       json_extract(c.body,'$.data.receipt.exit_code') AS exit_code,
       json_extract(c.body,'$.data.receipt.error.code') AS error_code,
       json_extract(c.body,'$.data.receipt.execution') AS execution,
       json_extract(c.body,'$.data.receipt.command_started') AS command_started,
       json_extract(c.body,'$.data.receipt.effect') AS effect,
       json_extract(c.body,'$.data.receipt.retry') AS retry,
       json_extract(c.body,'$.data.receipt.references.scope') AS reference_scope,
       json_extract(c.body,'$.data.receipt.references.source_ref') AS source_ref,
       json_extract(c.body,'$.data.receipt.references.search_ref') AS search_ref
FROM pairs p JOIN events s ON s.seq=p.seq
LEFT JOIN events c ON c.seq=p.next_seq AND c.kind='execution.tool_completed'
LEFT JOIN board_members b ON b.run_id=p.run_id
WHERE p.kind='execution.tool_started';

-- The profile is the catalog offered for this phase, not evidence of a load.
CREATE VIEW IF NOT EXISTS skill_availability AS
SELECT e.seq AS profile_seq, e.subject AS run_id, e.at AS recorded_at,
       json_extract(e.body,'$.preset') AS preset, json_extract(e.body,'$.phase') AS phase,
       json_extract(e.body,'$.skill_version') AS bundle_version, skill.value AS skill
FROM events e, json_each(e.body,'$.skills') skill
WHERE e.kind='execution.profile' AND skill.type='text';

-- One row per instruction-bearing receipt in a completed model request.
-- This can include receipts inherited from an earlier turn of the session.
CREATE VIEW IF NOT EXISTS skill_contexts AS
SELECT e.seq AS model_seq, e.subject AS run_id, e.at AS completed_at,
       json_extract(e.body,'$.data.request_index') AS request_index,
       json_extract(item.value,'$.name') AS skill, json_extract(item.value,'$.call_id') AS call_id
FROM events e, json_each(e.body,'$.data.skill_context') item
WHERE e.kind='execution.model_completed' AND item.type='object';

-- Retain failures and missing receipts. Older runs have no context counters.
CREATE VIEW IF NOT EXISTS skill_executions AS
WITH loads AS (
    SELECT t.*, c.body AS receipt,
           (SELECT max(seq) FROM events WHERE subject=t.run_id AND kind='execution.profile'
               AND seq<t.start_seq) AS profile_seq,
           (SELECT max(seq) FROM events WHERE subject=t.run_id AND kind='execution.skill_loaded'
               AND seq>t.start_seq AND seq<t.receipt_seq AND json_extract(body,'$.data.name')=t.skill
               AND coalesce(json_extract(body,'$.data.call_id'),t.call_id)=t.call_id) AS loaded_seq
    FROM tool_executions t LEFT JOIN events c ON c.seq=t.receipt_seq WHERE t.tool='skill_load'
)
SELECT l.start_seq,l.receipt_seq,l.run_id,l.root_id,l.task_id,l.call_id,l.skill,
       json_extract(p.body,'$.preset') AS preset,json_extract(p.body,'$.phase') AS phase,
       json_extract(p.body,'$.skill_version') AS bundle_version,
       json_extract(d.body,'$.data.revision') AS revision,
       l.started_at,l.finished_at,l.elapsed_ms,l.estimated,
       CASE WHEN l.outcome!='returned' THEN l.outcome
            WHEN json_extract(l.receipt,'$.data.output.content.already_loaded')=1 THEN 'reused'
            WHEN json_type(l.receipt,'$.data.output.content.resource')='text' AND json_type(l.receipt,'$.data.output.content.text')='text' THEN 'resource_read'
            WHEN l.loaded_seq IS NOT NULL OR json_type(l.receipt,'$.data.output.content.instructions')='text' THEN 'loaded'
            ELSE 'unknown' END AS status,
       l.error_code,
       CASE WHEN EXISTS (SELECT 1 FROM events m WHERE m.subject=l.run_id AND m.kind='execution.model_completed'
                 AND m.seq>l.start_seq AND json_type(m.body,'$.data.skill_context')='array')
            THEN (SELECT count(*) FROM skill_contexts x WHERE x.run_id=l.run_id AND x.call_id=l.call_id
                  AND x.skill=l.skill AND x.model_seq>l.start_seq)
       END AS context_rounds
FROM loads l LEFT JOIN events p ON p.seq=l.profile_seq LEFT JOIN events d ON d.seq=l.loaded_seq;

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

CREATE TABLE IF NOT EXISTS ants(
    id TEXT PRIMARY KEY,
    number INTEGER NOT NULL UNIQUE,
    preset_name TEXT NOT NULL,
    preset_version TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('ready','busy','dead')),
    created_at INTEGER NOT NULL,
    died_at INTEGER,
    current_instance_id TEXT,
    tasks_completed INTEGER NOT NULL DEFAULT 0,
    tasks_failed INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY(preset_name,preset_version) REFERENCES presets(name,version)
);
CREATE INDEX IF NOT EXISTS ants_preset_status ON ants(preset_name, preset_version, status, number);
CREATE TABLE IF NOT EXISTS ant_instances(
    instance_id TEXT PRIMARY KEY,
    ant_id TEXT NOT NULL REFERENCES ants(id) ON DELETE CASCADE,
    ant_number INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS ant_instances_ant ON ant_instances(ant_id);

CREATE TABLE IF NOT EXISTS browser_profiles(
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    is_default INTEGER NOT NULL DEFAULT 0,
    cookies_json TEXT NOT NULL DEFAULT '[]',
    updated_at INTEGER NOT NULL
);
