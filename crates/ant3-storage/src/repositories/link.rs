use crate::repositories::types::{PairingAccess, PairingRedemption};
use crate::{Database, PResult};
use rusqlite::{OptionalExtension as _, params};

impl Database {
    pub fn linked_route_catalog(&self, environment_id: &str) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT route_catalog FROM linked_environments WHERE id=?",
                [environment_id],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn save_linked_route_catalog(&self, environment_id: &str, catalog: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO linked_environments(id,route_catalog) VALUES(?,?)
                 ON CONFLICT(id) DO UPDATE SET route_catalog=excluded.route_catalog",
                rusqlite::params![environment_id, catalog],
            )?;
            Ok(())
        })
    }

    pub fn host_identity(&self) -> PResult<String> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT OR IGNORE INTO identity(id,host_id) VALUES(1,?)",
                [uuid::Uuid::new_v4().to_string()],
            )?;
            Ok(
                tx.query_row("SELECT host_id FROM identity WHERE id=1", [], |row| {
                    row.get(0)
                })?,
            )
        })
    }

    pub fn route_identity_seed(&self, candidate: &[u8; 32]) -> PResult<Vec<u8>> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT OR IGNORE INTO route_identity(id,seed) VALUES(1,?)",
                [candidate.as_slice()],
            )?;
            Ok(
                tx.query_row("SELECT seed FROM route_identity WHERE id=1", [], |row| {
                    row.get(0)
                })?,
            )
        })
    }

    pub fn authorize_pairing_client(
        &self,
        secret_hash: &str,
        now: i64,
        record_activity: bool,
        device_type: Option<&str>,
    ) -> PResult<Option<(String, u8, Option<String>)>> {
        self.immediate_transaction(|tx| {
            let client: Option<(String, u8, Option<String>)> = tx
                .query_row(
                    "SELECT id,permissions,device_type FROM paired_clients
                     WHERE secret_hash=?1 AND expires_at>?2",
                    params![secret_hash, now],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((id, permissions, previous)) = client else {
                return Ok(None);
            };
            if record_activity {
                let upgrade = match (previous.as_deref(), device_type) {
                    (None, kind) => kind,
                    (Some("macos"), Some("macbook" | "mac_mini" | "mac_studio" | "imac" | "mac_pro"))
                    | (Some("linux" | "windows"), Some("laptop" | "server" | "desktop" | "tablet" | "all_in_one")) => device_type,
                    _ => None,
                };
                tx.execute(
                    "UPDATE paired_clients SET last_seen=?2,
                       device_type=CASE WHEN device_type IS ?4 THEN COALESCE(?3,device_type)
                       ELSE device_type END
                     WHERE secret_hash=?1 AND (last_seen IS NULL OR last_seen<?2-60 OR ?3 IS NOT NULL)",
                    params![secret_hash, now, upgrade, previous],
                )?;
            }
            Ok(Some((id, permissions, previous)))
        })
    }

    pub fn delete_pairing_client(&self, secret_hash: &str) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            Ok(tx.execute(
                "DELETE FROM paired_clients WHERE secret_hash=?",
                [secret_hash],
            )? == 1)
        })
    }

    pub fn purge_pairing_state(&self, now: i64) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute("DELETE FROM pairing_links WHERE expires_at<=?", [now])?;
            tx.execute("DELETE FROM paired_clients WHERE expires_at<=?", [now])?;
            Ok(())
        })
    }

    pub fn insert_pairing_link(
        &self,
        id: &str,
        secret_hash: &str,
        expires_at: i64,
        label: Option<&str>,
        permissions: u8,
        url: &str,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO pairing_links(id,secret_hash,expires_at,label,permissions,url)
                 VALUES(?,?,?,?,?,?)",
                params![id, secret_hash, expires_at, label, permissions, url],
            )?;
            Ok(())
        })
    }

    pub fn list_pairing_access(&self, now: i64) -> PResult<Vec<PairingAccess>> {
        let connection = self.lock()?;
        let mut query = connection.prepare(
            "SELECT id,label,expires_at,0,NULL,url,permissions,NULL
             FROM pairing_links WHERE expires_at>?1
             UNION ALL
             SELECT id,name,expires_at,1,last_seen,NULL,permissions,device_type
             FROM paired_clients WHERE expires_at>?1 ORDER BY expires_at",
        )?;
        Ok(query
            .query_map([now], |row| {
                Ok(PairingAccess {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    expires_at: row.get(2)?,
                    client: row.get(3)?,
                    last_seen: row.get(4)?,
                    invitation_url: row.get(5)?,
                    permissions: row.get(6)?,
                    device_type: row.get(7)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn delete_pairing_link(&self, id: &str, client: bool) -> PResult<bool> {
        let table = if client {
            "paired_clients"
        } else {
            "pairing_links"
        };
        self.immediate_transaction(|tx| {
            Ok(tx.execute(&format!("DELETE FROM {table} WHERE id=?"), [id])? == 1)
        })
    }

    pub fn delete_all_pairing_state(&self) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute("DELETE FROM paired_clients", [])?;
            tx.execute("DELETE FROM pairing_links", [])?;
            Ok(())
        })
    }

    pub fn redeem_pairing(&self, input: PairingRedemption<'_>) -> PResult<Option<(u8, String)>> {
        self.immediate_transaction(|tx| {
            let invitation: Option<(Option<String>, u8)> = tx
                .query_row(
                    "DELETE FROM pairing_links WHERE secret_hash=?1 AND expires_at>?2
                     AND (NOT ?3 OR permissions=?4) RETURNING label,permissions",
                    params![input.code_hash, input.now, input.worker_only, input.worker_permission],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((label, permissions)) = invitation else {
                return Ok(None);
            };
            let name = label.clone().unwrap_or_else(|| input.name.to_owned());
            tx.execute(
                "INSERT INTO paired_clients(id,name,secret_hash,expires_at,permissions,last_seen,device_type)
                 VALUES(?,?,?,?,?,?,?)",
                params![input.client_id, name, input.token_hash, input.expires_at, permissions, input.now, input.device_type],
            )?;
            Ok(Some((permissions, name)))
        })
    }
}
