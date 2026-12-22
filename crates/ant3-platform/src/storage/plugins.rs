use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use crate::presets::Bundle;
use crate::{
    store::{Store, event},
};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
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
