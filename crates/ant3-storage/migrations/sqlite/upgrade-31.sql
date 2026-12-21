ALTER TABLE board_tasks ADD COLUMN progress_run_id TEXT REFERENCES runs(id);
ALTER TABLE board_tasks ADD COLUMN progress_message TEXT;
ALTER TABLE board_tasks ADD COLUMN progress_updated_at INTEGER;
ALTER TABLE board_tasks ADD COLUMN retry_attempts INTEGER NOT NULL DEFAULT 0;
ALTER TABLE board_tasks ADD COLUMN rework_chain INTEGER NOT NULL DEFAULT 0;
ALTER TABLE board_tasks ADD COLUMN rework_not_before INTEGER;
ALTER TABLE instances ADD COLUMN expires_at INTEGER;
ALTER TABLE fleets ADD COLUMN wandering INTEGER NOT NULL DEFAULT 0;

CREATE TABLE IF NOT EXISTS board_progress(
    task_id TEXT, run_id TEXT, message TEXT, updated_at INTEGER
);
UPDATE board_tasks SET (progress_run_id,progress_message,progress_updated_at) =
    (SELECT run_id,message,updated_at FROM board_progress
     WHERE task_id=board_tasks.id)
WHERE id IN (SELECT task_id FROM board_progress);
DROP TABLE board_progress;

CREATE TABLE IF NOT EXISTS board_task_retries(task_id TEXT,attempts INTEGER);
UPDATE board_tasks SET retry_attempts =
    (SELECT attempts FROM board_task_retries WHERE task_id=board_tasks.id)
WHERE id IN (SELECT task_id FROM board_task_retries);
DROP TABLE board_task_retries;

CREATE TABLE IF NOT EXISTS board_rework_chains(task_id TEXT,chain INTEGER,not_before INTEGER);
UPDATE board_tasks SET (rework_chain,rework_not_before) =
    (SELECT chain,not_before FROM board_rework_chains
     WHERE task_id=board_tasks.id)
WHERE id IN (SELECT task_id FROM board_rework_chains);
DROP TABLE board_rework_chains;

CREATE TABLE IF NOT EXISTS instance_deadlines(instance_id TEXT,expires_at INTEGER);
UPDATE instances SET expires_at =
    (SELECT d.expires_at FROM instance_deadlines d
     WHERE d.instance_id=instances.id)
WHERE id IN (SELECT instance_id FROM instance_deadlines);
DROP TABLE instance_deadlines;

CREATE TABLE IF NOT EXISTS wander_stock(fleet_id TEXT);
UPDATE fleets SET wandering=1
WHERE id IN (SELECT fleet_id FROM wander_stock);
DROP TABLE wander_stock;

CREATE INDEX IF NOT EXISTS instances_expiry ON instances(expires_at)
WHERE state!='terminated' AND expires_at IS NOT NULL;
