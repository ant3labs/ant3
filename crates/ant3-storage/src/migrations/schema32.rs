use crate::error::{PResult, fault};
use rusqlite::{Transaction, params};

pub(super) fn migrate(tx: &Transaction<'_>, version: i64) -> PResult<()> {
    for (table, first_column, ddl) in [
        (
            "instances",
            "slot",
            "ALTER TABLE instances ADD COLUMN slot INTEGER;
             ALTER TABLE instances ADD COLUMN generation INTEGER;",
        ),
        (
            "board_tasks",
            "routing_order",
            "ALTER TABLE board_tasks ADD COLUMN routing_order INTEGER;
             ALTER TABLE board_tasks ADD COLUMN routing_attempts INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE board_tasks ADD COLUMN routing_retry_at INTEGER;
             ALTER TABLE board_tasks ADD COLUMN routing_state TEXT;
             ALTER TABLE board_tasks ADD COLUMN routing_error TEXT;
             ALTER TABLE board_tasks ADD COLUMN routing_model TEXT;
             ALTER TABLE board_tasks ADD COLUMN energy_budget INTEGER;
             ALTER TABLE board_tasks ADD COLUMN energy_reserved INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE board_tasks ADD COLUMN energy_spent INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE board_tasks ADD COLUMN energy_refunded INTEGER NOT NULL DEFAULT 0;",
        ),
        (
            "plugins",
            "kind",
            "ALTER TABLE plugins ADD COLUMN kind TEXT NOT NULL DEFAULT 'prompt-bundle'
                CHECK(kind IN ('prompt-bundle','process'));
             ALTER TABLE plugins ADD COLUMN state TEXT;
             ALTER TABLE plugins ADD COLUMN health_at INTEGER;
             ALTER TABLE plugins ADD COLUMN health_error TEXT;",
        ),
        (
            "board_verifications",
            "read_ranges",
            "ALTER TABLE board_verifications ADD COLUMN read_ranges TEXT NOT NULL DEFAULT '[]';",
        ),
        (
            "messages",
            "delivery_state",
            "ALTER TABLE messages ADD COLUMN delivery_state TEXT NOT NULL DEFAULT 'pending';
             ALTER TABLE messages ADD COLUMN delivery_attempts INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE messages ADD COLUMN delivered_at INTEGER;
             ALTER TABLE messages ADD COLUMN delivery_error TEXT;
             ALTER TABLE messages ADD COLUMN delivery_resolution TEXT;
             ALTER TABLE messages ADD COLUMN delivery_resolved_at INTEGER;
             ALTER TABLE messages ADD COLUMN inbox_state TEXT;
             ALTER TABLE messages ADD COLUMN inbox_run_id TEXT REFERENCES runs(id);
             ALTER TABLE messages ADD COLUMN received_at INTEGER;
             ALTER TABLE messages ADD COLUMN ack_at INTEGER;
             ALTER TABLE messages ADD COLUMN finished_at INTEGER;
             ALTER TABLE messages ADD COLUMN inbox_error TEXT;
             ALTER TABLE messages ADD COLUMN inbox_resolution TEXT;
             ALTER TABLE messages ADD COLUMN inbox_resolved_at INTEGER;",
        ),
    ] {
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?) WHERE name=?)",
            params![table, first_column],
            |row| row.get(0),
        )?;
        if !exists {
            tx.execute_batch(ddl)?;
        }
    }

    // Each detached record must agree with the owner whose duplicate field is retired.
    for (table, invalid_rows) in [
        (
            "instance_allocations",
            "SELECT EXISTS(SELECT 1 FROM instance_allocations a
                LEFT JOIN instances i ON i.id=a.instance_id
                LEFT JOIN fleets f ON f.id=a.fleet_id
                WHERE i.id IS NULL OR f.id IS NULL OR i.fleet_id<>a.fleet_id)",
        ),
        (
            "message_inbox",
            "SELECT EXISTS(SELECT 1 FROM message_inbox i
                LEFT JOIN messages m ON m.id=i.message_id
                WHERE m.id IS NULL OR m.recipient_id<>i.recipient_id)",
        ),
        (
            "message_outbox",
            "SELECT EXISTS(SELECT 1 FROM messages m
                LEFT JOIN message_outbox o ON o.message_id=m.id WHERE o.message_id IS NULL)",
        ),
        (
            "process_plugins",
            "SELECT EXISTS(SELECT 1 FROM plugins p JOIN process_plugins x ON x.id=p.id)",
        ),
    ] {
        if has_table(tx, table)? && tx.query_row(invalid_rows, [], |row| row.get::<_, bool>(0))? {
            return Err(fault(500, &format!("inconsistent_{table}")));
        }
    }

    let scoped_commands: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('commands') WHERE name='scope')",
        [],
        |row| row.get(0),
    )?;
    if !scoped_commands {
        tx.execute_batch(
            "CREATE TABLE commands_new(
                scope TEXT NOT NULL, key TEXT NOT NULL, fingerprint TEXT NOT NULL,
                response TEXT NOT NULL, run_id TEXT REFERENCES runs(id), PRIMARY KEY(scope,key));
             INSERT INTO commands_new(scope,key,fingerprint,response)
                SELECT 'platform',key,fingerprint,response FROM commands;
             DROP TABLE commands;
             ALTER TABLE commands_new RENAME TO commands;",
        )?;
    }

    for (table, copy_rows) in [
        ("instance_allocations",
            "UPDATE instances SET (slot,generation) =
                (SELECT slot,generation FROM instance_allocations WHERE instance_id=instances.id)
             WHERE id IN (SELECT instance_id FROM instance_allocations);"),
        ("board_routing",
            "UPDATE board_tasks SET
                (routing_order,routing_attempts,routing_retry_at,routing_state,routing_error,routing_model) =
                (SELECT rowid,attempts,retry_at,state,error,model FROM board_routing WHERE task_id=board_tasks.id)
             WHERE id IN (SELECT task_id FROM board_routing);"),
        ("board_energy",
            "UPDATE board_tasks SET (energy_budget,energy_reserved,energy_spent,energy_refunded) =
                (SELECT budget,reserved,spent,refunded FROM board_energy WHERE root_id=board_tasks.id)
             WHERE id IN (SELECT root_id FROM board_energy);"),
        ("board_commands",
            "INSERT INTO commands(scope,key,fingerprint,response)
             SELECT 'board:' || scope,key,fingerprint,response FROM board_commands;"),
        ("workspace_commands",
            "INSERT INTO commands(scope,key,fingerprint,response,run_id)
             SELECT 'workspace:' || run_id,command_key,fingerprint,response,run_id FROM workspace_commands;"),
        ("process_plugins",
            "INSERT INTO plugins(id,version,body,digest,created_at,kind,state,health_at,health_error)
             SELECT id,version,body,digest,created_at,'process',state,health_at,health_error
             FROM process_plugins ORDER BY rowid;"),
        ("message_outbox",
            "UPDATE messages SET (delivery_state,delivery_attempts,delivered_at,delivery_error,delivery_resolution,delivery_resolved_at) =
                (SELECT state,attempts,delivered_at,error,resolution,resolved_at FROM message_outbox WHERE message_id=messages.id)
             WHERE id IN (SELECT message_id FROM message_outbox);"),
        ("message_inbox",
            "UPDATE messages SET (inbox_state,inbox_run_id,received_at,ack_at,finished_at,inbox_error,inbox_resolution,inbox_resolved_at) =
                (SELECT state,run_id,received_at,ack_at,finished_at,error,resolution,resolved_at FROM message_inbox WHERE message_id=messages.id)
             WHERE id IN (SELECT message_id FROM message_inbox);"),
        ("board_verification_reads",
            "UPDATE board_verifications SET read_ranges =
                (SELECT json_group_array(json_array(start_pos,end_pos) ORDER BY start_pos,end_pos)
                 FROM board_verification_reads WHERE verification_id=board_verifications.id)
             WHERE id IN (SELECT verification_id FROM board_verification_reads);"),
    ] {
        if has_table(tx, table)? {
            tx.execute_batch(copy_rows)?;
            tx.execute_batch(&format!("DROP TABLE {table}"))?;
        }
    }
    if version < 4 {
        // Database::open inferred the initial slots for instances predating Fleets.
        tx.execute_batch(
            "UPDATE instances SET (slot,generation) =
                (SELECT slot,generation FROM fleet_slots WHERE instance_id=instances.id)
             WHERE slot IS NULL AND id IN (SELECT instance_id FROM fleet_slots);",
        )?;
    }
    tx.execute_batch(
        "CREATE UNIQUE INDEX IF NOT EXISTS instances_allocation ON instances(fleet_id,slot,generation);
         CREATE UNIQUE INDEX IF NOT EXISTS board_tasks_routing_order ON board_tasks(routing_order) WHERE routing_order IS NOT NULL;
         CREATE INDEX IF NOT EXISTS board_tasks_active_routing ON board_tasks(routing_retry_at) WHERE routing_state='routing';
         CREATE UNIQUE INDEX IF NOT EXISTS messages_inbox_run ON messages(inbox_run_id) WHERE inbox_run_id IS NOT NULL;
         CREATE INDEX IF NOT EXISTS messages_pending_delivery ON messages(seq) WHERE delivery_state='pending';
         CREATE INDEX IF NOT EXISTS messages_inbox_recipient ON messages(recipient_id,inbox_state) WHERE inbox_state IS NOT NULL;",
    )?;
    Ok(())
}

fn has_table(tx: &Transaction<'_>, name: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?)",
        [name],
        |row| row.get(0),
    )?)
}
