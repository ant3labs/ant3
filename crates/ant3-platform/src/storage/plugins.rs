use crate::{
    domain::*,
    store::{Store, event},
};
use ant3_plugins::{Repository, Snapshot};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
impl Store {
    pub fn process_plugins(&self) -> PResult<Vec<Value>> {
        let connection = self.lock()?;
        let mut stmt=connection.prepare("SELECT json_object('id',id,'version',version,'definition',json(body),'digest',digest,'state',state,'health_at',health_at,'health_error',health_error,'created_at',created_at) FROM plugins WHERE kind='process' ORDER BY created_at DESC,rowid DESC LIMIT 200")?;
        stmt.query_map([], |r| r.get::<_, String>(0))?
            .map(|r| Ok(serde_json::from_str(&r?)?))
            .collect()
    }
    pub fn process_plugin(&self, id: &str, version: &str) -> PResult<Value> {
        let body:Option<String>=self.lock()?.query_row("SELECT json_object('id',id,'version',version,'definition',json(body),'digest',digest,'state',state,'health_at',health_at,'health_error',health_error,'created_at',created_at) FROM plugins WHERE id=? AND version=? AND kind='process'",params![id,version],|r|r.get(0)).optional()?;
        serde_json::from_str(&body.ok_or_else(|| fault(404, "process_plugin_not_found"))?)
            .map_err(Into::into)
    }
}

impl Repository for Store {
    fn is_builtin(&self, id: &str) -> bool {
        crate::organization::package(id).is_some()
    }
    fn process_plugin(&self, id: &str, version: &str) -> ant3_domain::PResult<Value> {
        Store::process_plugin(self, id, version).map_err(Into::into)
    }
    fn record(&self, kind: &str, subject: &str, body: Value) -> ant3_domain::PResult<()> {
        Store::record(self, kind, subject, body).map_err(Into::into)
    }
    fn install_process_plugin(&self, snapshot: &Snapshot) -> ant3_domain::PResult<()> {
        self.transaction(|tx| {
            if tx.query_row("SELECT EXISTS(SELECT 1 FROM plugins WHERE id=? AND kind='prompt-bundle')",[&snapshot.id],|r|r.get::<_,bool>(0))? {return Err(fault(409,"plugin_kind_conflict"));}
            if let Some(old)=tx.query_row("SELECT digest FROM plugins WHERE id=? AND version=? AND kind='process'",params![snapshot.id,snapshot.version],|r|r.get::<_,String>(0)).optional()? {
                if old!=snapshot.digest {return Err(fault(409,"plugin_version_immutable"));}
                return Ok(());
            }
            tx.execute("INSERT INTO plugins(id,version,body,digest,kind,state,health_at,created_at) VALUES(?,?,?,?,'process','enabled',?,?)",params![snapshot.id,snapshot.version,serde_json::to_string(&snapshot)?,snapshot.digest,now(),now()])?;
            event(tx,"plugin.process_installed",&snapshot.id,json!({"version":snapshot.version,"digest":snapshot.digest,"tool_count":snapshot.manifest.tools.len()}))
        })
.map_err(Into::into)
    }
    fn record_process_health(
        &self,
        id: &str,
        version: &str,
        error: Option<&str>,
    ) -> ant3_domain::PResult<()> {
        self.transaction(|tx| {
            tx.execute(
                "UPDATE plugins SET health_at=?,health_error=? WHERE id=? AND version=? AND kind='process'",
                params![now(), error, id, version],
            )?;
            event(
                tx,
                "plugin.health_checked",
                id,
                json!({"version":version,"healthy":error.is_none(),"error":error}),
            )
        })
        .map_err(Into::into)
    }
    fn set_process_state(
        &self,
        id: &str,
        version: &str,
        action: &str,
    ) -> ant3_domain::PResult<()> {
        self.transaction(|tx| {
            tx.execute(
                "UPDATE plugins SET state=? WHERE id=? AND version=? AND kind='process'",
                params![
                    if action == "disable" {
                        "disabled"
                    } else {
                        "enabled"
                    },
                    id,
                    version
                ],
            )?;
            event(
                tx,
                "plugin.state_changed",
                id,
                json!({"version":version,"action":action}),
            )
        })
        .map_err(Into::into)
    }
}

impl Store {
    pub fn install(&self, bundle: Bundle) -> PResult<Value> {
        bundle.validate()?;
        if crate::organization::package(&bundle.id).is_some() {
            return Err(fault(409, "plugin_kind_conflict"));
        }
        self.transaction(|tx| {
            if tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM plugins WHERE id=? AND kind='process')",
                [&bundle.id],
                |r| r.get::<_, bool>(0),
            )? {
                return Err(fault(409, "plugin_kind_conflict"));
            }
            let body = serde_json::to_string(&bundle)?;
            if let Some(existing) = tx
                .query_row(
                    "SELECT body FROM plugins WHERE id=? AND version=? AND kind='prompt-bundle'",
                    params![bundle.id, bundle.version],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            {
                if existing != body {
                    return Err(fault(409, "plugin_version_immutable"));
                }
                return Ok(serde_json::from_str(&body)?);
            }
            let digest = format!(
                "sha256:{}",
                Sha256::digest(body.as_bytes())
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>()
            );
            tx.execute(
                "INSERT INTO plugins(id,version,body,digest,created_at) VALUES(?,?,?,?,?)",
                params![bundle.id, bundle.version, body, digest, now()],
            )?;
            event(
                tx,
                "plugin.installed",
                &bundle.id,
                json!({"version":bundle.version,"digest":digest,"kind":"prompt-bundle"}),
            )?;
            Ok(json!({"id":bundle.id,"version":bundle.version,"digest":digest}))
        })
    }
}
