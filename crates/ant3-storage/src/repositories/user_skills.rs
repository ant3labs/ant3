//! User-authored skill definitions shared by Board and direct Runs.
use crate::{Database, PResult, fault};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};

pub struct SkillRecord {
    pub name: String,
    pub description: String,
    pub instructions: String,
    pub revision: i64,
}

pub fn names(db: &Database) -> PResult<Vec<String>> {
    let connection = db.lock()?;
    let mut statement = connection.prepare("SELECT name FROM user_skills ORDER BY name")?;
    Ok(statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?)
}

pub fn names_tx(tx: &Transaction<'_>) -> PResult<Vec<String>> {
    let mut statement = tx.prepare("SELECT name FROM user_skills ORDER BY name")?;
    Ok(statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?)
}

pub fn records(tx: &Transaction<'_>) -> PResult<Vec<SkillRecord>> {
    let mut statement =
        tx.prepare("SELECT name,description,instructions,revision FROM user_skills ORDER BY name")?;
    Ok(statement
        .query_map([], |row| {
            Ok(SkillRecord {
                name: row.get(0)?,
                description: row.get(1)?,
                instructions: row.get(2)?,
                revision: row.get(3)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?)
}

impl Database {
    pub fn user_skill_records(&self) -> PResult<Vec<SkillRecord>> {
        let connection = self.lock()?;
        let mut statement =
            connection.prepare("SELECT name,description,instructions,revision FROM user_skills ORDER BY name")?;
        Ok(statement
            .query_map([], |row| {
                Ok(SkillRecord {
                    name: row.get(0)?,
                    description: row.get(1)?,
                    instructions: row.get(2)?,
                    revision: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }
}

pub fn detail(tx: &Transaction<'_>, name: &str) -> PResult<Value> {
    tx.query_row("SELECT description,instructions,revision FROM user_skills WHERE name=?",[name],
        |row|Ok(json!({"name":name,"description":row.get::<_,String>(0)?,"instructions":row.get::<_,String>(1)?,"revision":row.get::<_,i64>(2)?})))
        .optional()?.ok_or_else(||fault(404,"user_skill_not_found"))
}

pub fn summaries(tx: &Transaction<'_>) -> PResult<Vec<Value>> {
    let mut statement =
        tx.prepare("SELECT name,description,revision FROM user_skills ORDER BY name")?;
    Ok(statement.query_map([],|row|Ok(json!({"name":row.get::<_,String>(0)?,"description":row.get::<_,String>(1)?,"revision":row.get::<_,i64>(2)?})))?.collect::<Result<Vec<_>,_>>()?)
}

pub fn revision(tx: &Transaction<'_>, name: &str) -> PResult<i64> {
    Ok(tx
        .query_row(
            "SELECT revision FROM user_skills WHERE name=?",
            [name],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

pub fn save(
    tx: &Transaction<'_>,
    name: &str,
    description: &str,
    instructions: &str,
    revision: i64,
) -> PResult<()> {
    tx.execute("INSERT INTO user_skills(name,description,instructions,revision) VALUES(?,?,?,?)
        ON CONFLICT(name) DO UPDATE SET description=excluded.description,instructions=excluded.instructions,revision=excluded.revision",
        params![name,description,instructions,revision])?;
    Ok(())
}
