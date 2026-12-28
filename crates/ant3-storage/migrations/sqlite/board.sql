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
