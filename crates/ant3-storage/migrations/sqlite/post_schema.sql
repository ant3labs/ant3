-- Shared views and indexes created after legacy upgrades and on fresh databases.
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
