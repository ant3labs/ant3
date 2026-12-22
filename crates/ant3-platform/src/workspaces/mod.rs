//! Workspace authorization, write receipts and immutable artifact records.
mod history;
mod specs;

// Hold the registry mutex only while inserting/removing a key. No database
// transaction or filesystem operation runs under this mutex.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum WriteKey {
    Receipt(String, String),
    File(std::path::PathBuf),
    TextCommit(std::path::PathBuf),
}
pub struct WriteGuard(WriteKey);
static ACTIVE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<WriteKey>>> =
    std::sync::LazyLock::new(Default::default);
static RELEASED: std::sync::Condvar = std::sync::Condvar::new();

impl WriteGuard {
    pub fn wait(key: WriteKey) -> Self {
        let mut active = ACTIVE.lock().unwrap_or_else(|e|e.into_inner());
        while active.contains(&key) {
            active = RELEASED.wait(active).unwrap_or_else(|e|e.into_inner());
        }
        active.insert(key.clone());
        Self(key)
    }

    pub fn try_file(path: std::path::PathBuf) -> PResult<Self> {
        let key = WriteKey::File(path);
        if ACTIVE.lock().unwrap_or_else(|e|e.into_inner()).insert(key.clone()) {
            Ok(Self(key))
        } else {
            Err(fault(409,"edit_conflict"))
        }
    }
}
impl Drop for WriteGuard {
    fn drop(&mut self) {
        ACTIVE.lock().unwrap_or_else(|e|e.into_inner()).remove(&self.0);
        RELEASED.notify_all();
    }
}
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use crate::identity::new_id;
use crate::{
    store::{Store, event},
};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
pub use specs::{package, tool_specs};
use ant3_plugin_api::workspace::WORKSPACE_TEXT_BYTES as MAX_BYTES;
use ant3_plugin_api::workspace::WORKSPACE_ARTIFACT_BYTES as MAX_ARTIFACT_BYTES;
const META: &str = "json_object('id',a.id,'instance_id',a.instance_id,'run_id',a.run_id,'kind',a.kind,'name',a.name,'path',a.path,'media_type',a.media_type,'digest',a.digest,'bytes',a.bytes,'created_at',a.created_at,'source_state',r.state)";
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WriteInput {
    pub path: String,
    pub content: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishInput {
    pub name: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub value: Option<Value>,
}
pub fn file_digest(mut file: std::fs::File) -> PResult<String> {
    let mut sha = Sha256::new();
    let mut buf = [0; 65536];
    loop {
        let n=std::io::Read::read(&mut file,&mut buf).map_err(|_|fault(500,"workspace_io_error"))?;
        if n==0 {break;}
        sha.update(&buf[..n]);
    }
    Ok(format_digest(&sha.finalize()))
}
pub fn digest(content: impl AsRef<[u8]>) -> String {
    format_digest(&Sha256::digest(content.as_ref()))
}
fn format_digest(bytes:&[u8]) -> String {
    format!(
        "sha256:{}",
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    )
}
fn scope(tx: &Transaction<'_>, run: &str) -> PResult<String> {
    tx.query_row("SELECT i.id FROM runs r JOIN instances i ON i.id=r.instance_id WHERE r.id=? AND r.state='running' AND r.cancel_requested=0 AND i.state='busy'", [run], |r| r.get(0)).optional()?.ok_or_else(||fault(403,"workspace_run_not_authorized"))
}
fn prior(tx: &Transaction<'_>, run: &str, key: &str, fingerprint: &str) -> PResult<Option<Value>> {
    if key.is_empty() || key.len() > ant3_plugin_api::identity::COMMAND_KEY_BYTES {
        return Err(fault(400, "invalid_workspace_command_key"));
    }
    let old: Option<(String, String)> = tx
        .query_row(
            "SELECT fingerprint,response FROM commands WHERE scope='workspace:' || ? AND key=?",
            params![run, key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    old.map(|(old, body)| {
        if old == fingerprint {
            Ok(serde_json::from_str(&body)?)
        } else {
            Err(fault(409, "idempotency_conflict"))
        }
    })
    .transpose()
}
fn receipt(
    tx: &Transaction<'_>,
    run: &str,
    key: &str,
    fingerprint: &str,
    value: &Value,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO commands(scope,key,fingerprint,response,run_id) VALUES('workspace:' || ?1,?2,?3,?4,?1)",
        params![run, key, fingerprint, value.to_string()],
    )?;
    Ok(())
}
impl Store {
    /// Resolve the task that owns this instance's private scratch files.
    pub fn workspace_owner(&self, instance: &str) -> PResult<Option<(String, Vec<String>)>> {
        self.transaction(|tx| {
            let task: Option<String> = tx.query_row(
                "SELECT claimed_task_id FROM board_members WHERE instance_id=? AND claimed_task_id IS NOT NULL",
                [instance], |row| row.get(0),
            ).optional()?;
            let Some(task) = task else { return Ok(None) };
            let mut stmt = tx.prepare(
                "SELECT instance_id FROM board_members WHERE claimed_task_id=?
                 ORDER BY invitation_order DESC, rowid DESC",
            )?;
            let legacy = stmt.query_map([&task], |row| row.get(0))?.collect::<Result<_, _>>()?;
            Ok(Some((task, legacy)))
        })
    }

    pub fn workspace_catalog(&self) -> PResult<Value> {
        let instances=self.transaction(|tx|{
            let mut stmt=tx.prepare("SELECT json_object('id',i.id,'preset_name',i.preset_name,'state',i.state,'artifact_count',(SELECT count(*) FROM workspace_artifacts a WHERE a.instance_id=i.id)) FROM instances i ORDER BY i.created_at DESC LIMIT 200")?;
            stmt.query_map([],|r|r.get::<_,String>(0))?.map(|r|Ok(serde_json::from_str::<Value>(&r?)?)).collect::<PResult<Vec<_>>>()
        })?;
        let configured = self.workspace_root().is_ok();
        Ok(
            json!({"configured":configured,"instances":instances,"file_limit_bytes":MAX_BYTES,"text_only":true}),
        )
    }
    pub fn workspace_instance_for_run(&self, run: &str) -> PResult<String> {
        self.transaction(|tx| scope(tx, run))
    }

    /// Apply a local write only after authorizing the Run and checking its receipt.
    pub fn workspace_write(
        &self,
        run: &str,
        input: &WriteInput,
        key: &str,
        write_file: impl FnOnce(&str) -> PResult<()>,
    ) -> PResult<Value> {
        self.workspace_write_version(run,input,key,None,write_file)
    }

    pub fn workspace_write_version(&self,run:&str,input:&WriteInput,key:&str,expected:Option<&str>,
        write_file:impl FnOnce(&str)->PResult<()>) -> PResult<Value> {
        if input.path.trim().is_empty() || input.content.len() > MAX_BYTES {
            return Err(fault(400, "invalid_workspace_write"));
        }
        let fingerprint = match expected {
            Some(hash)=>format!("replace:{}",serde_json::to_string(&(input,hash))?),
            None=>format!("write:{}", serde_json::to_string(input)?),
        };
        self.save_workspace_file(run, &input.path, key, &fingerprint, input.content.as_bytes(), write_file)
    }

    pub fn import_workspace_artifact(
        &self, run: &str, path: &str, key: &str, artifact: &str,
        create: impl FnOnce(&str, &[u8]) -> PResult<()>,
    ) -> PResult<Value> {
        if path.trim().is_empty() { return Err(fault(400, "invalid_workspace_write")); }
        let meta = self.read_workspace_artifact(run, artifact)?;
        if meta["source_state"] != "completed" || meta["integrity_verified"] != true {
            return Err(fault(409, "workspace_artifact_not_ready"));
        }
        drop(meta);
        let bytes = self.workspace_artifact_bytes(artifact)?;
        let fingerprint = format!("import:{}", json!([artifact, path]));
        self.save_workspace_file(run, path, key, &fingerprint, &bytes, |instance| create(instance, &bytes))
    }

    fn save_workspace_file(
        &self, run: &str, path: &str, key: &str, fingerprint: &str, bytes: &[u8],
        write_file: impl FnOnce(&str) -> PResult<()>,
    ) -> PResult<Value> {
        // Only replays of this command must wait for its filesystem callback.
        let _write = WriteGuard::wait(WriteKey::Receipt(run.into(),key.into()));
        let (instance, saved) = self.transaction(|tx| {
            Ok((scope(tx, run)?, prior(tx, run, key, fingerprint)?))
        })?;
        if let Some(saved) = saved {
            return Ok(saved);
        }
        write_file(&instance)?;
        let value = json!({
            "instance_id": instance,
            "path": path,
            "bytes": bytes.len(),
            "digest": digest(bytes),
            "saved": true,
        });
        self.transaction(|tx| {
            scope(tx, run)?;
            receipt(tx, run, key, fingerprint, &value)?;
            event(
                tx,
                "workspace.file_written",
                &instance,
                json!({"run_id":run,"path":path,"bytes":bytes.len()}),
            )?;
            Ok(value)
        })
    }
    pub fn publish_workspace_artifact(
        &self,
        run: &str,
        input: &PublishInput,
        key: &str,
        read_file: impl FnOnce(&str, &str) -> PResult<Vec<u8>>,
    ) -> PResult<Value> {
        self.publish_workspace_reader(run,input,key,|instance,path|{
            let bytes=read_file(instance,path)?;
            let len=bytes.len() as u64;
            Ok((std::io::Cursor::new(bytes),len))
        })
    }

    pub fn publish_workspace_reader<R:std::io::Read+std::io::Seek>(
        &self,run:&str,input:&PublishInput,key:&str,
        open:impl FnOnce(&str,&str)->PResult<(R,u64)>,
    )->PResult<Value>{
        use std::io::Read;
        if input.name.trim().is_empty()
            || input.name.len() > 200
            || input.path.is_some() == input.value.is_some()
        {
            return Err(fault(400, "invalid_workspace_publication"));
        }
        let fingerprint = format!("publish:{}", serde_json::to_string(input)?);
        // Prior receipt wins even if the live file was subsequently edited.
        let (instance, saved) = self.transaction(|tx| {
            Ok((scope(tx, run)?, prior(tx, run, key, &fingerprint)?))
        })?;
        if let Some(old) = saved {
            return Ok(old);
        }
        let mut large=None;
        let (kind, media, content) = if let Some(path) = &input.path {
            let (mut file,len)=open(&instance,path)?;
            if len>MAX_ARTIFACT_BYTES as u64 {return Err(fault(400,"workspace_artifact_too_large"));}
            if len>MAX_BYTES as u64 {
                let hash=copy_snapshot(&mut file,len,std::io::sink())?;
                file.rewind().map_err(|_|fault(500,"workspace_io_error"))?;
                large=Some((file,len,hash));
                ("binary","application/octet-stream",rusqlite::types::Value::Null)
            } else {
            let mut bytes=Vec::with_capacity(len as usize);
            file.take(len+1).read_to_end(&mut bytes).map_err(|_|fault(500,"workspace_io_error"))?;
            if bytes.len() as u64!=len {return Err(fault(409,"workspace_artifact_changed"));}

            if bytes.len() > MAX_ARTIFACT_BYTES {
                return Err(fault(400, "workspace_artifact_too_large"));
            }
            match String::from_utf8(bytes) {
                Ok(text) if text.len() <= MAX_BYTES && !text.contains('\0') => (
                    "file", "text/plain; charset=utf-8", rusqlite::types::Value::Text(text),
                ),
                Ok(text) => ("binary", "application/octet-stream", rusqlite::types::Value::Blob(text.into_bytes())),
                Err(error) => ("binary", "application/octet-stream", rusqlite::types::Value::Blob(error.into_bytes())),
            }
            }
        } else {
            let text = serde_json::to_string_pretty(input.value.as_ref().unwrap())?;
            if text.len() > MAX_BYTES {
                return Err(fault(400, "workspace_artifact_too_large"));
            }
            (
                "json",
                "application/json",
                rusqlite::types::Value::Text(text),
            )
        };
        let bytes = match &content {
            rusqlite::types::Value::Text(text) => text.as_bytes(),
            rusqlite::types::Value::Blob(bytes) => bytes.as_slice(),
            rusqlite::types::Value::Null => &[][..],
            _ => unreachable!(),
        };
        let checksum=large.as_ref().map_or_else(||digest(bytes),|(_,_,hash)|hash.clone());
        self.transaction(|tx|{
            let instance=scope(tx,run)?;if let Some(old)=prior(tx,run,key,&fingerprint)?{return Ok(old);}
            crate::board::workshop::check_publication(tx, run)?;
            let id=new_id();
            if let Some((mut file,len,_))=large {
                tx.execute("INSERT INTO workspace_artifacts(id,instance_id,run_id,kind,name,path,media_type,content,digest,bytes,created_at) VALUES(?,?,?,?,?,?,?,zeroblob(?),?,?,?)",
                    params![id,instance,run,kind,input.name,input.path,media,len,checksum,len,now()])?;
                let mut blob=tx.blob_open("main","workspace_artifacts","content",tx.last_insert_rowid(),false)?;
                if copy_snapshot(&mut file,len,&mut blob)?!=checksum {return Err(fault(409,"workspace_artifact_changed"));}
                blob.close()?;
            } else {
            tx.execute("INSERT INTO workspace_artifacts(id,instance_id,run_id,kind,name,path,media_type,content,digest,bytes,created_at) VALUES(?,?,?,?,?,?,?,?,?,?,?)",params![id,instance,run,kind,input.name,input.path,media,content,checksum,bytes.len(),now()])?;
            }
            let value=artifact_in(tx,&id,false)?;receipt(tx,run,key,&fingerprint,&value)?;event(tx,"workspace.artifact_published",&id,json!({"run_id":run,"instance_id":instance,"kind":kind,"name":input.name}))?;
            if let Some(root)=tx.query_row("SELECT root_id FROM board_members WHERE run_id=? AND claimed_task_id IS NOT NULL",
                [run],|r|r.get::<_,String>(0)).optional()? {
                crate::board::workshop::signal(tx,&root,run,"artifact",json!({"id":id,"name":input.name,"digest":checksum,"provisional":true}))?;
            }
            Ok(value)
        })
    }
    pub fn workspace_artifacts(&self) -> PResult<Value> {
        self.transaction(|tx|{
        let mut stmt=tx.prepare(&format!("SELECT {META} FROM workspace_artifacts a JOIN runs r ON r.id=a.run_id ORDER BY a.created_at DESC,a.id LIMIT 200"))?;
        let items=stmt.query_map([],|r|r.get::<_,String>(0))?.map(|r|Ok(serde_json::from_str::<Value>(&r?)?)).collect::<PResult<Vec<_>>>()?;Ok(json!({"artifacts":items}))
    })
    }
    pub fn published_files(&self, before: Option<i64>) -> PResult<Value> {
        self.transaction(|tx| {
            let sql = format!(
                "SELECT a.rowid, {META},
                 coalesce((SELECT m.root_id FROM board_members m WHERE m.run_id=r.id LIMIT 1),
                    (SELECT t.root_id FROM board_tasks t WHERE t.run_id = r.id LIMIT 1))
                 FROM workspace_artifacts a JOIN runs r ON r.id=a.run_id
                 WHERE a.rowid < coalesce(?, 9223372036854775807)
                 ORDER BY a.rowid DESC LIMIT 51"
            );
            let mut stmt = tx.prepare(&sql)?;
            let rows = stmt.query_map([before], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, Option<String>>(2)?))
            })?.collect::<Result<Vec<_>, _>>()?;
            let next_before = rows.get(50).map(|_| rows[49].0);
            let items = rows.iter().take(50).map(|(_, metadata, root)| {
                let mut metadata: Value = serde_json::from_str(metadata)?;
                metadata["root_id"] = json!(root);
                Ok(metadata)
            }).collect::<PResult<Vec<_>>>()?;
            Ok(json!({"items": items, "next_before": next_before}))
        })
    }

    pub fn workspace_artifact(&self, id: &str) -> PResult<Value> {
        self.transaction(|tx| artifact_in(tx, id, true))
    }
    pub fn workspace_artifact_bytes(&self, id: &str) -> PResult<Vec<u8>> {
        self.transaction(|tx| {
            let (metadata, bytes) = artifact_data(tx, id)?;
            if metadata["digest"] != digest(&bytes) {
                return Err(fault(409, "workspace_artifact_integrity"));
            }
            Ok(bytes)
        })
    }
    pub fn run_workspace_artifacts(&self, run: &str) -> PResult<Value> {
        self.transaction(|tx|{
        let instance=scope(tx,run)?;
        let mut stmt=tx.prepare(&format!("SELECT {META} FROM workspace_artifacts a JOIN runs r ON r.id=a.run_id WHERE a.instance_id=? ORDER BY a.created_at DESC LIMIT 100"))?;
        let items=stmt.query_map(params![instance],|r|r.get::<_,String>(0))?.map(|r|Ok(serde_json::from_str::<Value>(&r?)?)).collect::<PResult<Vec<_>>>()?;Ok(json!({"artifacts":items,"untrusted_evidence":true}))
    })
    }
    pub fn read_workspace_artifact(&self, run: &str, id: &str) -> PResult<Value> {
        self.transaction(|tx| {
            let instance = scope(tx, run)?;
            let v = artifact_in(tx, id, true)?;
            if v["instance_id"] != instance {
                // Immutable snapshots are the stigmergy handoff: peers sharing
                // a board root (invitation or recruitment) may read them.
                let shared:bool=tx.query_row(
                    "SELECT EXISTS(
                       SELECT 1 FROM board_members a JOIN board_members b USING(root_id)
                       WHERE a.instance_id=? AND b.instance_id=?)",
                    params![&instance,v["instance_id"].as_str().unwrap()],
                    |r|r.get(0),
                )?;
                if !shared && !crate::board::delivered_to(tx,run,&v)? {
                    return Err(fault(403, "workspace_artifact_out_of_scope"));
                }
            }
            Ok(v)
        })
    }
}
fn artifact_data(tx: &Transaction<'_>, id: &str) -> PResult<(Value, Vec<u8>)> {
    let (meta, content): (String, Vec<u8>) = tx.query_row(
        &format!("SELECT {META},CAST(a.content AS BLOB) FROM workspace_artifacts a JOIN runs r ON r.id=a.run_id WHERE a.id=?"),
        [id], |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?.ok_or_else(|| fault(404, "workspace_artifact_not_found"))?;
    Ok((serde_json::from_str(&meta)?, content))
}

fn copy_snapshot(reader:&mut impl std::io::Read,size:u64,mut writer:impl std::io::Write)->PResult<String>{
    use std::io::Read;
    let mut hash=Sha256::new();
    let mut source=reader.take(size+1);
    let mut buf=vec![0;1024*1024];
    loop {
        let n=source.read(&mut buf).map_err(|_|fault(500,"workspace_io_error"))?;
        if n==0 {break;}
        if source.limit()==0 {return Err(fault(409,"workspace_artifact_changed"));}
        writer.write_all(&buf[..n]).map_err(|_|fault(500,"workspace_io_error"))?;
        hash.update(&buf[..n]);
    }
    if source.limit()!=1 {return Err(fault(409,"workspace_artifact_changed"));}
    Ok(format!("sha256:{}",hash.finalize().iter().map(|b|format!("{b:02x}")).collect::<String>()))
}

fn artifact_in(tx: &Transaction<'_>, id: &str, body: bool) -> PResult<Value> {
    let (meta,row):(String,i64)=tx.query_row(
        &format!("SELECT {META},a.rowid FROM workspace_artifacts a JOIN runs r ON r.id=a.run_id WHERE a.id=?"),
        [id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.ok_or_else(||fault(404,"workspace_artifact_not_found"))?;
    let mut value:Value=serde_json::from_str(&meta)?;
    if !body || value["kind"]=="binary" {
        let mut blob=tx.blob_open("main","workspace_artifacts","content",row,true)?;
        let size=blob.len() as u64;
        value["integrity_verified"]=json!(value["digest"]==copy_snapshot(&mut blob,size,std::io::sink())?);
        value["untrusted_content"]=json!(true);
        return Ok(value);
    }
    let (_, content) = artifact_data(tx, id)?;
    value["integrity_verified"] = json!(value["digest"] == digest(&content));
    value["untrusted_content"] = json!(true);
    if body && value["kind"] != "binary" {
        let text = std::str::from_utf8(&content).map_err(|_| fault(409, "workspace_artifact_integrity"))?;
        value["content"] = json!(text);
        if value["kind"] == "json" {
            value["value"] = serde_json::from_str(text)?;
        }
    }
    Ok(value)
}
