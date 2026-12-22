//! Workspace authorization, write receipts and immutable artifact records.
mod history;
mod specs;

use ant3_plugin_host::{WriteGuard, WriteKey};
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use crate::identity::new_id;
use crate::{
    store::{Store, event},
};
use rusqlite::Transaction;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
pub use specs::{package, tool_specs};
use ant3_plugin_api::workspace::WORKSPACE_TEXT_BYTES as MAX_BYTES;
use ant3_plugin_api::workspace::WORKSPACE_ARTIFACT_BYTES as MAX_ARTIFACT_BYTES;
use ant3_plugin_api::workspace::{PublishInput, WriteInput};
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
    ant3_storage::repositories::workspace::instance_for_run(tx, run)
        .map_err(|_| fault(403,"workspace_run_not_authorized"))
}
fn prior(tx: &Transaction<'_>, run: &str, key: &str, fingerprint: &str) -> PResult<Option<Value>> {
    if key.is_empty() || key.len() > ant3_plugin_api::identity::COMMAND_KEY_BYTES {
        return Err(fault(400, "invalid_workspace_command_key"));
    }
    let old = ant3_storage::repositories::commands::workspace_command_response(tx, run, key)?;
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
    ant3_storage::repositories::commands::insert_workspace_command(tx, run, key, fingerprint, &value.to_string())?;
    Ok(())
}
impl Store {
    /// Resolve the task that owns this instance's private scratch files.
    pub fn workspace_owner(&self, instance: &str) -> PResult<Option<(String, Vec<String>)>> {
        self.database().workspace_owner(instance)
    }

    pub fn workspace_catalog(&self) -> PResult<Value> {
        let instances = self.database().workspace_catalog()?;
        let configured = self.workspace_root().is_ok();
        Ok(
            json!({"configured":configured,"instances":instances,"file_limit_bytes":MAX_BYTES,"text_only":true}),
        )
    }
    pub fn workspace_instance_for_run(&self, run: &str) -> PResult<String> {
        self.database()
            .workspace_instance_for_run(run)
            .map_err(|_| fault(403, "workspace_run_not_authorized"))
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
                ("binary","application/octet-stream",ant3_storage::repositories::workspace::ArtifactContent::Null)
            } else {
            let mut bytes=Vec::with_capacity(len as usize);
            file.take(len+1).read_to_end(&mut bytes).map_err(|_|fault(500,"workspace_io_error"))?;
            if bytes.len() as u64!=len {return Err(fault(409,"workspace_artifact_changed"));}

            if bytes.len() > MAX_ARTIFACT_BYTES {
                return Err(fault(400, "workspace_artifact_too_large"));
            }
            match String::from_utf8(bytes) {
                Ok(text) if text.len() <= MAX_BYTES && !text.contains('\0') => (
                    "file", "text/plain; charset=utf-8", ant3_storage::repositories::workspace::ArtifactContent::Text(text),
                ),
                Ok(text) => ("binary", "application/octet-stream", ant3_storage::repositories::workspace::ArtifactContent::Blob(text.into_bytes())),
                Err(error) => ("binary", "application/octet-stream", ant3_storage::repositories::workspace::ArtifactContent::Blob(error.into_bytes())),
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
                ant3_storage::repositories::workspace::ArtifactContent::Text(text),
            )
        };
        let bytes = match &content {
            ant3_storage::repositories::workspace::ArtifactContent::Text(text) => text.as_bytes(),
            ant3_storage::repositories::workspace::ArtifactContent::Blob(bytes) => bytes.as_slice(),
            ant3_storage::repositories::workspace::ArtifactContent::Null => &[][..],
        };
        let byte_len = bytes.len();
        let checksum=large.as_ref().map_or_else(||digest(bytes),|(_,_,hash)|hash.clone());
        self.transaction(|tx|{
            let instance=scope(tx,run)?;if let Some(old)=prior(tx,run,key,&fingerprint)?{return Ok(old);}
            crate::board::workshop::check_publication(tx, run)?;
            let id=new_id();
            if let Some((mut file,len,_))=large {
                let rowid = ant3_storage::repositories::workspace::insert_artifact_blob(
                    tx, &id, &instance, run, kind, &input.name, input.path.as_deref(), media, len, &checksum, len as usize, now(),
                )?;
                let mut blob=tx.blob_open("main","workspace_artifacts","content",rowid,false)?;
                if copy_snapshot(&mut file,len,&mut blob)?!=checksum {return Err(fault(409,"workspace_artifact_changed"));}
                blob.close()?;
            } else {
            ant3_storage::repositories::workspace::insert_artifact_value(
                tx, &id, &instance, run, kind, &input.name, input.path.as_deref(), media, content, &checksum, byte_len, now(),
            )?;
            }
            let value=artifact_in(tx,&id,false)?;receipt(tx,run,key,&fingerprint,&value)?;event(tx,"workspace.artifact_published",&id,json!({"run_id":run,"instance_id":instance,"kind":kind,"name":input.name}))?;
            if let Some(root)=ant3_storage::repositories::workspace::claimed_root_for_run(tx, run)? {
                crate::board::workshop::signal(tx,&root,run,"artifact",json!({"id":id,"name":input.name,"digest":checksum,"provisional":true}))?;
            }
            Ok(value)
        })
    }
    pub fn workspace_artifacts(&self) -> PResult<Value> {
        let items = self
            .database()
            .workspace_artifacts(None, 200)?
            .into_iter()
            .map(|r| Ok(serde_json::from_str::<Value>(&r)?))
            .collect::<PResult<Vec<_>>>()?;
        Ok(json!({"artifacts":items}))
    }
    pub fn published_files(&self, before: Option<i64>) -> PResult<Value> {
        let rows = self.database().workspace_published_rows(before)?;
            let next_before = rows.get(50).map(|_| rows[49].0);
            let items = rows.iter().take(50).map(|(_, metadata, root)| {
                let mut metadata: Value = serde_json::from_str(metadata)?;
                metadata["root_id"] = json!(root);
                Ok(metadata)
            }).collect::<PResult<Vec<_>>>()?;
        Ok(json!({"items": items, "next_before": next_before}))
    }

    pub fn workspace_artifact(&self, id: &str) -> PResult<Value> {
        artifact_from_database(self.database(), id, true)
    }
    pub fn workspace_artifact_bytes(&self, id: &str) -> PResult<Vec<u8>> {
        let (metadata, bytes) = self
            .database()
            .workspace_artifact_data(id)?
            .ok_or_else(|| fault(404, "workspace_artifact_not_found"))?;
        let metadata: Value = serde_json::from_str(&metadata)?;
        if metadata["digest"] != digest(&bytes) {
            return Err(fault(409, "workspace_artifact_integrity"));
        }
        Ok(bytes)
    }
    pub fn run_workspace_artifacts(&self, run: &str) -> PResult<Value> {
        self.transaction(|tx|{
        let instance=scope(tx,run)?;
        let items=ant3_storage::repositories::workspace::artifacts(tx,Some(&instance),100)?.into_iter().map(|r|Ok(serde_json::from_str::<Value>(&r)?)).collect::<PResult<Vec<_>>>()?;Ok(json!({"artifacts":items,"untrusted_evidence":true}))
    })
    }
    pub fn read_workspace_artifact(&self, run: &str, id: &str) -> PResult<Value> {
        self.transaction(|tx| {
            let instance = scope(tx, run)?;
            let v = artifact_in(tx, id, true)?;
            if v["instance_id"] != instance {
                // Immutable snapshots are the stigmergy handoff: peers sharing
                // a board root (invitation or recruitment) may read them.
                let shared = ant3_storage::repositories::workspace::shared_instance(
                    tx, &instance, v["instance_id"].as_str().unwrap(),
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
    let (meta, content) = ant3_storage::repositories::workspace::artifact_data(tx, id)?
        .ok_or_else(|| fault(404, "workspace_artifact_not_found"))?;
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
    let (meta,row)=ant3_storage::repositories::workspace::artifact_metadata(tx,id)?
        .ok_or_else(||fault(404,"workspace_artifact_not_found"))?;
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

fn artifact_from_database(
    database: &ant3_storage::Database,
    id: &str,
    body: bool,
) -> PResult<Value> {
    let (meta, content) = database
        .workspace_artifact_data(id)?
        .ok_or_else(|| fault(404, "workspace_artifact_not_found"))?;
    let mut value: Value = serde_json::from_str(&meta)?;
    value["integrity_verified"] = json!(value["digest"] == digest(&content));
    value["untrusted_content"] = json!(true);
    if body && value["kind"] != "binary" {
        let text = std::str::from_utf8(&content)
            .map_err(|_| fault(409, "workspace_artifact_integrity"))?;
        value["content"] = json!(text);
        if value["kind"] == "json" {
            value["value"] = serde_json::from_str(text)?;
        }
    }
    Ok(value)
}
