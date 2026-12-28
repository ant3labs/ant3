-- Session persistence now appends immutable sealed events to session_events.
-- No legacy checkpoint compatibility is retained: clear prior sessions and
-- runtime state; keep model, settings, plugin, credential, memory, knowledge,
-- and skill configuration.
-- These DELETE statements run once when a v56 database upgrades to v57; they
-- are not runtime retention. Ongoing cleanup is opt-in via Settings.retention.
PRAGMA defer_foreign_keys=ON;

DELETE FROM board_schedule_fires;
DELETE FROM board_schedule_options;
DELETE FROM board_file_watches;
DELETE FROM board_schedules;
DELETE FROM board_title_jobs;
DELETE FROM board_settlement_followups;
DELETE FROM board_task_attachments;
DELETE FROM board_conversation_context;
DELETE FROM board_evidence_sources;
DELETE FROM board_portable_tasks;
DELETE FROM board_required_tools;
DELETE FROM task_approval_context;
DELETE FROM board_opportunities;
DELETE FROM board_coverage;
DELETE FROM board_assists;
DELETE FROM board_probes;
DELETE FROM board_members;
DELETE FROM board_notes;
DELETE FROM board_traces;
DELETE FROM board_verifications;
DELETE FROM board_tasks;
DELETE FROM swarm_incarnations;
DELETE FROM workshop_sources;
DELETE FROM remote_run_dispatches;
DELETE FROM remote_worker_polls;
DELETE FROM workspace_changes;
DELETE FROM workspace_versions;
DELETE FROM workspace_artifacts;
DELETE FROM messages;
DELETE FROM run_leases;
DELETE FROM run_waits;
DELETE FROM run_pauses;
DELETE FROM run_followups;
DELETE FROM run_approvals;
DELETE FROM run_input_cursors;
DELETE FROM task_inputs;
DELETE FROM commands;
DELETE FROM events;
DELETE FROM runs;
DELETE FROM fleet_slots;
DELETE FROM fleets;
DELETE FROM instances;
DROP TABLE IF EXISTS sessions;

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
CREATE INDEX IF NOT EXISTS events_kind_at ON events(kind, at);
