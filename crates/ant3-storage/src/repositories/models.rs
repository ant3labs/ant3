//! Storage records for configured model services.

use crate::{Database, PResult, fault};
use rusqlite::{OptionalExtension as _, params};

#[derive(Clone, Debug)]
pub struct ModelServiceRecord {
    pub id: String,
    pub protocol: String,
    pub name: String,
    pub base_url: String,
    pub models: String,
    pub has_key: bool,
    pub is_default: bool,
    pub default_model: String,
    pub api_key: String,
    pub reasoning: String,
    pub options: String,
    pub capacity: String,
}

pub struct ModelServiceWrite<'a> {
    pub id: &'a str,
    pub protocol: &'a str,
    pub name: &'a str,
    pub base_url: &'a str,
    pub models: &'a str,
    pub api_key: &'a str,
    pub default_model: &'a str,
    pub reasoning: &'a str,
    pub options: &'a str,
    pub capacity: Option<&'a str>,
    pub is_default: bool,
}

pub struct ProviderFields {
    pub protocol: String,
    pub base_url: String,
    pub api_key: String,
    pub models: String,
    pub options: String,
    pub capacity: String,
}

pub fn provider_fields_tx(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
) -> PResult<Option<ProviderFields>> {
    Ok(tx
        .query_row(
            "SELECT protocol,base_url,api_key,models,options,capacity FROM model_services WHERE id=?",
            [id],
            |row| {
                Ok(ProviderFields {
                    protocol: row.get(0)?, base_url: row.get(1)?, api_key: row.get(2)?,
                    models: row.get(3)?, options: row.get(4)?, capacity: row.get(5)?,
                })
            },
        )
        .optional()?)
}

fn record(row: &rusqlite::Row<'_>) -> rusqlite::Result<ModelServiceRecord> {
    Ok(ModelServiceRecord {
        id: row.get(0)?,
        protocol: row.get(1)?,
        name: row.get(2)?,
        base_url: row.get(3)?,
        models: row.get(4)?,
        has_key: row.get(5)?,
        is_default: row.get(6)?,
        default_model: row.get(7)?,
        api_key: row.get(8)?,
        reasoning: row.get(9)?,
        options: row.get(10)?,
        capacity: row.get(11)?,
    })
}

impl Database {
    pub fn provider_fields(&self, id: &str) -> PResult<Option<ProviderFields>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT protocol,base_url,api_key,models,options,capacity FROM model_services WHERE id=?",
                [id],
                |row| {
                    Ok(ProviderFields {
                        protocol: row.get(0)?, base_url: row.get(1)?, api_key: row.get(2)?,
                        models: row.get(3)?, options: row.get(4)?, capacity: row.get(5)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn prepare_model_experience_views(&self) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute_batch(
                "CREATE TEMP TABLE IF NOT EXISTS workshop_experience(
                    device TEXT, preset_name TEXT, preset_version TEXT, successes INTEGER,
                    failures INTEGER, energy_spent INTEGER,
                    PRIMARY KEY(device,preset_name,preset_version));
                 CREATE TEMP VIEW IF NOT EXISTS swarm_experience AS
                 SELECT preset_name,preset_version,sum(successes) successes,
                    sum(failures) failures,sum(energy_spent) energy_spent FROM (
                    SELECT preset_name,preset_version,successes,failures,energy_spent
                        FROM preset_experience
                    UNION ALL
                    SELECT preset_name,preset_version,successes,failures,energy_spent
                        FROM workshop_experience
                 ) GROUP BY preset_name,preset_version;",
            )?;
            Ok(())
        })
    }

    pub fn model_service_records(&self) -> PResult<Vec<ModelServiceRecord>> {
        let connection = self.lock()?;
        let mut query = connection.prepare(
            "SELECT id,protocol,name,base_url,models,api_key != '',is_default,
                    default_model,api_key,reasoning,options,capacity
             FROM model_services ORDER BY is_default,rowid",
        )?;
        Ok(query
            .query_map([], record)?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn model_service_for_protocol(
        &self,
        protocol: &str,
    ) -> PResult<Option<ModelServiceRecord>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT id,protocol,name,base_url,models,api_key != '',is_default,
                        default_model,api_key,reasoning,options,capacity
                 FROM model_services WHERE protocol=?
                 ORDER BY is_default DESC,rowid DESC LIMIT 1",
                [protocol],
                record,
            )
            .optional()?)
    }

    pub fn model_service_key(
        &self,
        id: Option<&str>,
        protocol: &str,
        base_url: &str,
    ) -> PResult<String> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT api_key FROM model_services
                 WHERE id=? AND protocol=? AND rtrim(base_url,'/')=?",
                params![id, protocol, base_url],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or_default())
    }

    pub fn model_service_default_model(&self, id: &str) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT default_model FROM model_services WHERE id=?",
                [id],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn save_model_service(&self, input: &ModelServiceWrite<'_>) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let updated = tx.execute(
                "UPDATE model_services SET protocol=?,name=?,base_url=?,models=?,api_key=?,
                    default_model=?,reasoning=?,options=?,capacity=coalesce(?,capacity) WHERE id=?",
                params![
                    input.protocol,
                    input.name,
                    input.base_url,
                    input.models,
                    input.api_key,
                    input.default_model,
                    input.reasoning,
                    input.options,
                    input.capacity,
                    input.id
                ],
            )?;
            if updated == 0 {
                tx.execute(
                    "INSERT INTO model_services(id,protocol,name,base_url,models,api_key,
                        default_model,reasoning,options,capacity,is_default)
                     VALUES(?,?,?,?,?,?,?,?,?, coalesce(?, '{}'), ? AND NOT EXISTS(
                        SELECT 1 FROM model_services WHERE is_default=1))
                     ON CONFLICT(id) DO NOTHING",
                    params![
                        input.id,
                        input.protocol,
                        input.name,
                        input.base_url,
                        input.models,
                        input.api_key,
                        input.default_model,
                        input.reasoning,
                        input.options,
                        input.capacity,
                        input.is_default
                    ],
                )?;
            }
            Ok(())
        })
    }

    pub fn model_service_exists(&self, id: &str) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM model_services WHERE id=?)",
            [id],
            |row| row.get(0),
        )?)
    }

    pub fn delete_model_service(&self, id: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            if tx.execute("DELETE FROM model_services WHERE id=?", [id])? == 0 {
                return Err(fault(404, "model_service_missing"));
            }
            tx.execute(
                "UPDATE model_services SET is_default=1
                 WHERE id=(SELECT id FROM model_services ORDER BY rowid LIMIT 1)
                   AND NOT EXISTS(SELECT 1 FROM model_services WHERE is_default=1)",
                [],
            )?;
            Ok(())
        })
    }

    pub fn set_default_model_service(&self, id: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "UPDATE model_services SET is_default=0 WHERE is_default=1",
                [],
            )?;
            if tx.execute("UPDATE model_services SET is_default=1 WHERE id=?", [id])? == 0 {
                return Err(fault(404, "model_service_missing"));
            }
            Ok(())
        })
    }
}
