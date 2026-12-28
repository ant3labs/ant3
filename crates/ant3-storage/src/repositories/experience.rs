//! Persisted and mirrored Preset experience.
use crate::PResult;
use rusqlite::{OptionalExtension, Transaction, params};

pub struct Experience {
    pub name: String,
    pub version: String,
    pub successes: u32,
    pub failures: u32,
    pub energy_spent: i64,
}

pub fn record(
    tx: &Transaction<'_>,
    name: &str,
    version: &str,
    successes: i64,
    failures: i64,
    energy: i64,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO preset_experience(preset_name,preset_version,successes,failures,energy_spent) VALUES(?,?,?,?,?)
         ON CONFLICT(preset_name,preset_version) DO UPDATE SET successes=successes+excluded.successes,failures=failures+excluded.failures,energy_spent=energy_spent+excluded.energy_spent",
        params![name, version, successes, failures, energy],
    )?;
    Ok(())
}

pub fn stats(tx: &Transaction<'_>, name: &str, version: &str) -> PResult<(u32, u32, i64)> {
    Ok(tx.query_row(
        "SELECT successes,failures,energy_spent FROM swarm_experience WHERE preset_name=? AND preset_version=?",
        params![name, version], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).optional()?.unwrap_or_default())
}

pub fn list(tx: &Transaction<'_>) -> PResult<Vec<Experience>> {
    let mut statement = tx.prepare("SELECT preset_name,preset_version,successes,failures,energy_spent FROM swarm_experience ORDER BY preset_name,preset_version")?;
    Ok(statement
        .query_map([], |row| {
            Ok(Experience {
                name: row.get(0)?,
                version: row.get(1)?,
                successes: row.get(2)?,
                failures: row.get(3)?,
                energy_spent: row.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?)
}

impl crate::Database {
    pub fn experience_stats(&self, name: &str, version: &str) -> PResult<(u32, u32, i64)> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT successes,failures,energy_spent FROM swarm_experience WHERE preset_name=? AND preset_version=?",
                params![name, version],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
            .unwrap_or_default())
    }

    pub fn experience_list(&self) -> PResult<Vec<Experience>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT preset_name,preset_version,successes,failures,energy_spent FROM swarm_experience ORDER BY preset_name,preset_version",
        )?;
        statement
            .query_map([], |row| {
                Ok(Experience {
                    name: row.get(0)?,
                    version: row.get(1)?,
                    successes: row.get(2)?,
                    failures: row.get(3)?,
                    energy_spent: row.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    pub fn active_experience_list(&self) -> PResult<Vec<Experience>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT e.preset_name,e.preset_version,e.successes,e.failures,e.energy_spent
             FROM swarm_experience e
             JOIN presets p ON p.name=e.preset_name AND p.version=e.preset_version
             WHERE p.retired=0
             ORDER BY e.preset_name,e.preset_version",
        )?;
        statement
            .query_map([], |row| {
                Ok(Experience {
                    name: row.get(0)?,
                    version: row.get(1)?,
                    successes: row.get(2)?,
                    failures: row.get(3)?,
                    energy_spent: row.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(Into::into)
    }
}

pub fn active_presets(tx: &Transaction<'_>) -> PResult<Vec<Experience>> {
    let mut statement = tx.prepare(
        "SELECT p.name,p.version,coalesce(e.successes,0),coalesce(e.failures,0),coalesce(e.energy_spent,0)
         FROM presets p LEFT JOIN swarm_experience e ON e.preset_name=p.name AND e.preset_version=p.version
         WHERE p.retired=0 ORDER BY p.name,p.version",
    )?;
    Ok(statement
        .query_map([], |row| {
            Ok(Experience {
                name: row.get(0)?,
                version: row.get(1)?,
                successes: row.get(2)?,
                failures: row.get(3)?,
                energy_spent: row.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?)
}
