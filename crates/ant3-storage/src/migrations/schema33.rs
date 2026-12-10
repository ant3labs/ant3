use crate::error::{PResult, fault};
use rusqlite::Transaction;

pub(super) fn migrate(tx: &Transaction<'_>) -> PResult<()> {
    for (table, column, ddl) in [
        (
            "events",
            "ledger_root_id",
            "ALTER TABLE events ADD COLUMN ledger_root_id TEXT REFERENCES board_tasks(id);
             ALTER TABLE events ADD COLUMN ledger_run_id TEXT REFERENCES runs(id);
             ALTER TABLE events ADD COLUMN ledger_at INTEGER;
             ALTER TABLE events ADD COLUMN ledger_order INTEGER;
             ALTER TABLE events ADD COLUMN ledger_internal INTEGER NOT NULL DEFAULT 0;",
        ),
        (
            "runs",
            "review_task_id",
            "ALTER TABLE runs ADD COLUMN review_task_id TEXT REFERENCES board_tasks(id);
             ALTER TABLE runs ADD COLUMN review_decision TEXT;
             ALTER TABLE runs ADD COLUMN review_feedback TEXT;
             ALTER TABLE runs ADD COLUMN review_result TEXT;
             ALTER TABLE runs ADD COLUMN review_split_count INTEGER;
             ALTER TABLE runs ADD COLUMN review_author_kind TEXT;
             ALTER TABLE runs ADD COLUMN review_created_at INTEGER;
             ALTER TABLE runs ADD COLUMN review_order INTEGER;",
        ),
        (
            "commands",
            "operation_id",
            "ALTER TABLE commands ADD COLUMN operation_id TEXT;
             ALTER TABLE commands ADD COLUMN operation_fleet_id TEXT REFERENCES fleets(id);
             ALTER TABLE commands ADD COLUMN operation_kind TEXT;
             ALTER TABLE commands ADD COLUMN operation_revision INTEGER;
             ALTER TABLE commands ADD COLUMN operation_target_count INTEGER;
             ALTER TABLE commands ADD COLUMN operation_state TEXT;
             ALTER TABLE commands ADD COLUMN operation_created_at INTEGER;
             ALTER TABLE commands ADD COLUMN operation_started_at INTEGER;
             ALTER TABLE commands ADD COLUMN operation_finished_at INTEGER;
             ALTER TABLE commands ADD COLUMN operation_order INTEGER;",
        ),
    ] {
        if !has_column(tx, table, column)? {
            tx.execute_batch(ddl)?;
        }
    }

    migrate_members(tx)?;
    migrate_operations(tx)?;
    migrate_reviews(tx)?;
    tx.execute_batch(
        "CREATE UNIQUE INDEX IF NOT EXISTS events_ledger_order ON events(kind,ledger_order) WHERE ledger_order IS NOT NULL;
         CREATE UNIQUE INDEX IF NOT EXISTS events_energy_settle_once ON events(ledger_run_id)
           WHERE kind='board.energy_posted' AND ledger_root_id IS NOT NULL AND json_extract(body,'$.kind') IN ('settle','settle_unknown');
         CREATE UNIQUE INDEX IF NOT EXISTS events_trace_deposit_once ON events(
             ledger_root_id,json_extract(body,'$.key'),ledger_run_id,json_extract(body,'$.reason'))
           WHERE kind='board.trace_deposited' AND ledger_root_id IS NOT NULL AND json_extract(body,'$.reason') IN ('reuse','recruitment');
         CREATE INDEX IF NOT EXISTS events_ledger_root ON events(kind,ledger_root_id,(ledger_order IS NULL),coalesce(ledger_order,seq))
           WHERE ledger_root_id IS NOT NULL;
         CREATE INDEX IF NOT EXISTS events_ledger_run ON events(kind,ledger_run_id) WHERE ledger_root_id IS NOT NULL;
         CREATE VIEW IF NOT EXISTS energy_entries AS
           SELECT ledger_root_id AS root_id,ledger_run_id AS run_id,json_extract(body,'$.kind') AS kind,
                  json_extract(body,'$.amount') AS amount,json_extract(body,'$.available') AS balance,
                  coalesce(ledger_at,at) AS created_at,ledger_order,seq
           FROM events WHERE kind='board.energy_posted' AND ledger_root_id IS NOT NULL;
         CREATE VIEW IF NOT EXISTS trace_entries AS
           SELECT ledger_root_id AS root_id,ledger_run_id AS source_run_id,json_extract(body,'$.key') AS key,
                  json_extract(body,'$.reason') AS reason
           FROM events WHERE kind='board.trace_deposited' AND ledger_root_id IS NOT NULL;",
    )?;
    migrate_ledger(
        tx,
        "energy_ledger",
        "board.energy_posted",
        "run_id",
        "json_object('run_id',run_id,'kind',kind,'amount',amount,'available',balance)",
        "json_array(subject,json_extract(body,'$.run_id'),json_extract(body,'$.kind'),
                    json_extract(body,'$.amount'),json_extract(body,'$.available'))",
    )?;
    migrate_ledger(
        tx,
        "board_trace_deposits",
        "board.trace_deposited",
        "source_run_id",
        "json_object('key',key,'amount',amount,'reason',reason,'source_run_id',source_run_id)",
        "json_array(subject,json_extract(body,'$.key'),json_extract(body,'$.amount'),
                    json_extract(body,'$.reason'),json_extract(body,'$.source_run_id'))",
    )?;
    Ok(())
}

fn migrate_members(tx: &Transaction<'_>) -> PResult<()> {
    if has_table(tx, "board_agents")? {
        tx.execute_batch(
            "INSERT INTO board_members(instance_id,root_id,task_id,run_id,claimed_task_id,processed,created_at,invitation_order)
             SELECT instance_id,root_id,task_id,run_id,claimed_task_id,processed,created_at,rowid
             FROM board_agents ORDER BY rowid;
             DROP TABLE board_agents;",
        )?;
    }
    if has_table(tx, "board_peer_roots")? {
        tx.execute_batch(
            "INSERT INTO board_members(instance_id,root_id,via_message,recruited_at)
             SELECT instance_id,root_id,via_message,created_at FROM board_peer_roots WHERE true
             ON CONFLICT(instance_id,root_id) DO UPDATE SET
               via_message=excluded.via_message,recruited_at=excluded.recruited_at;
             DROP TABLE board_peer_roots;",
        )?;
    }
    tx.execute_batch(
        "CREATE UNIQUE INDEX IF NOT EXISTS board_members_invitation_order ON board_members(invitation_order)
         WHERE invitation_order IS NOT NULL;",
    )?;
    Ok(())
}

fn migrate_operations(tx: &Transaction<'_>) -> PResult<()> {
    tx.execute_batch(
        "CREATE UNIQUE INDEX IF NOT EXISTS commands_operation_id ON commands(operation_id) WHERE operation_id IS NOT NULL;
         CREATE INDEX IF NOT EXISTS commands_operation_fleet ON commands(operation_fleet_id,operation_created_at,operation_order)
           WHERE operation_fleet_id IS NOT NULL;
         CREATE INDEX IF NOT EXISTS commands_operation_active ON commands(operation_fleet_id) WHERE operation_state IN ('pending','running');
         CREATE UNIQUE INDEX IF NOT EXISTS commands_operation_order ON commands(operation_order) WHERE operation_order IS NOT NULL;",
    )?;
    if has_table(tx, "operations")? {
        tx.execute_batch(
            "UPDATE commands AS c SET (operation_id,operation_fleet_id,operation_kind,operation_revision,
                  operation_target_count,operation_state,operation_created_at,operation_started_at,operation_finished_at,operation_order) =
                (SELECT id,fleet_id,kind,revision,target_count,state,created_at,started_at,finished_at,rowid
                 FROM operations WHERE id=json_extract(c.response,'$.operation_id'))
             WHERE c.scope='platform'
               AND (c.key LIKE 'fleet-create:%' OR c.key LIKE 'fleet-action:%')
               AND json_extract(c.response,'$.operation_id') IN (SELECT id FROM operations);
             INSERT INTO commands(scope,key,fingerprint,response,operation_id,operation_fleet_id,operation_kind,operation_revision,
                operation_target_count,operation_state,operation_created_at,operation_started_at,operation_finished_at,operation_order)
             SELECT 'legacy-operation',id,'','{}',id,fleet_id,kind,revision,target_count,state,created_at,started_at,finished_at,rowid
             FROM operations o WHERE NOT EXISTS(SELECT 1 FROM commands c WHERE c.operation_id=o.id);
             DROP TABLE operations;",
        )?;
    }
    Ok(())
}

fn migrate_reviews(tx: &Transaction<'_>) -> PResult<()> {
    if has_table(tx, "board_reviews")? {
        let duplicate: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM board_reviews GROUP BY run_id HAVING count(*)>1)",
            [],
            |row| row.get(0),
        )?;
        if duplicate {
            return Err(fault(500, "multiple_reviews_for_run"));
        }
        if !has_column(tx, "board_reviews", "author_kind")? {
            tx.execute_batch(
                "ALTER TABLE board_reviews ADD COLUMN author_kind TEXT NOT NULL DEFAULT 'operator'",
            )?;
        }
        tx.execute_batch(
            "UPDATE runs SET (review_task_id,review_decision,review_feedback,review_result,review_split_count,
                review_author_kind,review_created_at,review_order) =
               (SELECT task_id,decision,feedback,result,split_count,author_kind,created_at,rowid
                FROM board_reviews WHERE run_id=runs.id)
             WHERE id IN (SELECT run_id FROM board_reviews);
             DROP TABLE board_reviews;",
        )?;
    }
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS runs_review_task ON runs(review_task_id,review_created_at,review_order)
         WHERE review_task_id IS NOT NULL;
         CREATE UNIQUE INDEX IF NOT EXISTS runs_review_order ON runs(review_order) WHERE review_order IS NOT NULL;",
    )?;
    Ok(())
}

// Match equal ledger entries in sequence order, keeping the event bytes and its
// public cursor. Historic entries without a corresponding event stay private.
fn migrate_ledger(
    tx: &Transaction<'_>,
    table: &str,
    kind: &str,
    run_column: &str,
    payload: &str,
    key: &str,
) -> PResult<()> {
    if !has_table(tx, table)? {
        return Ok(());
    }
    tx.execute(&format!(
        "WITH old AS (
            SELECT seq,root_id AS subject,{run_column} AS run_id,created_at,{payload} AS body FROM {table}
         ), old_rows AS (
            SELECT *,{key} AS match_key,row_number() OVER (PARTITION BY {key} ORDER BY seq) AS occurrence FROM old
         ), event_rows AS (
            SELECT seq,{key} AS match_key,row_number() OVER (PARTITION BY {key} ORDER BY seq) AS occurrence
            FROM events WHERE kind=?1 AND json_valid(body)
         ), matches AS MATERIALIZED (
            SELECT e.seq,o.subject,o.run_id,o.created_at,o.seq AS ledger_order
            FROM old_rows o JOIN event_rows e USING(match_key,occurrence)
         )
         UPDATE events SET (ledger_root_id,ledger_run_id,ledger_at,ledger_order) =
             (SELECT subject,run_id,created_at,ledger_order FROM matches m WHERE m.seq=events.seq)
         WHERE seq IN (SELECT seq FROM matches)",
    ), [kind])?;
    tx.execute(&format!(
        "INSERT INTO events(kind,subject,body,at,ledger_root_id,ledger_run_id,ledger_order,ledger_internal)
         SELECT ?1,root_id,{payload},created_at,root_id,{run_column},seq,1 FROM {table} l
         WHERE NOT EXISTS(SELECT 1 FROM events e WHERE e.kind=?1 AND e.ledger_order=l.seq)
         ORDER BY seq",
    ), [kind])?;
    tx.execute_batch(&format!("DROP TABLE {table}"))?;
    Ok(())
}

fn has_table(tx: &Transaction<'_>, table: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?)",
        [table],
        |row| row.get(0),
    )?)
}

fn has_column(tx: &Transaction<'_>, table: &str, column: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?) WHERE name=?)",
        [table, column],
        |row| row.get(0),
    )?)
}
