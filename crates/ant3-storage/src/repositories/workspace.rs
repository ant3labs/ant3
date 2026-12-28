//! Storage-owned workspace authorization and artifact read models.
use crate::PResult;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use uuid::Uuid;

const META: &str = "json_object('id',a.id,'instance_id',a.instance_id,'run_id',a.run_id,'kind',a.kind,'name',a.name,'path',a.path,'media_type',a.media_type,'digest',a.digest,'bytes',a.bytes,'created_at',a.created_at,'source_state',r.state)";

pub enum ArtifactContent {
    Null,
    Text(String),
    Blob(Vec<u8>),
}

pub fn instance_for_run(tx: &Transaction<'_>, run: &str) -> PResult<String> {
    Ok(tx.query_row("SELECT i.id FROM runs r JOIN instances i ON i.id=r.instance_id WHERE r.id=? AND r.state='running' AND r.cancel_requested=0 AND i.state='busy'", [run], |row| row.get(0))?)
}

pub fn owner_task(tx: &Transaction<'_>, instance: &str) -> PResult<Option<String>> {
    Ok(tx.query_row("SELECT claimed_task_id FROM board_members WHERE instance_id=? AND claimed_task_id IS NOT NULL", [instance], |row| row.get(0)).optional()?)
}

pub fn task_peers(tx: &Transaction<'_>, task: &str) -> PResult<Vec<String>> {
    let mut statement=tx.prepare("SELECT instance_id FROM board_members WHERE claimed_task_id=? ORDER BY invitation_order DESC,rowid DESC")?;
    statement
        .query_map([task], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn catalog(tx: &Transaction<'_>) -> PResult<Vec<Value>> {
    let mut statement=tx.prepare("SELECT json_object('id',i.id,'preset_name',i.preset_name,'state',i.state,'artifact_count',(SELECT count(*) FROM workspace_artifacts a WHERE a.instance_id=i.id)) FROM instances i ORDER BY i.created_at DESC LIMIT 200")?;
    statement
        .query_map([], |row| row.get::<_, String>(0))?
        .map(|row| Ok(serde_json::from_str(&row?)?))
        .collect()
}

pub fn artifacts(
    tx: &Transaction<'_>,
    instance: Option<&str>,
    limit: Option<usize>,
) -> PResult<Vec<String>> {
    let limit = limit.map_or_else(String::new, |limit| format!(" LIMIT {limit}"));
    let mut statement = if let Some(_instance) = instance {
        tx.prepare(&format!("SELECT {META} FROM workspace_artifacts a JOIN runs r ON r.id=a.run_id WHERE a.instance_id=? ORDER BY a.created_at DESC{limit}"))?
    } else {
        tx.prepare(&format!("SELECT {META} FROM workspace_artifacts a JOIN runs r ON r.id=a.run_id ORDER BY a.created_at DESC,a.id{limit}"))?
    };
    if let Some(instance) = instance {
        statement
            .query_map([instance], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(Into::into)
    } else {
        statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(Into::into)
    }
}

pub fn artifact_data(tx: &Transaction<'_>, id: &str) -> PResult<Option<(String, Vec<u8>)>> {
    Ok(tx.query_row(&format!("SELECT {META},CAST(a.content AS BLOB) FROM workspace_artifacts a JOIN runs r ON r.id=a.run_id WHERE a.id=?"), [id], |row| Ok((row.get(0)?,row.get(1)?))).optional()?)
}

pub fn artifact_metadata(tx: &Transaction<'_>, id: &str) -> PResult<Option<(String, i64)>> {
    Ok(tx.query_row(&format!("SELECT {META},a.rowid FROM workspace_artifacts a JOIN runs r ON r.id=a.run_id WHERE a.id=?"), [id], |row| Ok((row.get(0)?,row.get(1)?))).optional()?)
}

pub fn shared_instance(tx: &Transaction<'_>, first: &str, second: &str) -> PResult<bool> {
    Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM board_members a JOIN board_members b USING(root_id) WHERE a.instance_id=? AND b.instance_id=?)", params![first,second], |row| row.get(0))?)
}

pub fn claimed_root_for_run(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT root_id FROM board_members WHERE run_id=? AND claimed_task_id IS NOT NULL",
            [run],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn published_rows(
    tx: &Transaction<'_>,
    before: Option<i64>,
) -> PResult<Vec<(i64, String, Option<String>)>> {
    let mut statement=tx.prepare(&format!("SELECT a.rowid,{META},coalesce((SELECT m.root_id FROM board_members m WHERE m.run_id=r.id LIMIT 1),(SELECT t.root_id FROM board_tasks t WHERE t.run_id=r.id LIMIT 1)) FROM workspace_artifacts a JOIN runs r ON r.id=a.run_id WHERE a.rowid<coalesce(?,9223372036854775807) ORDER BY a.rowid DESC LIMIT 51"))?;
    statement
        .query_map([before], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

#[allow(clippy::too_many_arguments)]
pub fn insert_artifact_blob(
    tx: &Transaction<'_>,
    id: &str,
    instance: &str,
    run: &str,
    kind: &str,
    name: &str,
    path: Option<&str>,
    media: &str,
    len: u64,
    digest: &str,
    bytes: usize,
    at: i64,
) -> PResult<i64> {
    tx.execute("INSERT INTO workspace_artifacts(id,instance_id,run_id,kind,name,path,media_type,content,digest,bytes,created_at) VALUES(?,?,?,?,?,?,?,zeroblob(?),?,?,?)", rusqlite::params![id,instance,run,kind,name,path,media,len,digest,bytes,at])?;
    Ok(tx.last_insert_rowid())
}

#[allow(clippy::too_many_arguments)]
pub fn insert_artifact_blob_from_reader(
    tx: &Transaction<'_>,
    id: &str,
    instance: &str,
    run: &str,
    kind: &str,
    name: &str,
    path: Option<&str>,
    media: &str,
    len: u64,
    digest: &str,
    at: i64,
    reader: &mut impl Read,
) -> PResult<()> {
    let rowid = insert_artifact_blob(
        tx,
        id,
        instance,
        run,
        kind,
        name,
        path,
        media,
        len,
        digest,
        len as usize,
        at,
    )?;
    let mut blob = tx.blob_open("main", "workspace_artifacts", "content", rowid, false)?;
    let mut source = reader.take(len + 1);
    let mut hash = Sha256::new();
    let mut total = 0u64;
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let count = source
            .read(&mut buffer)
            .map_err(|_| crate::fault(500, "workspace_io_error"))?;
        if count == 0 {
            break;
        }
        total += count as u64;
        blob.write_all(&buffer[..count])
            .map_err(|_| crate::fault(500, "workspace_io_error"))?;
        hash.update(&buffer[..count]);
        if total > len {
            return Err(crate::fault(409, "workspace_artifact_changed"));
        }
    }
    blob.close()?;
    let actual = format!(
        "sha256:{}",
        hash.finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    if total != len || actual != digest {
        return Err(crate::fault(409, "workspace_artifact_changed"));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn insert_artifact_value(
    tx: &Transaction<'_>,
    id: &str,
    instance: &str,
    run: &str,
    kind: &str,
    name: &str,
    path: Option<&str>,
    media: &str,
    content: ArtifactContent,
    digest: &str,
    bytes: usize,
    at: i64,
) -> PResult<()> {
    let content = match content {
        ArtifactContent::Null => rusqlite::types::Value::Null,
        ArtifactContent::Text(text) => rusqlite::types::Value::Text(text),
        ArtifactContent::Blob(bytes) => rusqlite::types::Value::Blob(bytes),
    };
    tx.execute("INSERT INTO workspace_artifacts(id,instance_id,run_id,kind,name,path,media_type,content,digest,bytes,created_at) VALUES(?,?,?,?,?,?,?,?,?,?,?)", rusqlite::params![id,instance,run,kind,name,path,media,content,digest,bytes,at])?;
    Ok(())
}

fn publication_check(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    let Some(root) = crate::repositories::board_workshop::publication_root(tx, run)? else {
        return Ok(());
    };
    let start = crate::repositories::board_workshop::cycle(tx, &root)?;
    if crate::repositories::board_workshop::stale_publication(tx, &root, start, run)? {
        return Err(crate::fault(409, "peer_evidence_requires_review"));
    }
    Ok(())
}

fn artifact_value(meta: &str, checksum: &str) -> PResult<Value> {
    let mut value: Value = serde_json::from_str(meta)?;
    value["integrity_verified"] = Value::Bool(value["digest"] == checksum);
    value["untrusted_content"] = Value::Bool(true);
    Ok(value)
}

#[allow(clippy::too_many_arguments)]
pub fn publish_artifact_value(
    database: &crate::Database,
    run: &str,
    key: &str,
    fingerprint: &str,
    kind: &str,
    name: &str,
    path: Option<&str>,
    media: &str,
    content: ArtifactContent,
    checksum: &str,
    bytes: usize,
    at: i64,
) -> PResult<Value> {
    database.immediate_transaction(|tx| {
        let instance = instance_for_run(tx, run)
            .map_err(|_| crate::fault(403, "workspace_run_not_authorized"))?;
        if let Some((old, body)) =
            crate::repositories::commands::workspace_command_response(tx, run, key)?
        {
            if old != fingerprint {
                return Err(crate::fault(409, "idempotency_conflict"));
            }
            return Ok(serde_json::from_str(&body)?);
        }
        publication_check(tx, run)?;
        let id = Uuid::new_v4().simple().to_string();
        insert_artifact_value(
            tx, &id, &instance, run, kind, name, path, media, content, checksum, bytes, at,
        )?;
        let (meta, _) = artifact_metadata(tx, &id)?
            .ok_or_else(|| crate::fault(500, "workspace_artifact_missing"))?;
        let value = artifact_value(&meta, checksum)?;
        crate::repositories::commands::insert_workspace_command(
            tx,
            run,
            key,
            fingerprint,
            &value.to_string(),
        )?;
        crate::repositories::events::append_tx(
            tx,
            "workspace.artifact_published",
            &id,
            &serde_json::json!({"run_id":run,"instance_id":instance,"kind":kind,"name":name}),
            at,
        )?;
        Ok(value)
    })
}

#[allow(clippy::too_many_arguments)]
pub fn publish_artifact_blob<R: Read>(
    database: &crate::Database,
    run: &str,
    key: &str,
    fingerprint: &str,
    kind: &str,
    name: &str,
    path: Option<&str>,
    media: &str,
    len: u64,
    checksum: &str,
    at: i64,
    reader: &mut R,
) -> PResult<Value> {
    database.immediate_transaction(|tx| {
        let instance = instance_for_run(tx, run)
            .map_err(|_| crate::fault(403, "workspace_run_not_authorized"))?;
        if let Some((old, body)) =
            crate::repositories::commands::workspace_command_response(tx, run, key)?
        {
            if old != fingerprint {
                return Err(crate::fault(409, "idempotency_conflict"));
            }
            return Ok(serde_json::from_str(&body)?);
        }
        publication_check(tx, run)?;
        let id = Uuid::new_v4().simple().to_string();
        insert_artifact_blob_from_reader(
            tx, &id, &instance, run, kind, name, path, media, len, checksum, at, reader,
        )?;
        let (meta, _) = artifact_metadata(tx, &id)?
            .ok_or_else(|| crate::fault(500, "workspace_artifact_missing"))?;
        let value = artifact_value(&meta, checksum)?;
        crate::repositories::commands::insert_workspace_command(
            tx,
            run,
            key,
            fingerprint,
            &value.to_string(),
        )?;
        crate::repositories::events::append_tx(
            tx,
            "workspace.artifact_published",
            &id,
            &serde_json::json!({"run_id":run,"instance_id":instance,"kind":kind,"name":name}),
            at,
        )?;
        Ok(value)
    })
}

impl crate::Database {
    #[allow(clippy::too_many_arguments)]
    pub fn publish_artifact_value(
        &self,
        run: &str,
        key: &str,
        fingerprint: &str,
        kind: &str,
        name: &str,
        path: Option<&str>,
        media: &str,
        content: ArtifactContent,
        checksum: &str,
        bytes: usize,
        at: i64,
    ) -> PResult<Value> {
        publish_artifact_value(
            self,
            run,
            key,
            fingerprint,
            kind,
            name,
            path,
            media,
            content,
            checksum,
            bytes,
            at,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn publish_artifact_blob<R: Read>(
        &self,
        run: &str,
        key: &str,
        fingerprint: &str,
        kind: &str,
        name: &str,
        path: Option<&str>,
        media: &str,
        len: u64,
        checksum: &str,
        at: i64,
        reader: &mut R,
    ) -> PResult<Value> {
        publish_artifact_blob(
            self,
            run,
            key,
            fingerprint,
            kind,
            name,
            path,
            media,
            len,
            checksum,
            at,
            reader,
        )
    }

    pub fn claimed_root_for_run(&self, run: &str) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT root_id FROM board_members WHERE run_id=? AND claimed_task_id IS NOT NULL",
                [run],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn workspace_owner(&self, instance: &str) -> PResult<Option<(String, Vec<String>)>> {
        let connection = self.lock()?;
        let task: Option<String> = connection
            .query_row(
                "SELECT claimed_task_id FROM board_members WHERE instance_id=? AND claimed_task_id IS NOT NULL",
                [instance],
                |row| row.get(0),
            )
            .optional()?;
        let Some(task) = task else { return Ok(None) };
        let mut statement = connection.prepare(
            "SELECT instance_id FROM board_members WHERE claimed_task_id=? ORDER BY invitation_order DESC,rowid DESC",
        )?;
        let peers = statement
            .query_map([&task], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        Ok(Some((task, peers)))
    }

    pub fn workspace_catalog(&self) -> PResult<Vec<Value>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT json_object('id',i.id,'preset_name',i.preset_name,'state',i.state,'artifact_count',(SELECT count(*) FROM workspace_artifacts a WHERE a.instance_id=i.id)) FROM instances i ORDER BY i.created_at DESC LIMIT 200",
        )?;
        statement
            .query_map([], |row| row.get::<_, String>(0))?
            .map(|row| Ok(serde_json::from_str(&row?)?))
            .collect()
    }

    pub fn workspace_instance_for_run(&self, run: &str) -> PResult<String> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT i.id FROM runs r JOIN instances i ON i.id=r.instance_id WHERE r.id=? AND r.state='running' AND r.cancel_requested=0 AND i.state='busy'",
            [run],
            |row| row.get(0),
        )?)
    }

    pub fn workspace_artifacts(
        &self,
        instance: Option<&str>,
        limit: Option<usize>,
    ) -> PResult<Vec<String>> {
        let connection = self.lock()?;
        let limit = limit.map_or_else(String::new, |limit| format!(" LIMIT {limit}"));
        let mut statement = if instance.is_some() {
            connection.prepare(&format!(
                "SELECT {META} FROM workspace_artifacts a JOIN runs r ON r.id=a.run_id WHERE a.instance_id=? ORDER BY a.created_at DESC{limit}"
            ))?
        } else {
            connection.prepare(&format!(
                "SELECT {META} FROM workspace_artifacts a JOIN runs r ON r.id=a.run_id ORDER BY a.created_at DESC,a.id{limit}"
            ))?
        };
        if let Some(instance) = instance {
            statement
                .query_map([instance], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(Into::into)
        } else {
            statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(Into::into)
        }
    }

    pub fn workspace_published_rows(
        &self,
        before: Option<i64>,
    ) -> PResult<Vec<(i64, String, Option<String>)>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(&format!(
            "SELECT a.rowid,{META},coalesce((SELECT m.root_id FROM board_members m WHERE m.run_id=r.id LIMIT 1),(SELECT t.root_id FROM board_tasks t WHERE t.run_id=r.id LIMIT 1)) FROM workspace_artifacts a JOIN runs r ON r.id=a.run_id WHERE a.rowid<coalesce(?,9223372036854775807) ORDER BY a.rowid DESC LIMIT 51"
        ))?;
        statement
            .query_map([before], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    pub fn workspace_artifact_data(&self, id: &str) -> PResult<Option<(String, Vec<u8>)>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                &format!("SELECT {META},CAST(a.content AS BLOB) FROM workspace_artifacts a JOIN runs r ON r.id=a.run_id WHERE a.id=?"),
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    pub fn workspace_write_preflight(
        &self,
        run: &str,
        key: &str,
        fingerprint: &str,
    ) -> PResult<(String, Option<serde_json::Value>)> {
        self.transaction(|tx| {
            let instance = instance_for_run(tx, run)
                .map_err(|_| crate::fault(403, "workspace_run_not_authorized"))?;
            let saved = crate::repositories::commands::workspace_command_response(tx, run, key)?;
            let saved = saved
                .map(|(old, body)| {
                    if old == fingerprint {
                        Ok(serde_json::from_str(&body)?)
                    } else {
                        Err(crate::fault(409, "idempotency_conflict"))
                    }
                })
                .transpose()?;
            Ok((instance, saved))
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn commit_workspace_file(
        &self,
        run: &str,
        instance: &str,
        path: &str,
        key: &str,
        fingerprint: &str,
        value: &Value,
        bytes: usize,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let authorized = instance_for_run(tx, run)
                .map_err(|_| crate::fault(403, "workspace_run_not_authorized"))?;
            if authorized != instance {
                return Err(crate::fault(403, "workspace_run_not_authorized"));
            }
            crate::repositories::commands::insert_workspace_command(
                tx,
                run,
                key,
                fingerprint,
                &value.to_string(),
            )?;
            crate::repositories::events::append_tx(
                tx,
                "workspace.file_written",
                instance,
                &serde_json::json!({"run_id":run,"path":path,"bytes":bytes}),
                crate::now(),
            )?;
            Ok(())
        })
    }

    pub fn workspace_run_artifacts(&self, run: &str) -> PResult<Vec<String>> {
        self.transaction(|tx| {
            let instance = instance_for_run(tx, run)
                .map_err(|_| crate::fault(403, "workspace_run_not_authorized"))?;
            artifacts(tx, Some(&instance), None)
        })
    }

    pub fn workspace_shared_instance(&self, first: &str, second: &str) -> PResult<bool> {
        self.transaction(|tx| shared_instance(tx, first, second))
    }
}
