//! SQLite schema and structural upgrades shared by runtime stores.
mod schema32;
mod schema33;
mod schema43;

use crate::PResult;
use rusqlite::{Transaction, params};

pub(super) fn upgrade(tx: &Transaction<'_>, version: i64) -> PResult<()> {
    // The fixed research template was removed; retire its tables on legacy databases.
    if version < 20 {
        tx.execute_batch("DROP TABLE IF EXISTS research_verification_policies; DROP TABLE IF EXISTS research_delegation_policies; DROP TABLE IF EXISTS research_members; DROP TABLE IF EXISTS research_jobs;")?;
    }
    // The explicit Goal DAG subsystem was removed; the shared task board is the
    // only coordination path. Retire its tables child-first so foreign keys hold.
    if version < 22 {
        tx.execute_batch(
            "DROP TABLE IF EXISTS workspace_verification_reads;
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
            DROP TABLE IF EXISTS goals;",
        )?;
        // Surviving tables lose their Goal linkage columns; rebuild them so
        // no foreign key keeps pointing at the retired goals table.
        let has: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name='goal_id')",
            [],
            |r| r.get(0),
        )?;
        if has {
            tx.execute_batch(
                "CREATE TABLE messages_new(seq INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT NOT NULL UNIQUE,sender_kind TEXT NOT NULL,sender_instance_id TEXT REFERENCES instances(id),source_run_id TEXT REFERENCES runs(id),recipient_id TEXT NOT NULL REFERENCES instances(id),text TEXT NOT NULL,correlation_id TEXT NOT NULL,causation_id TEXT REFERENCES messages_new(id),depth INTEGER NOT NULL,created_at INTEGER NOT NULL);
                INSERT INTO messages_new SELECT seq,id,sender_kind,sender_instance_id,source_run_id,recipient_id,text,correlation_id,causation_id,depth,created_at FROM messages ORDER BY seq;
                DROP TABLE messages; ALTER TABLE messages_new RENAME TO messages;
                CREATE INDEX IF NOT EXISTS messages_correlation ON messages(correlation_id,seq);
                CREATE INDEX IF NOT EXISTS messages_recipient ON messages(recipient_id,seq);
                CREATE INDEX IF NOT EXISTS messages_sender ON messages(sender_instance_id,seq);
                CREATE INDEX IF NOT EXISTS messages_source_run ON messages(source_run_id);",
            )?;
        }
        let has: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('workspace_artifacts') WHERE name='goal_id')",
            [],
            |r| r.get(0),
        )?;
        if has {
            tx.execute_batch(
                "CREATE TABLE workspace_artifacts_new(id TEXT PRIMARY KEY,instance_id TEXT NOT NULL REFERENCES instances(id),run_id TEXT NOT NULL REFERENCES runs(id),kind TEXT NOT NULL,name TEXT NOT NULL,path TEXT,media_type TEXT NOT NULL,content TEXT NOT NULL,digest TEXT NOT NULL,bytes INTEGER NOT NULL,created_at INTEGER NOT NULL);
                INSERT INTO workspace_artifacts_new SELECT id,instance_id,run_id,kind,name,path,media_type,content,digest,bytes,created_at FROM workspace_artifacts;
                DROP TABLE workspace_artifacts; ALTER TABLE workspace_artifacts_new RENAME TO workspace_artifacts;",
            )?;
        }
    }
    if version < 30 {
        tx.execute_batch("UPDATE settings SET value=json_set(value,'$.reserve',0,'$.tokens_per_energy',1,'$.default_budget',CASE json_extract(value,'$.default_budget') WHEN 100000 THEN 100000000 ELSE json_extract(value,'$.default_budget') END) WHERE key='energy';
            UPDATE settings SET value=json_set(value,'$.idle_burn_per_min',0,'$.pool_max',CASE json_extract(value,'$.pool_max') WHEN 8 THEN 64 ELSE json_extract(value,'$.pool_max') END) WHERE key='self_select';")?;
    }
    if version < 31 {
        migrate_inline_state(tx)?;
    }
    if version < 32 {
        schema32::migrate(tx, version)?;
    }
    if version < 33 {
        schema33::migrate(tx)?;
    }
    if version < 34 && tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='model_providers')",
        [], |row| row.get::<_, bool>(0),
    )? {
        tx.execute_batch(
            "INSERT INTO model_services(id,protocol,name,base_url,models,api_key,is_default)
             SELECT 'legacy-' || protocol, protocol,
               CASE protocol WHEN 'openai-responses' THEN 'OpenAI Responses'
                 WHEN 'openai-compatible' THEN 'OpenAI Chat' ELSE 'Anthropic Messages' END,
               rtrim(base_url,'/'), json_array(model), api_key,
               ROW_NUMBER() OVER (ORDER BY CASE protocol WHEN 'openai-responses' THEN 0
                 WHEN 'openai-compatible' THEN 1 ELSE 2 END) = 1
             FROM model_providers;
             DROP TABLE model_providers;"
        )?;
    }
    if version < 38 {
        let has_default_model: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('model_services') WHERE name='default_model')",
            [],
            |row| row.get(0),
        )?;
        if !has_default_model {
            tx.execute_batch("ALTER TABLE model_services ADD COLUMN default_model TEXT;")?;
        }
        tx.execute(
            "UPDATE model_services SET default_model=json_extract(models, '$[0]') WHERE default_model IS NULL",
            [],
        )?;
    }
    if version < 40 {
        let has_retired: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('presets') WHERE name='retired')",
            [],
            |row| row.get(0),
        )?;
        if !has_retired {
            tx.execute_batch("ALTER TABLE presets ADD COLUMN retired INTEGER NOT NULL DEFAULT 0;")?;
        }
    }
    if version < 43 {
        schema43::migrate(tx)?;
    }
    if version < 45 && !tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('board_tasks') WHERE name='review_level')",
        [], |row| row.get::<_, bool>(0),
    )? {
        tx.execute_batch("ALTER TABLE board_tasks ADD COLUMN review_level TEXT NOT NULL DEFAULT 'L3'
            CHECK(review_level IN ('L1','L2','L3','L4'));
            UPDATE board_tasks SET review_level='L1' WHERE collaboration=0;")?;
    }
    if version < 46 {
        let has_reasoning: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('model_services') WHERE name='reasoning')",
            [],
            |row| row.get(0),
        )?;
        if !has_reasoning {
            tx.execute_batch(
                "ALTER TABLE model_services ADD COLUMN reasoning TEXT NOT NULL DEFAULT '{}';",
            )?;
        }
        let has_options: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('model_services') WHERE name='options')",
            [],
            |row| row.get(0),
        )?;
        if !has_options {
            tx.execute_batch(
                "ALTER TABLE model_services ADD COLUMN options TEXT NOT NULL DEFAULT '{}';",
            )?;
        }
    }
    Ok(())
}

fn migrate_inline_state(tx: &Transaction<'_>) -> PResult<()> {
    for (table, column, ddl) in [
        (
            "board_tasks",
            "progress_run_id",
            "ALTER TABLE board_tasks ADD COLUMN progress_run_id TEXT REFERENCES runs(id);
             ALTER TABLE board_tasks ADD COLUMN progress_message TEXT;
             ALTER TABLE board_tasks ADD COLUMN progress_updated_at INTEGER;
             ALTER TABLE board_tasks ADD COLUMN retry_attempts INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE board_tasks ADD COLUMN rework_chain INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE board_tasks ADD COLUMN rework_not_before INTEGER;",
        ),
        (
            "instances",
            "expires_at",
            "ALTER TABLE instances ADD COLUMN expires_at INTEGER;",
        ),
        (
            "fleets",
            "wandering",
            "ALTER TABLE fleets ADD COLUMN wandering INTEGER NOT NULL DEFAULT 0;",
        ),
    ] {
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?) WHERE name=?)",
            params![table, column],
            |row| row.get(0),
        )?;
        if !exists {
            tx.execute_batch(ddl)?;
        }
    }

    for (table, move_rows) in [
        (
            "board_progress",
            "UPDATE board_tasks SET (progress_run_id,progress_message,progress_updated_at) =
                (SELECT run_id,message,updated_at FROM board_progress WHERE task_id=board_tasks.id)
             WHERE id IN (SELECT task_id FROM board_progress);
             DROP TABLE board_progress;",
        ),
        (
            "board_task_retries",
            "UPDATE board_tasks SET retry_attempts =
                (SELECT attempts FROM board_task_retries WHERE task_id=board_tasks.id)
             WHERE id IN (SELECT task_id FROM board_task_retries);
             DROP TABLE board_task_retries;",
        ),
        (
            "board_rework_chains",
            "UPDATE board_tasks SET (rework_chain,rework_not_before) =
                (SELECT chain,not_before FROM board_rework_chains WHERE task_id=board_tasks.id)
             WHERE id IN (SELECT task_id FROM board_rework_chains);
             DROP TABLE board_rework_chains;",
        ),
        (
            "instance_deadlines",
            "UPDATE instances SET expires_at =
                (SELECT d.expires_at FROM instance_deadlines d WHERE d.instance_id=instances.id)
             WHERE id IN (SELECT instance_id FROM instance_deadlines);
             DROP TABLE instance_deadlines;",
        ),
        (
            "wander_stock",
            "UPDATE fleets SET wandering=1 WHERE id IN (SELECT fleet_id FROM wander_stock);
             DROP TABLE wander_stock;",
        ),
    ] {
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?)",
            [table],
            |row| row.get(0),
        )?;
        if exists {
            tx.execute_batch(move_rows)?;
        }
    }
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS instances_expiry ON instances(expires_at)
         WHERE state!='terminated' AND expires_at IS NOT NULL;",
    )?;
    Ok(())
}
