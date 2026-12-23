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
        let mut statement = connection.prepare(
            "SELECT name,description,instructions,revision FROM user_skills ORDER BY name",
        )?;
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

pub struct UserSkillCommand<'a> {
    pub scope: &'a str,
    pub key: &'a str,
    pub fingerprint: &'a str,
    pub name: &'a str,
    pub description: &'a str,
    pub instructions: &'a str,
    pub expected_revision: i64,
    pub max_skills: usize,
    pub at: i64,
}

impl Database {
    /// Return the authorization scope used by user-skill automation.
    /// Direct Runs use their own command scope. Board Runs must satisfy the
    /// normal Core-enabled, active-root and root-claim checks.
    pub fn skill_context(&self, run: &str) -> PResult<Option<(String, i64)>> {
        if self.direct_run_active(run)? {
            return Ok(Some((run.to_owned(), 0)));
        }
        self.board_skill_context(run)
    }

    pub fn board_skill_context(&self, run: &str) -> PResult<Option<(String, i64)>> {
        self.transaction(|tx| {
            if !crate::repositories::plugin_state::enabled(tx)? {
                return Ok(None);
            }
            let Some(scope) = crate::repositories::board::scope(tx, run)? else {
                return Ok(None);
            };
            if scope.state != "running"
                || scope.cancelled
                || scope.claimed.as_deref() != Some(scope.root.as_str())
                || crate::repositories::board_transitions::was_scheduled(tx, &scope.root)?
            {
                return Ok(None);
            }
            Ok(Some((
                scope.root.clone(),
                crate::repositories::board_transitions::current_turn(tx, &scope.root)?,
            )))
        })
    }

    pub fn user_skill_detail(&self, name: &str) -> PResult<Value> {
        let connection = self.lock()?;
        connection
            .query_row(
                "SELECT description,instructions,revision FROM user_skills WHERE name=?",
                [name],
                |row| {
                    Ok(json!({
                        "name":name,
                        "description":row.get::<_,String>(0)?,
                        "instructions":row.get::<_,String>(1)?,
                        "revision":row.get::<_,i64>(2)?
                    }))
                },
            )
            .optional()?
            .ok_or_else(|| fault(404, "user_skill_not_found"))
    }

    pub fn user_skill_summaries(&self) -> PResult<Vec<Value>> {
        let connection = self.lock()?;
        let mut statement = connection
            .prepare("SELECT name,description,revision FROM user_skills ORDER BY name")?;
        statement
            .query_map([], |row| {
                Ok(json!({
                    "name":row.get::<_,String>(0)?,
                    "description":row.get::<_,String>(1)?,
                    "revision":row.get::<_,i64>(2)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    pub fn save_user_skill_command(&self, command: UserSkillCommand<'_>) -> PResult<Value> {
        self.immediate_transaction(|tx| {
            if let Some(value) = crate::repositories::board_transitions::replay(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
            )? {
                return Ok(value);
            }
            let current = revision(tx, command.name)?;
            if current != command.expected_revision {
                return Err(fault(409, "skill_revision_conflict"));
            }
            if current == 0 && names_tx(tx)?.len() >= command.max_skills {
                return Err(fault(409, "user_skill_limit"));
            }
            let revision = current + 1;
            save(
                tx,
                command.name,
                command.description,
                command.instructions,
                revision,
            )?;
            let result = json!({
                "name":command.name,
                "revision":revision,
                "available_from":"next_run"
            });
            crate::repositories::events::append_tx(
                tx,
                "skill.saved",
                command.name,
                &result,
                command.at,
            )?;
            crate::repositories::board_transitions::receipt(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
                result,
            )
        })
    }
}
