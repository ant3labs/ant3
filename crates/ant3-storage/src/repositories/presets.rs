//! SQL helpers for preset and plugin configuration persistence.

use crate::PResult;
use rusqlite::{OptionalExtension as _, Transaction, params};

pub fn prompt_bundle_tx(
    tx: &Transaction<'_>,
    id: &str,
    version: &str,
) -> PResult<Option<(String, String)>> {
    Ok(tx
        .query_row(
            "SELECT body,digest FROM plugins WHERE id=? AND version=? AND kind='prompt-bundle'",
            params![id, version],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub fn active_definition_tx(
    tx: &Transaction<'_>,
    name: &str,
    version: &str,
) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT body FROM presets WHERE name=? AND version=? AND retired=0",
            params![name, version],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn saved_configuration_tx(tx: &Transaction<'_>, key: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row("SELECT value FROM settings WHERE key=?", [key], |row| {
            row.get(0)
        })
        .optional()?)
}

pub fn delete_configuration_tx(tx: &Transaction<'_>, key: &str) -> PResult<()> {
    tx.execute("DELETE FROM settings WHERE key=?", [key])?;
    Ok(())
}

pub fn upsert_configuration_tx(
    tx: &Transaction<'_>,
    key: &str,
    body: &str,
    at: i64,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO settings(key,value,updated_at) VALUES(?,?,?)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",
        params![key, body, at],
    )?;
    Ok(())
}

pub fn retire_preset_tx(tx: &Transaction<'_>, name: &str, version: &str) -> PResult<()> {
    tx.execute(
        "UPDATE presets SET retired=1 WHERE name=? AND version=? AND retired=0",
        params![name, version],
    )?;
    Ok(())
}

pub fn preset_record(
    tx: &Transaction<'_>,
    name: &str,
    version: &str,
) -> PResult<Option<(String, bool)>> {
    Ok(tx
        .query_row(
            "SELECT body,retired FROM presets WHERE name=? AND version=?",
            params![name, version],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub struct PresetPublishResult {
    pub body: String,
    pub retired: bool,
    pub inserted: bool,
}

pub fn preset_exists(tx: &Transaction<'_>, name: &str, version: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM presets WHERE name=? AND version=?)",
        params![name, version],
        |row| row.get(0),
    )?)
}

pub fn preset_delete_blocked(tx: &Transaction<'_>, name: &str, version: &str) -> PResult<bool> {
    let active_tasks = tx.query_row(
        "SELECT count(*) FROM board_tasks WHERE state NOT IN ('completed','failed','blocked','cancelled','interrupted') AND preset_name=? AND preset_version=?",
        params![name, version],
        |row| row.get::<_, i64>(0),
    )?;
    let active_reviews = tx.query_row(
        "SELECT count(*) FROM board_tasks WHERE state NOT IN ('completed','failed','blocked','cancelled','interrupted') AND json_extract(verification,'$.preset_name')=? AND json_extract(verification,'$.preset_version')=?",
        params![name, version],
        |row| row.get::<_, i64>(0),
    )?;
    let pending_followups = tx.query_row(
        "SELECT count(*) FROM board_settlement_followups f JOIN board_tasks t ON t.id=f.task_id WHERE json_extract(t.verification,'$.preset_name')=? AND json_extract(t.verification,'$.preset_version')=?",
        params![name, version],
        |row| row.get::<_, i64>(0),
    )?;
    let active_audits = tx.query_row(
        "SELECT count(*) FROM board_verifications WHERE state IN ('pending','running') AND preset_name=? AND preset_version=?",
        params![name, version],
        |row| row.get::<_, i64>(0),
    )?;
    let active_instances = tx.query_row(
        "SELECT count(*) FROM instances i WHERE i.preset_name=? AND i.preset_version=? AND i.state!='terminated' AND (i.state NOT IN ('ready','suspended') OR EXISTS(SELECT 1 FROM runs r WHERE r.instance_id=i.id AND r.state IN ('queued','running','waiting')))",
        params![name, version],
        |row| row.get::<_, i64>(0),
    )?;
    Ok(active_tasks + active_reviews + pending_followups + active_audits + active_instances > 0)
}

pub fn insert_preset(
    tx: &Transaction<'_>,
    name: &str,
    version: &str,
    body: &str,
    at: i64,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO presets(name,version,body,created_at) VALUES(?,?,?,?)",
        params![name, version, body, at],
    )?;
    Ok(())
}

pub fn copy_legacy_preset(
    tx: &Transaction<'_>,
    target: &str,
    source: &str,
    version: &str,
) -> PResult<bool> {
    Ok(tx.execute(
        "INSERT OR IGNORE INTO presets(name,version,body,created_at)
         SELECT ?1,version,json_set(body,'$.name',?1),created_at FROM presets
         WHERE name=?2 AND version=?3 AND retired=0",
        params![target, source, version],
    )? != 0)
}

pub fn copy_configuration(tx: &Transaction<'_>, target: &str, source: &str) -> PResult<()> {
    tx.execute(
        "INSERT OR IGNORE INTO settings(key,value,updated_at)
         SELECT ?1,value,updated_at FROM settings WHERE key=?2",
        params![target, source],
    )?;
    Ok(())
}

pub struct PresetRetireResult {
    pub terminated_instances: usize,
    pub terminated_fleets: usize,
}

/// Refresh execution selections of wandering fleets. Busy instances keep the
/// snapshot of admitted work; ready instances adopt the fleet for new claims.
pub fn refresh_wandering_runtime_tx(tx: &Transaction<'_>) -> PResult<()> {
    tx.execute(
        "UPDATE fleets AS f SET snapshot=json_set(f.snapshot,
            '$.configuration.model',s.value->'$.model',
            '$.configuration.agent',s.value->'$.agent',
            '$.configuration.agent_only',json(coalesce(s.value->'$.agent_only','false')),
            '$.configuration.tool_groups',s.value->'$.tool_groups',
            '$.configuration.skills',s.value->'$.skills') FROM settings s
         WHERE f.wandering=1 AND f.state!='terminated'
           AND s.key='preset-configuration:' || f.preset_name || '@' || f.preset_version
           AND (json_extract(f.snapshot,'$.configuration.model') IS NOT json_extract(s.value,'$.model')
             OR json_extract(f.snapshot,'$.configuration.agent') IS NOT json_extract(s.value,'$.agent')
             OR coalesce(json_extract(f.snapshot,'$.configuration.agent_only'),0) != coalesce(json_extract(s.value,'$.agent_only'),0)
             OR json_extract(f.snapshot,'$.configuration.tool_groups') IS NOT json_extract(s.value,'$.tool_groups')
             OR json_extract(f.snapshot,'$.configuration.skills') IS NOT json_extract(s.value,'$.skills'))",
        [],
    )?;
    tx.execute(
        "UPDATE instances AS i SET snapshot=f.snapshot FROM fleets f
         WHERE f.id=i.fleet_id AND f.wandering=1 AND i.state='ready'
           AND i.snapshot!=f.snapshot",
        [],
    )?;
    Ok(())
}

impl crate::Database {
    pub fn preset_record(&self, name: &str, version: &str) -> PResult<Option<(String, bool)>> {
        self.transaction(|tx| preset_record(tx, name, version))
    }

    pub fn publish_preset(
        &self,
        name: &str,
        version: &str,
        body: &str,
        configuration: Option<&str>,
        event_body: &serde_json::Value,
        at: i64,
    ) -> PResult<PresetPublishResult> {
        self.immediate_transaction(|tx| {
            if let Some((body, retired)) = preset_record(tx, name, version)? {
                return Ok(PresetPublishResult {
                    body,
                    retired,
                    inserted: false,
                });
            }
            insert_preset(tx, name, version, body, at)?;
            if let Some(configuration) = configuration {
                upsert_configuration_tx(
                    tx,
                    &format!("preset-configuration:{name}@{version}"),
                    configuration,
                    at,
                )?;
                refresh_wandering_runtime_tx(tx)?;
            }
            crate::repositories::events::append_tx(tx, "preset.published", name, event_body, at)?;
            Ok(PresetPublishResult {
                body: body.to_owned(),
                retired: false,
                inserted: true,
            })
        })
    }

    pub fn active_definition(&self, name: &str, version: &str) -> PResult<Option<String>> {
        self.transaction(|tx| active_definition_tx(tx, name, version))
    }

    pub fn save_preset_runtime_configuration(&self, key: &str, body: &str, at: i64) -> PResult<()> {
        self.immediate_transaction(|tx| {
            upsert_configuration_tx(tx, key, body, at)?;
            refresh_wandering_runtime_tx(tx)
        })
    }

    pub fn prompt_bundle(&self, id: &str, version: &str) -> PResult<Option<(String, String)>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT body,digest FROM plugins WHERE id=? AND version=? AND kind='prompt-bundle'",
                rusqlite::params![id, version],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    pub fn seed_builtin_preset_compat(
        &self,
        legacy_name: &str,
        target_name: &str,
        version: &str,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let copied = copy_legacy_preset(tx, target_name, legacy_name, version)?;
            if copied {
                copy_configuration(
                    tx,
                    &format!("preset-configuration:{target_name}@{version}"),
                    &format!("preset-configuration:{legacy_name}@{version}"),
                )?;
            }
            retire_preset_tx(tx, legacy_name, version)
        })
    }

    pub fn preset_exists(&self, name: &str, version: &str) -> PResult<bool> {
        self.transaction(|tx| preset_exists(tx, name, version))
    }

    pub fn delete_preset(&self, name: &str, version: &str) -> PResult<PresetRetireResult> {
        self.immediate_transaction(|tx| {
            let Some((_, retired)) = preset_record(tx, name, version)? else {
                return Err(crate::fault(404, "preset_not_found"));
            };
            if retired {
                return Err(crate::fault(404, "preset_not_found"));
            }
            if preset_delete_blocked(tx, name, version)? {
                return Err(crate::fault(409, "preset_in_use"));
            }
            let at = crate::now();
            let fleets = {
                let mut statement = tx.prepare(
                    "SELECT id,state,revision FROM fleets WHERE preset_name=? AND preset_version=? AND state NOT IN ('terminated','completed') ORDER BY created_at,rowid",
                )?;
                statement
                    .query_map(params![name, version], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, i64>(2)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?
            };
            for (fleet, state, revision) in &fleets {
                let superseded =
                    crate::repositories::fleets::supersede_operations(tx, fleet, at)?;
                if superseded > 0 {
                    crate::repositories::events::append_tx(
                        tx,
                        "fleet.operations_superseded",
                        fleet,
                        &serde_json::json!({"reason":"preset_retired"}),
                        at,
                    )?;
                }
                tx.execute(
                    "UPDATE fleets SET desired_count=0,state='terminated',revision=? WHERE id=?",
                    params![revision + 1, fleet],
                )?;
                tx.execute(
                    "UPDATE fleet_slots SET enabled=0,fulfilled=0 WHERE fleet_id=?",
                    [fleet],
                )?;
                crate::repositories::events::append_tx(
                    tx,
                    "fleet.reconciled",
                    fleet,
                    &serde_json::json!({
                        "from":state,
                        "to":"terminated",
                        "current_count":0,
                        "desired_count":0,
                        "reason":"preset_retired"
                    }),
                    at,
                )?;
            }
            let idle_instances = {
                let mut statement = tx.prepare(
                    "SELECT id,state FROM instances WHERE preset_name=? AND preset_version=? AND state IN ('ready','suspended') ORDER BY created_at,id",
                )?;
                statement
                    .query_map(params![name, version], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })?
                    .collect::<Result<Vec<_>, _>>()?
            };
            for (instance, state) in &idle_instances {
                tx.execute(
                    "UPDATE instances SET state='terminated' WHERE id=?",
                    [instance],
                )?;
                crate::repositories::events::append_tx(
                    tx,
                    "instance.transitioned",
                    instance,
                    &serde_json::json!({
                        "from":state,
                        "to":"terminated",
                        "reason":"preset_retired"
                    }),
                    at,
                )?;
            }
            retire_preset_tx(tx, name, version)?;
            delete_configuration_tx(tx, &format!("preset-configuration:{name}@{version}"))?;
            Ok(PresetRetireResult {
                terminated_instances: idle_instances.len(),
                terminated_fleets: fleets.len(),
            })
        })
    }

    pub fn preset_configuration(&self, key: &str) -> PResult<Option<String>> {
        self.transaction(|tx| saved_configuration_tx(tx, key))
    }
}
