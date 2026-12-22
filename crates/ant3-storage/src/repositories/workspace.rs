//! Storage-owned workspace authorization and artifact read models.
use crate::PResult;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;

const META: &str = "json_object('id',a.id,'instance_id',a.instance_id,'run_id',a.run_id,'kind',a.kind,'name',a.name,'path',a.path,'media_type',a.media_type,'digest',a.digest,'bytes',a.bytes,'created_at',a.created_at,'source_state',r.state)";

pub fn instance_for_run(tx: &Transaction<'_>, run: &str) -> PResult<String> {
    Ok(tx.query_row("SELECT i.id FROM runs r JOIN instances i ON i.id=r.instance_id WHERE r.id=? AND r.state='running' AND r.cancel_requested=0 AND i.state='busy'", [run], |row| row.get(0))?)
}

pub fn owner_task(tx: &Transaction<'_>, instance: &str) -> PResult<Option<String>> {
    Ok(tx.query_row("SELECT claimed_task_id FROM board_members WHERE instance_id=? AND claimed_task_id IS NOT NULL", [instance], |row| row.get(0)).optional()?)
}

pub fn task_peers(tx: &Transaction<'_>, task: &str) -> PResult<Vec<String>> {
    let mut statement=tx.prepare("SELECT instance_id FROM board_members WHERE claimed_task_id=? ORDER BY invitation_order DESC,rowid DESC")?;
    statement.query_map([task], |row| row.get(0))?.collect::<Result<Vec<_>,_>>().map_err(Into::into)
}

pub fn catalog(tx: &Transaction<'_>) -> PResult<Vec<Value>> {
    let mut statement=tx.prepare("SELECT json_object('id',i.id,'preset_name',i.preset_name,'state',i.state,'artifact_count',(SELECT count(*) FROM workspace_artifacts a WHERE a.instance_id=i.id)) FROM instances i ORDER BY i.created_at DESC LIMIT 200")?;
    statement.query_map([], |row| row.get::<_,String>(0))?.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
}

pub fn artifacts(tx: &Transaction<'_>, instance: Option<&str>, limit: usize) -> PResult<Vec<String>> {
    let mut statement=if let Some(_instance) = instance {
        tx.prepare(&format!("SELECT {META} FROM workspace_artifacts a JOIN runs r ON r.id=a.run_id WHERE a.instance_id=? ORDER BY a.created_at DESC LIMIT {limit}"))?
    } else {
        tx.prepare(&format!("SELECT {META} FROM workspace_artifacts a JOIN runs r ON r.id=a.run_id ORDER BY a.created_at DESC,a.id LIMIT {limit}"))?
    };
    if let Some(instance)=instance { statement.query_map([instance], |row| row.get::<_,String>(0))?.collect::<Result<Vec<_>,_>>().map_err(Into::into) } else { statement.query_map([], |row| row.get::<_,String>(0))?.collect::<Result<Vec<_>,_>>().map_err(Into::into) }
}

pub fn artifact_data(tx: &Transaction<'_>, id: &str) -> PResult<Option<(String,Vec<u8>)>> {
    Ok(tx.query_row(&format!("SELECT {META},CAST(a.content AS BLOB) FROM workspace_artifacts a JOIN runs r ON r.id=a.run_id WHERE a.id=?"), [id], |row| Ok((row.get(0)?,row.get(1)?))).optional()?)
}

pub fn artifact_metadata(tx: &Transaction<'_>, id: &str) -> PResult<Option<(String,i64)>> {
    Ok(tx.query_row(&format!("SELECT {META},a.rowid FROM workspace_artifacts a JOIN runs r ON r.id=a.run_id WHERE a.id=?"), [id], |row| Ok((row.get(0)?,row.get(1)?))).optional()?)
}

pub fn shared_instance(tx: &Transaction<'_>, first: &str, second: &str) -> PResult<bool> {
    Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM board_members a JOIN board_members b USING(root_id) WHERE a.instance_id=? AND b.instance_id=?)", params![first,second], |row| row.get(0))?)
}
