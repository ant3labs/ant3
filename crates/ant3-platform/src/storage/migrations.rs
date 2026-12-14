//! Product data corrections applied in the schema upgrade transaction.
use crate::domain::*;
use rusqlite::{Transaction, params};
use serde_json::Value;

pub(super) fn apply(tx: &Transaction<'_>, version: i64) -> PResult<()> {
    // Provider outages do not measure a preset's ability. Keep billed
    // energy and run history while removing the old capability penalty.
    if version < 29 {
        crate::division::repair_provider_failures(tx)?;
    }
    if version < 39 {
        tx.execute(
            "INSERT OR IGNORE INTO colony_memory_documents(id,name,text)
             SELECT 'legacy','记忆',json_extract(value,'$') FROM settings
             WHERE key='colony_memory' AND json_type(value)='text'
               AND trim(json_extract(value,'$'),char(9,10,13,32))<>''",
            [],
        )?;
        tx.execute("DELETE FROM settings WHERE key='colony_memory'", [])?;
    }
    if version < 40 {
        retire_codex_presets(tx)?;
    }
    if version < 41 {
        crate::colony_environment::migrate_colony_index_exclusions(tx)?;
    }
    if version < 44 {
        tx.execute_batch("UPDATE settings SET value=json_remove(value,'$.idle_burn_per_min','$.colony_budget') WHERE key='self_select';
           UPDATE settings SET value=json_remove(value,'$.reserve','$.tokens_per_energy') WHERE key='energy';")?;
        crate::colony_knowledge::repair_subjects(tx)?;
    }
    tx.execute(
        "UPDATE board_tasks SET energy_budget=? WHERE parent_id IS NULL AND energy_budget IS NULL",
        [crate::energy::ENERGY_DEFAULT],
    )?;
    Ok(())
}

fn retire_codex_presets(tx: &Transaction<'_>) -> PResult<()> {
    let has_retired: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('presets') WHERE name='retired')",
        [],
        |row| row.get(0),
    )?;
    if !has_retired {
        tx.execute_batch("ALTER TABLE presets ADD COLUMN retired INTEGER NOT NULL DEFAULT 0;")?;
    }

    let definitions = {
        let mut statement = tx.prepare(
            "SELECT p.name, p.version, p.body, s.value FROM presets p
             LEFT JOIN settings s ON s.key='preset-configuration:' || p.name || '@' || p.version
             WHERE p.retired=0",
        )?;
        statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
    };
    for (name, version, body, configuration) in definitions {
        let mut definition: Value = serde_json::from_str(&body)?;
        if let Some(configuration) = configuration {
            let mut configuration: Value = serde_json::from_str(&configuration)?;
            // Current built-in roles remain available with their other settings.
            if AntKind::from_preset(&name, &version).is_some()
                && let Some(plugins) = configuration["plugins"].as_array_mut()
            {
                let before = plugins.len();
                plugins.retain(|plugin| plugin["id"] != "external.codex");
                if before != plugins.len() {
                    tx.execute(
                        "UPDATE settings SET value=?,updated_at=? WHERE key=?",
                        params![
                            configuration.to_string(),
                            now(),
                            format!("preset-configuration:{name}@{version}")
                        ],
                    )?;
                }
            }
            definition["configuration"] = configuration;
        }
        if crate::presets::is_retired(&definition) {
            tx.execute(
                "UPDATE presets SET retired=1 WHERE name=? AND version=?",
                params![name, version],
            )?;
        }
    }

    // Instances retain foreign keys to their original templates. Drain the fleet
    // through the normal lifecycle and keep the stored definitions for history.
    tx.execute_batch(
        "UPDATE fleet_slots SET enabled=0 WHERE fleet_id IN (
            SELECT f.id FROM fleets f JOIN presets p
              ON p.name=f.preset_name AND p.version=f.preset_version
            WHERE p.retired=1 AND f.state IN ('provisioning','active'));
         UPDATE fleets SET state='draining', desired_count=0, revision=revision+1
         WHERE state IN ('provisioning','active') AND EXISTS (
            SELECT 1 FROM presets p
            WHERE p.name=fleets.preset_name AND p.version=fleets.preset_version AND p.retired=1);",
    )?;
    Ok(())
}
