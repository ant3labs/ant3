use crate::{Database, PResult, error::fault};
use rusqlite::{OptionalExtension, params};
use serde_json::json;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug)]
pub struct PluginInstall {
    pub id: String,
    pub version: String,
    pub digest: String,
}

impl Database {
    pub fn install_prompt_bundle(
        &self,
        id: &str,
        version: &str,
        body: &str,
        at: i64,
    ) -> PResult<PluginInstall> {
        self.immediate_transaction(|tx| {
            if tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM plugins WHERE id=? AND kind='process')",
                [id],
                |row| row.get::<_, bool>(0),
            )? {
                return Err(fault(409, "plugin_kind_conflict"));
            }
            if let Some(existing) = tx
                .query_row(
                    "SELECT body FROM plugins WHERE id=? AND version=? AND kind='prompt-bundle'",
                    params![id, version],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
            {
                if existing != body {
                    return Err(fault(409, "plugin_version_immutable"));
                }
                let digest = digest(body);
                return Ok(PluginInstall {
                    id: id.to_owned(),
                    version: version.to_owned(),
                    digest,
                });
            }
            let digest = digest(body);
            tx.execute(
                "INSERT INTO plugins(id,version,body,digest,created_at) VALUES(?,?,?,?,?)",
                params![id, version, body, digest, at],
            )?;
            crate::repositories::events::append_tx(
                tx,
                "plugin.installed",
                id,
                &json!({"version":version,"digest":digest,"kind":"prompt-bundle"}),
                at,
            )?;
            Ok(PluginInstall {
                id: id.to_owned(),
                version: version.to_owned(),
                digest,
            })
        })
    }
}

fn digest(body: &str) -> String {
    format!(
        "sha256:{}",
        Sha256::digest(body.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    )
}

