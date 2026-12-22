//! Storage-owned audit verification persistence and read models.
use crate::{PResult, error::fault};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;

pub fn detail(tx: &Transaction<'_>, id: &str) -> PResult<Value> {
    let row: String = tx.query_row(
        "SELECT json_object('id',id,'task_id',task_id,'review_level',(SELECT review_level FROM board_tasks WHERE id=board_verifications.task_id AND verification IS NULL),'attempt',attempt,'state',state,'preset_name',preset_name,'preset_version',preset_version,'max_auto_reworks',max_auto_reworks,'evidence_digest',evidence_digest,'acceptance',acceptance,'fleet_id',fleet_id,'instance_id',instance_id,'run_id',run_id,'verdict',json(verdict),'auto_rework',auto_rework,'error',error,'created_at',created_at,'finished_at',finished_at,'expires_at',expires_at) FROM board_verifications WHERE id=?",
        [id], |row| row.get(0),
    ).optional()?.ok_or_else(|| fault(404, "board_verification_not_found"))?;
    Ok(serde_json::from_str(&row)?)
}

pub fn ids_for_task(tx: &Transaction<'_>, task: &str) -> PResult<Vec<String>> {
    let mut statement = tx.prepare("SELECT id FROM board_verifications WHERE task_id=? ORDER BY attempt")?;
    statement.query_map([task], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

pub fn turn_counts(tx: &Transaction<'_>, task: &str, start: i64) -> PResult<(i64, i64)> {
    Ok(tx.query_row(
        "SELECT count(*),coalesce(sum(v.auto_rework),0) FROM board_verifications v
         WHERE v.task_id=?1 AND (?2=0 OR v.id IN (SELECT json_extract(body,'$.id') FROM events WHERE subject=?1 AND kind='board.audit_requested' AND seq>?2))",
        params![task, start], |row| Ok((row.get(0)?, row.get(1)?)),
    )?)
}

pub fn next_attempt(tx: &Transaction<'_>, task: &str) -> PResult<i64> {
    Ok(tx.query_row("SELECT count(*)+1 FROM board_verifications WHERE task_id=?", [task], |row| row.get(0))?)
}

pub struct VerificationInsert<'a> {
    pub id: &'a str,
    pub task: &'a str,
    pub attempt: i64,
    pub preset_name: &'a str,
    pub preset_version: &'a str,
    pub max_auto_reworks: usize,
    pub evidence: &'a str,
    pub digest: &'a str,
    pub acceptance: &'a str,
    pub created_at: i64,
    pub expires_at: i64,
}

pub fn insert_verification(tx: &Transaction<'_>, input: VerificationInsert<'_>) -> PResult<()> {
    tx.execute(
        "INSERT INTO board_verifications(id,task_id,attempt,state,preset_name,preset_version,max_auto_reworks,evidence,evidence_digest,acceptance,created_at,expires_at) VALUES(?,?,?,'pending',?,?,?,?,?,?,?,?)",
        params![input.id, input.task, input.attempt, input.preset_name, input.preset_version, input.max_auto_reworks, input.evidence, input.digest, input.acceptance, input.created_at, input.expires_at],
    )?;
    Ok(())
}

pub fn set_verdict(tx: &Transaction<'_>, id: &str, verdict: &Value) -> PResult<()> {
    tx.execute("UPDATE board_verifications SET verdict=? WHERE id=?", params![verdict.to_string(), id])?;
    Ok(())
}

pub fn pending_ids(tx: &Transaction<'_>) -> PResult<Vec<String>> {
    let mut statement = tx.prepare(
        "SELECT id FROM board_verifications WHERE state='pending' AND expires_at<=? ORDER BY expires_at,id LIMIT 32",
    )?;
    statement.query_map([crate::now()], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

pub fn active_ids(tx: &Transaction<'_>) -> PResult<Vec<String>> {
    let mut statement = tx.prepare("SELECT id FROM board_verifications WHERE state IN ('pending','running') ORDER BY created_at,rowid")?;
    statement.query_map([], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

pub fn source_digest(tx: &Transaction<'_>, id: &str) -> PResult<Option<String>> {
    Ok(tx.query_row(
        "SELECT json_extract(evidence,'$.source_digest') FROM board_verifications WHERE id=?",
        [id], |row| row.get(0),
    )?)
}

pub fn authorized_run(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    Ok(tx.query_row(
        "SELECT id FROM board_verifications WHERE run_id=? AND state='running'",
        [run], |row| row.get(0),
    ).optional()?)
}

pub fn read_ranges(tx: &Transaction<'_>, verification: &str) -> PResult<Vec<(usize, usize)>> {
    let stored: String = tx.query_row(
        "SELECT coalesce(json_extract(evidence,'$.read_ranges'),'[]') FROM board_verifications WHERE id=?",
        [verification], |row| row.get(0),
    )?;
    Ok(serde_json::from_str(&stored)?)
}

pub fn verification_total(tx: &Transaction<'_>, verification: &str) -> PResult<usize> {
    Ok(tx.query_row(
        "SELECT coalesce(json_array_length(json_extract(evidence,'$.read_ranges')),0) FROM board_verifications WHERE id=?",
        [verification], |row| row.get(0),
    )?)
}

pub fn set_rework_reset(tx: &Transaction<'_>, task: &str) -> PResult<()> {
    tx.execute("UPDATE board_tasks SET rework_chain=0,rework_not_before=NULL WHERE id=?", [task])?;
    Ok(())
}

pub fn fleet_member(tx: &Transaction<'_>, fleet: &str) -> PResult<Option<(String, String)>> {
    Ok(tx.query_row(
        "SELECT i.id,i.state FROM fleet_slots s JOIN instances i ON i.id=s.instance_id WHERE s.fleet_id=?",
        [fleet], |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?)
}

pub fn fleet_terminal(tx: &Transaction<'_>, fleet: &str) -> PResult<bool> {
    Ok(tx.query_row("SELECT state IN ('draining','terminated','completed') FROM fleets WHERE id=?", [fleet], |row| row.get(0))?)
}

pub fn instance_used(tx: &Transaction<'_>, instance: &str) -> PResult<bool> {
    Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM runs WHERE instance_id=?)", [instance], |row| row.get(0))?)
}

pub fn dispatch_run(
    tx: &Transaction<'_>,
    run: &str,
    instance: &str,
    input: &str,
    verification: &str,
    at: i64,
) -> PResult<()> {
    tx.execute("INSERT INTO runs(id,instance_id,state,input,created_at) VALUES(?,?,'queued',?,?)", params![run, instance, input, at])?;
    tx.execute("UPDATE instances SET state='busy' WHERE id=?", [instance])?;
    tx.execute("UPDATE board_verifications SET instance_id=?,run_id=?,state='running' WHERE id=?", params![instance, run, verification])?;
    Ok(())
}

pub fn run_state_cancel(tx: &Transaction<'_>, run: &str) -> PResult<(String, bool)> {
    Ok(tx.query_row("SELECT state,cancel_requested FROM runs WHERE id=?", [run], |row| Ok((row.get(0)?, row.get(1)?)))?)
}
